//! NZBGet client — JSON-RPC over HTTP POST to `/jsonrpc`, HTTP Basic
//! user/password (the Control user), positional params only.
//!
//! Quirk handled here: 64-bit sizes arrive split into 32-bit `*Lo`/`*Hi`
//! fields. [`join_lo_hi`] reassembles them exactly; the `*MB` convenience
//! fields are only a fallback when Lo/Hi are absent.

use serde_json::{json, Value};

use crate::config::{bool_or, check_status, int_or, str_or, ClientError, Result, ServiceConfig};
use crate::transport::{base64_encode, Transport};

/// Reassemble a 64-bit value from NZBGet's Lo/Hi 32-bit halves.
/// Hi can arrive as a signed i32 in JSON; it is reinterpreted as u32 bits.
pub fn join_lo_hi(lo: i64, hi: i64) -> u64 {
    ((hi as u32 as u64) << 32) | (lo as u32 as u64)
}

/// Exact byte field: prefer Lo/Hi, fall back to the MB field (× 1 MiB).
fn size_field(obj: &Value, lo_key: &str, hi_key: &str, mb_key: &str) -> u64 {
    if obj.get(lo_key).is_some() || obj.get(hi_key).is_some() {
        join_lo_hi(int_or(&obj[lo_key], 0), int_or(&obj[hi_key], 0))
    } else {
        (crate::config::num_or(&obj[mb_key], 0.0) * 1_048_576.0) as u64
    }
}

/// Server status (`status` method).
#[derive(Debug, Clone, PartialEq)]
pub struct NzbGetStatus {
    pub version: String,
    pub download_paused: bool,
    pub download_rate_bps: u64,
    /// Configured rate limit in bytes/sec (0 = unlimited).
    pub rate_limit_bps: u64,
    pub remaining_bytes: u64,
    pub downloaded_bytes: u64,
    pub free_disk_bytes: u64,
    pub queue_count: u32,
}

/// One queue group (`listgroups`).
#[derive(Debug, Clone, PartialEq)]
pub struct NzbGetGroup {
    pub id: i64,
    pub name: String,
    pub category: String,
    pub status: String,
    /// 0–100 (NZBGet reports per-mille ×10 internally; `ActiveDownloads`
    /// math aside, listgroups' group progress is derived from file sizes).
    pub progress_pct: f64,
    pub file_size_bytes: u64,
    pub remaining_bytes: u64,
    pub downloaded_bytes: u64,
    /// Group download rate bytes/sec (0 when not downloading).
    pub rate_bps: u64,
    /// Seconds remaining at the current rate; None when unknown/stalled.
    pub eta_seconds: Option<u64>,
    pub priority: i64,
}

/// One history entry (`history` method).
#[derive(Debug, Clone, PartialEq)]
pub struct NzbGetHistoryItem {
    pub id: i64,
    pub name: String,
    pub category: String,
    pub status: String,
    /// NZBGet's `Status` is like "SUCCESS/ALL" or "FAILURE/UNPACK"; the part
    /// after the slash is the detail. `fail_message` keeps the whole string
    /// plus `ParStatus`/`UnpackStatus` context in `detail`.
    pub detail: String,
    pub file_size_bytes: u64,
    pub downloaded_bytes: u64,
}

/// editqueue commands used by this client.
#[derive(Debug, Clone, PartialEq)]
pub enum EditAction {
    Pause,
    Resume,
    Delete,
    MoveTop,
    MoveBottom,
    SetPriority(i64),
    /// Owns its string: categories are runtime values (typed by the user
    /// or read off the live queue), never compile-time literals.
    SetCategory(String),
}

pub struct NzbGetClient<T: Transport> {
    cfg: ServiceConfig,
    t: T,
}

impl<T: Transport> NzbGetClient<T> {
    pub fn new(cfg: ServiceConfig, t: T) -> Self {
        NzbGetClient { cfg, t }
    }
    pub fn config(&self) -> &ServiceConfig {
        &self.cfg
    }

    fn auth_header(&self) -> (String, String) {
        let raw = format!("{}:{}", self.cfg.username, self.cfg.password);
        ("Authorization".to_string(), format!("Basic {}", base64_encode(raw.as_bytes())))
    }

    /// One JSON-RPC call. Returns the `result` value; a JSON-RPC `error`
    /// object or an HTTP 401 maps to a typed `ClientError`.
    fn rpc(&self, method: &str, params: Value) -> Result<Value> {
        let body = json!({"method": method, "params": params, "id": 1}).to_string();
        let url = format!("{}/jsonrpc", self.cfg.base_url());
        let r = self.t.post(&url, &[self.auth_header(), ("Content-Type".into(), "application/json".into())], body.as_bytes())?;
        check_status(r.status, &r.body)?;
        let v: Value = serde_json::from_str(&r.body).map_err(|e| ClientError::Parse(e.to_string()))?;
        if let Some(err) = v.get("error") {
            if !err.is_null() {
                let msg = err.get("message").map(str_or).unwrap_or_else(|| err.to_string());
                if msg.to_ascii_lowercase().contains("access denied") || msg.to_ascii_lowercase().contains("unauthorized") {
                    return Err(ClientError::BadCredential);
                }
                return Err(ClientError::Parse(format!("NZBGet error: {msg}")));
            }
        }
        v.get("result").cloned().ok_or_else(|| ClientError::WrongService("answered, but with no JSON-RPC result".into()))
    }

    pub fn version(&self) -> Result<String> {
        match self.rpc("version", json!([]))? {
            Value::String(s) => Ok(s),
            other => Err(ClientError::WrongService(format!("version reply was not a string: {other}"))),
        }
    }

    pub fn status(&self) -> Result<NzbGetStatus> {
        let v = self.rpc("status", json!([]))?;
        Ok(parse_status(&v))
    }

    pub fn list_groups(&self) -> Result<Vec<NzbGetGroup>> {
        let v = self.rpc("listgroups", json!([0]))?;
        let arr = v.as_array().ok_or_else(|| ClientError::Parse("listgroups result was not an array".into()))?;
        Ok(arr.iter().map(parse_group).collect())
    }

    pub fn history(&self, hidden: bool) -> Result<Vec<NzbGetHistoryItem>> {
        let v = self.rpc("history", json!([hidden]))?;
        let arr = v.as_array().ok_or_else(|| ClientError::Parse("history result was not an array".into()))?;
        Ok(arr
            .iter()
            .map(|h| NzbGetHistoryItem {
                id: int_or(&h["NZBID"], 0),
                name: str_or(&h["Name"]),
                category: str_or(&h["Category"]),
                status: str_or(&h["Status"]),
                detail: {
                    let mut d = str_or(&h["Status"]);
                    let par = str_or(&h["ParStatus"]);
                    let unpack = str_or(&h["UnpackStatus"]);
                    if !par.is_empty() {
                        d.push_str(&format!(" par:{par}"));
                    }
                    if !unpack.is_empty() {
                        d.push_str(&format!(" unpack:{unpack}"));
                    }
                    d
                },
                file_size_bytes: size_field(h, "FileSizeLo", "FileSizeHi", "FileSizeMB"),
                downloaded_bytes: size_field(h, "DownloadedSizeLo", "DownloadedSizeHi", "DownloadedSizeMB"),
            })
            .collect())
    }

    /// Per-group edit. NZBGet's editqueue signature:
    /// (Command, Offset, Parameters, NZBIDs).
    pub fn edit_queue(&self, action: EditAction, ids: &[i64]) -> Result<bool> {
        let (command, offset, params): (&str, i64, Value) = match action {
            EditAction::Pause => ("GroupPause", 0, json!([])),
            EditAction::Resume => ("GroupResume", 0, json!([])),
            EditAction::Delete => ("GroupDelete", 0, json!([])),
            EditAction::MoveTop => ("GroupMoveTop", 0, json!([])),
            EditAction::MoveBottom => ("GroupMoveBottom", 0, json!([])),
            EditAction::SetPriority(p) => ("GroupSetPriority", 0, json!([p.to_string()])),
            EditAction::SetCategory(c) => ("GroupSetCategory", 0, json!([c])),
        };
        let id_vals: Vec<Value> = ids.iter().map(|i| json!(i)).collect();
        match self.rpc("editqueue", json!([command, offset, params, id_vals]))? {
            Value::Bool(b) => Ok(b),
            _ => Ok(true),
        }
    }

    pub fn pause_download(&self) -> Result<bool> {
        Ok(matches!(self.rpc("pausedownload", json!([]))?, Value::Bool(true)))
    }
    pub fn resume_download(&self) -> Result<bool> {
        Ok(matches!(self.rpc("resumedownload", json!([]))?, Value::Bool(true)))
    }

    /// Set the speed limit in KB/s (0 = unlimited) — NZBGet's own unit.
    pub fn set_rate_kbps(&self, kbps: u32) -> Result<bool> {
        Ok(matches!(self.rpc("rate", json!([kbps]))?, Value::Bool(true)))
    }

    /// Add an NZB by URL. Returns the new NZBID (0/negative on refusal).
    pub fn append_url(&self, name: &str, url: &str, category: &str, priority: i64, add_paused: bool) -> Result<i64> {
        let v = self.rpc(
            "appendurl",
            json!([name, url, category, priority, false, add_paused, "", 0, "ALL", false, ""]),
        )?;
        Ok(int_or(&v, 0))
    }
}

pub fn parse_status(v: &Value) -> NzbGetStatus {
    NzbGetStatus {
        version: String::new(), // status carries no version; version() is separate
        download_paused: bool_or(&v["DownloadPaused"]),
        download_rate_bps: int_or(&v["DownloadRate"], 0).max(0) as u64,
        rate_limit_bps: (int_or(&v["DownloadLimit"], 0).max(0) as u64) * 1024,
        remaining_bytes: size_field(v, "RemainingSizeLo", "RemainingSizeHi", "RemainingSizeMB"),
        downloaded_bytes: size_field(v, "DownloadedSizeLo", "DownloadedSizeHi", "DownloadedSizeMB"),
        free_disk_bytes: size_field(v, "FreeDiskSpaceLo", "FreeDiskSpaceHi", "FreeDiskSpaceMB"),
        queue_count: int_or(&v["DownloadQueueSize"], 0).max(0) as u32,
    }
}

pub fn parse_group(g: &Value) -> NzbGetGroup {
    let file_size = size_field(g, "FileSizeLo", "FileSizeHi", "FileSizeMB");
    let remaining = size_field(g, "RemainingSizeLo", "RemainingSizeHi", "RemainingSizeMB");
    let downloaded = file_size.saturating_sub(remaining);
    let progress = if file_size > 0 { downloaded as f64 / file_size as f64 * 100.0 } else { 0.0 };
    // NZBGet does not give a per-group rate/ETA in listgroups; the group's
    // rate is only meaningful for the actively downloading group, which the
    // combined view takes from status. ETA derives from remaining/rate when
    // a rate is present in `DownloadRate` on the group (newer builds).
    let rate = int_or(&g["DownloadRate"], 0).max(0) as u64;
    NzbGetGroup {
        id: int_or(&g["NZBID"], 0),
        name: str_or(&g["NZBName"]),
        category: str_or(&g["Category"]),
        status: str_or(&g["Status"]),
        progress_pct: progress,
        file_size_bytes: file_size,
        remaining_bytes: remaining,
        downloaded_bytes: downloaded,
        rate_bps: rate,
        eta_seconds: if rate > 0 { Some(remaining / rate) } else { None },
        priority: int_or(&g["MaxPriority"], int_or(&g["Priority"], 0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ServiceKind;
    use crate::transport::{HttpResponse, MockTransport};

    fn cfg() -> ServiceConfig {
        let mut c = ServiceConfig::new(ServiceKind::NzbGet, "nas.local");
        c.username = "nzbget".into();
        c.password = "secret".into();
        c
    }

    #[test]
    fn lo_hi_reassembly_over_4gib() {
        // 5 GiB + 12345 bytes: Lo = 12345 + (1 GiB in the low word)…
        let total: u64 = 5 * 1_073_741_824 + 12_345;
        let lo = (total & 0xFFFF_FFFF) as i64;
        let hi = (total >> 32) as i64;
        assert_eq!(join_lo_hi(lo, hi), total);
        // signed-Hi reinterpretation
        assert_eq!(join_lo_hi(0, -1), 0xFFFF_FFFF_0000_0000);
    }

    #[test]
    fn group_parses_lo_hi_sizes() {
        // FileSize 6 GiB exactly: Lo=0, Hi=?? 6GiB = 0x1_8000_0000 → Lo 0x80000000 (negative i32!), Hi 1
        let g = json!({"NZBID": 42, "NZBName": "Show.S01", "Category": "tv", "Status": "DOWNLOADING",
                       "FileSizeLo": -2147483648i64, "FileSizeHi": 1, "RemainingSizeLo": 1073741824, "RemainingSizeHi": 0,
                       "MaxPriority": 0});
        let parsed = parse_group(&g);
        assert_eq!(parsed.file_size_bytes, 6 * 1_073_741_824);
        assert_eq!(parsed.remaining_bytes, 1_073_741_824);
        assert!((parsed.progress_pct - 83.333).abs() < 0.01, "pct {}", parsed.progress_pct);
    }

    #[test]
    fn status_parses() {
        let v = json!({"DownloadPaused": true, "DownloadRate": 2048, "DownloadLimit": 512,
                       "RemainingSizeLo": 100, "RemainingSizeHi": 0, "DownloadedSizeLo": 0, "DownloadedSizeHi": 0,
                       "FreeDiskSpaceLo": 0, "FreeDiskSpaceHi": 2, "DownloadQueueSize": 3});
        let s = parse_status(&v);
        assert!(s.download_paused);
        assert_eq!(s.rate_limit_bps, 512 * 1024);
        assert_eq!(s.free_disk_bytes, 2u64 << 32);
        assert_eq!(s.queue_count, 3);
    }

    #[test]
    fn rpc_sends_basic_auth_and_positional_params() {
        let mock = MockTransport::new(vec![HttpResponse { status: 200, body: r#"{"result":true,"error":null}"#.into() }]);
        let c = NzbGetClient::new(cfg(), mock);
        assert!(c.pause_download().unwrap());
        let req = &c.t.recorded()[0];
        assert_eq!(req.method, "POST");
        assert!(req.url.ends_with("/jsonrpc"), "url {}", req.url);
        assert!(req.headers.iter().any(|(k, v)| k == "Authorization" && v == "Basic bnpiZ2V0OnNlY3JldA=="));
        let body: Value = serde_json::from_str(&req.body).unwrap();
        assert_eq!(body["method"], "pausedownload");
        assert_eq!(body["params"], json!([]));
    }

    #[test]
    fn editqueue_delete_shape() {
        let mock = MockTransport::new(vec![HttpResponse { status: 200, body: r#"{"result":true}"#.into() }]);
        let c = NzbGetClient::new(cfg(), mock);
        c.edit_queue(EditAction::Delete, &[7, 9]).unwrap();
        let body: Value = serde_json::from_str(&c.t.recorded()[0].body).unwrap();
        assert_eq!(body["method"], "editqueue");
        assert_eq!(body["params"][0], "GroupDelete");
        assert_eq!(body["params"][3], json!([7, 9]));
    }

    #[test]
    fn editqueue_set_category_carries_runtime_string() {
        let mock = MockTransport::new(vec![HttpResponse { status: 200, body: r#"{"result":true}"#.into() }]);
        let c = NzbGetClient::new(cfg(), mock);
        let runtime = format!("cat-{}", 42); // built at runtime, not a literal
        c.edit_queue(EditAction::SetCategory(runtime), &[42]).unwrap();
        let body: Value = serde_json::from_str(&c.t.recorded()[0].body).unwrap();
        assert_eq!(body["params"][0], "GroupSetCategory");
        assert_eq!(body["params"][2], json!(["cat-42"]));
        assert_eq!(body["params"][3], json!([42]));
    }

    #[test]
    fn rpc_error_maps_bad_credential() {
        let mock = MockTransport::new(vec![HttpResponse {
            status: 200,
            body: r#"{"result":null,"error":{"code":-32600,"message":"Access denied"}}"#.into(),
        }]);
        let c = NzbGetClient::new(cfg(), mock);
        assert_eq!(c.version().unwrap_err(), ClientError::BadCredential);
    }

    #[test]
    fn http_401_maps_bad_credential() {
        let mock = MockTransport::new(vec![HttpResponse { status: 401, body: "Unauthorized".into() }]);
        let c = NzbGetClient::new(cfg(), mock);
        assert_eq!(c.status().unwrap_err(), ClientError::BadCredential);
    }
}
