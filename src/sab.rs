//! SABnzbd client — single mode-based API at `/api`, `output=json` on every
//! call, auth = `apikey` query param. Most numerics arrive as JSON strings;
//! all parsing here is tolerant (see `config::num`).

use serde_json::Value;

use crate::config::{bool_or, check_status, int_or, num_or, str_or, ClientError, Result, ServiceConfig};
use crate::transport::{url_encode, Transport};

/// One queued job (a slot of `mode=queue`).
#[derive(Debug, Clone, PartialEq)]
pub struct SabJob {
    pub nzo_id: String,
    pub filename: String,
    /// 0–100, from the slot's string `percentage`.
    pub progress_pct: f64,
    /// Bytes still to download (`mbleft` × 1 MiB, cross-checked by tests).
    pub size_left_bytes: u64,
    pub size_bytes: u64,
    /// Queue-wide speed in bytes/sec at the time of the snapshot.
    pub speed_bps: u64,
    /// "HH:MM:SS" as SABnzbd reports it for this slot.
    pub eta: String,
    pub time_left: String,
    pub category: String,
    pub status: String,
    pub priority: String,
}

/// The whole queue snapshot (`mode=queue`).
#[derive(Debug, Clone, PartialEq)]
pub struct SabQueue {
    pub jobs: Vec<SabJob>,
    pub paused: bool,
    pub speed_bps: u64,
    pub time_left: String,
    pub size_left_bytes: u64,
    pub size_bytes: u64,
    /// Free space on the download disk, bytes (`diskspace1` is in GB floats).
    pub disk_free_bytes: u64,
    pub disk_total_bytes: u64,
    pub categories: Vec<String>,
    pub version: String,
    /// Current speed limit exactly as the queue payload reported it
    /// (`speedlimit`): a string percentage of the configured line speed
    /// (e.g. `"50"`), possibly an absolute form like `"5M"`, or empty.
    /// `None` when the payload carried no `speedlimit` field at all.
    pub speed_limit: Option<String>,
}

/// One history entry (`mode=history`).
#[derive(Debug, Clone, PartialEq)]
pub struct SabHistoryItem {
    pub nzo_id: String,
    pub name: String,
    pub status: String,
    /// Fail reason (`fail_message`), empty when none.
    pub fail_message: String,
    pub size_bytes: u64,
    pub category: String,
    pub completed_unix: i64,
}

/// SABnzbd per-job priority codes (API: -2 Paused, -1 Low, 0 Normal, 1 High, 2 Force).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SabPriority {
    Paused,
    Low,
    Normal,
    High,
    Force,
}
impl SabPriority {
    pub fn code(&self) -> i32 {
        match self {
            SabPriority::Paused => -2,
            SabPriority::Low => -1,
            SabPriority::Normal => 0,
            SabPriority::High => 1,
            SabPriority::Force => 2,
        }
    }
}

pub struct SabClient<T: Transport> {
    cfg: ServiceConfig,
    t: T,
}

impl<T: Transport> SabClient<T> {
    pub fn new(cfg: ServiceConfig, t: T) -> Self {
        SabClient { cfg, t }
    }
    pub fn config(&self) -> &ServiceConfig {
        &self.cfg
    }

    fn api_url(&self, extra: &str, with_key: bool) -> String {
        let key = if with_key { format!("&apikey={}", url_encode(&self.cfg.api_key)) } else { String::new() };
        format!("{}/api?output=json{key}{extra}", self.cfg.base_url())
    }

    /// One API call; returns the parsed JSON body. `{"status":false,...}`
    /// replies and HTTP errors become `ClientError`s.
    fn call(&self, extra: &str) -> Result<Value> {
        let r = self.t.get(&self.api_url(extra, true), &[])?;
        check_status(r.status, &r.body)?;
        let v: Value = serde_json::from_str(&r.body).map_err(|e| ClientError::Parse(e.to_string()))?;
        if v.get("status").and_then(|s| s.as_bool()) == Some(false) {
            let err = v.get("error").map(str_or).unwrap_or_default();
            if err.to_ascii_lowercase().contains("api key") || err.to_ascii_lowercase().contains("apikey") {
                return Err(ClientError::BadCredential);
            }
            return Err(ClientError::Parse(format!("SABnzbd refused: {err}")));
        }
        Ok(v)
    }

    /// Unauthenticated version probe (`mode=version` needs no key) — the
    /// setup wizard's "is SABnzbd really there?" check.
    pub fn version(&self) -> Result<String> {
        let r = self.t.get(&self.api_url("&mode=version", false), &[])?;
        check_status(r.status, &r.body)?;
        let v: Value = serde_json::from_str(&r.body).map_err(|e| ClientError::Parse(e.to_string()))?;
        match v.get("version") {
            Some(x) => Ok(str_or(x)),
            None => Err(ClientError::WrongService("answered, but with no SABnzbd version".into())),
        }
    }

    pub fn queue(&self) -> Result<SabQueue> {
        let v = self.call("&mode=queue")?;
        parse_queue(&v)
    }

    pub fn history(&self, limit: u32) -> Result<Vec<SabHistoryItem>> {
        let v = self.call(&format!("&mode=history&limit={limit}"))?;
        let slots = v
            .get("history")
            .and_then(|h| h.get("slots"))
            .and_then(|s| s.as_array())
            .ok_or_else(|| ClientError::Parse("history reply had no slots".into()))?;
        Ok(slots.iter().map(parse_history_slot).collect())
    }

    /// `mode=fullstatus` — disk space + server state in one snapshot.
    pub fn full_status(&self) -> Result<SabQueue> {
        // fullstatus carries the same queue block; parse it the same way.
        let v = self.call("&mode=fullstatus")?;
        if let Some(q) = v.get("queue") {
            let mut wrap = serde_json::Map::new();
            wrap.insert("queue".into(), q.clone());
            return parse_queue(&Value::Object(wrap));
        }
        parse_queue(&v)
    }

    pub fn pause_all(&self) -> Result<()> {
        self.call("&mode=pause").map(|_| ())
    }
    pub fn resume_all(&self) -> Result<()> {
        self.call("&mode=resume").map(|_| ())
    }

    fn job_action(&self, name: &str, nzo_id: &str) -> Result<()> {
        self.call(&format!("&mode=queue&name={name}&value={}", url_encode(nzo_id))).map(|_| ())
    }
    pub fn pause_job(&self, nzo_id: &str) -> Result<()> {
        self.job_action("pause", nzo_id)
    }
    pub fn resume_job(&self, nzo_id: &str) -> Result<()> {
        self.job_action("resume", nzo_id)
    }
    /// Delete a job. `delete_files` maps to SABnzbd's `del_files=1` — files are
    /// only removed when the caller passes true (the UI's explicit choice).
    pub fn delete_job(&self, nzo_id: &str, delete_files: bool) -> Result<()> {
        self.call(&format!(
            "&mode=queue&name=delete&value={}&del_files={}",
            url_encode(nzo_id),
            if delete_files { 1 } else { 0 }
        ))
        .map(|_| ())
    }
    pub fn set_job_priority(&self, nzo_id: &str, priority: SabPriority) -> Result<()> {
        self.call(&format!(
            "&mode=queue&name=priority&value={}&value2={}",
            url_encode(nzo_id),
            priority.code()
        ))
        .map(|_| ())
    }
    /// Category change is the top-level `mode=change_cat` (not a queue name=).
    pub fn set_job_category(&self, nzo_id: &str, category: &str) -> Result<()> {
        self.call(&format!("&mode=change_cat&value={}&value2={}", url_encode(nzo_id), url_encode(category))).map(|_| ())
    }

    /// Speed limit as SABnzbd speaks it: a percentage string ("50") or an
    /// absolute limit with suffix ("5M"). 0 / "0" clears the limit.
    pub fn set_speedlimit(&self, value: &str) -> Result<()> {
        self.call(&format!("&mode=set_speedlimit&value={}", url_encode(value))).map(|_| ())
    }

    /// Add an NZB by URL (`mode=addurl`), optional category + display name.
    pub fn add_url(&self, url: &str, category: Option<&str>, name: Option<&str>) -> Result<Vec<String>> {
        let mut extra = format!("&mode=addurl&name={}", url_encode(url));
        if let Some(c) = category {
            extra.push_str(&format!("&cat={}", url_encode(c)));
        }
        if let Some(n) = name {
            extra.push_str(&format!("&nzbname={}", url_encode(n)));
        }
        let v = self.call(&extra)?;
        Ok(v.get("nzo_ids").and_then(|x| x.as_array()).map(|a| a.iter().map(str_or).collect()).unwrap_or_default())
    }

    pub fn categories(&self) -> Result<Vec<String>> {
        let v = self.call("&mode=get_cats")?;
        Ok(v.get("categories").and_then(|x| x.as_array()).map(|a| a.iter().map(str_or).collect()).unwrap_or_default())
    }
}

/// Parse a `mode=queue` reply. Public so fixtures/tests can drive it directly.
pub fn parse_queue(v: &Value) -> Result<SabQueue> {
    let q = v.get("queue").ok_or_else(|| ClientError::WrongService("answered, but with no SABnzbd queue".into()))?;
    let speed_bps = (num_or(&q["kbpersec"], 0.0) * 1024.0) as u64;
    let jobs = q
        .get("slots")
        .and_then(|s| s.as_array())
        .map(|slots| {
            slots
                .iter()
                .map(|s| SabJob {
                    nzo_id: str_or(&s["nzo_id"]),
                    filename: str_or(&s["filename"]),
                    progress_pct: num_or(&s["percentage"], 0.0),
                    size_left_bytes: (num_or(&s["mbleft"], 0.0) * 1_048_576.0) as u64,
                    size_bytes: (num_or(&s["mb"], 0.0) * 1_048_576.0) as u64,
                    speed_bps,
                    eta: str_or(&s["eta"]),
                    time_left: str_or(&s["timeleft"]),
                    category: str_or(&s["cat"]),
                    status: str_or(&s["status"]),
                    priority: str_or(&s["priority"]),
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(SabQueue {
        jobs,
        paused: bool_or(&q["paused"]),
        speed_bps,
        time_left: str_or(&q["timeleft"]),
        size_left_bytes: (num_or(&q["mbleft"], 0.0) * 1_048_576.0) as u64,
        size_bytes: (num_or(&q["mb"], 0.0) * 1_048_576.0) as u64,
        disk_free_bytes: (num_or(&q["diskspace1"], 0.0) * 1_073_741_824.0) as u64,
        disk_total_bytes: (num_or(&q["diskspacetotal1"], 0.0) * 1_073_741_824.0) as u64,
        categories: q.get("categories").and_then(|c| c.as_array()).map(|a| a.iter().map(str_or).collect()).unwrap_or_default(),
        version: str_or(&q["version"]),
        speed_limit: match q.get("speedlimit") {
            None => None,
            Some(x) => {
                let s = str_or(x);
                if s.is_empty() { None } else { Some(s) }
            }
        },
    })
}

fn parse_history_slot(s: &Value) -> SabHistoryItem {
    SabHistoryItem {
        nzo_id: str_or(&s["nzo_id"]),
        name: str_or(&s["name"]),
        status: str_or(&s["status"]),
        fail_message: str_or(&s["fail_message"]),
        // history `size` is a human string ("1.2 GB"); `bytes` is exact when present.
        size_bytes: {
            let b = int_or(&s["bytes"], 0);
            if b > 0 {
                b as u64
            } else {
                parse_human_size(&str_or(&s["size"]))
            }
        },
        category: str_or(&s["category"]),
        completed_unix: int_or(&s["completed"], 0),
    }
}

/// "1.2 GB" / "345.6 MB" → bytes (SI-ish, matching SABnzbd's display units).
pub fn parse_human_size(s: &str) -> u64 {
    let mut parts = s.trim().split_whitespace();
    let n: f64 = parts.next().and_then(|x| x.parse().ok()).unwrap_or(0.0);
    let mult = match parts.next().unwrap_or("B").to_ascii_uppercase().as_str() {
        "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        _ => 1.0,
    };
    (n * mult) as u64
}

#[cfg(test)]
pub(crate) const QUEUE_JSON: &str = r#"{"queue":{"paused":false,"kbpersec":"1024.5","speed":"1 MB/s","timeleft":"0:10:00","mbleft":"100.5","mb":"200.25","diskspace1":"500.5","diskspacetotal1":"1000.0","categories":["*","movies","tv"],"version":"4.3.2","speedlimit":"50","slots":[{"nzo_id":"SABnzbd_nzo_1","filename":"Some.Movie.2026","percentage":"49","mbleft":"100.5","mb":"200.25","eta":"0:10:00","timeleft":"0:10:00","cat":"movies","status":"Downloading","priority":"Normal"}]}}"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ServiceKind;
    use crate::transport::{HttpResponse, MockTransport};

    fn cfg() -> ServiceConfig {
        let mut c = ServiceConfig::new(ServiceKind::Sabnzbd, "nas.local");
        c.api_key = "KEY123".into();
        c
    }

    #[test]
    fn queue_parses_string_numbers() {
        let v: Value = serde_json::from_str(QUEUE_JSON).unwrap();
        let q = parse_queue(&v).unwrap();
        assert_eq!(q.jobs.len(), 1);
        let j = &q.jobs[0];
        assert_eq!(j.progress_pct, 49.0);
        assert_eq!(j.size_left_bytes, (100.5 * 1_048_576.0) as u64);
        assert_eq!(j.category, "movies");
        assert_eq!(q.speed_bps, (1024.5 * 1024.0) as u64);
        assert_eq!(q.disk_free_bytes, (500.5 * 1_073_741_824.0) as u64);
        assert!(!q.paused);
        assert_eq!(q.speed_limit.as_deref(), Some("50"));
    }

    #[test]
    fn queue_without_speedlimit_field_has_none() {
        let v: Value = serde_json::from_str(r#"{"queue":{"version":"4.3.2","slots":[]}}"#).unwrap();
        assert_eq!(parse_queue(&v).unwrap().speed_limit, None);
        let v: Value = serde_json::from_str(r#"{"queue":{"version":"4.3.2","speedlimit":"","slots":[]}}"#).unwrap();
        assert_eq!(parse_queue(&v).unwrap().speed_limit, None, "empty string means no read-back value");
    }

    #[test]
    fn queue_missing_block_is_wrong_service() {
        let v: Value = serde_json::from_str(r#"{"hello":1}"#).unwrap();
        assert!(matches!(parse_queue(&v), Err(ClientError::WrongService(_))));
    }

    #[test]
    fn history_parses_fail_reason() {
        let body = r#"{"history":{"slots":[{"nzo_id":"h1","name":"Bad.Release","status":"Failed","fail_message":"Unpacking failed","bytes":12345,"category":"tv","completed":1766000000}]}}"#;
        let mock = MockTransport::new(vec![HttpResponse { status: 200, body: body.into() }]);
        let c = SabClient::new(cfg(), mock);
        let h = c.history(10).unwrap();
        assert_eq!(h[0].fail_message, "Unpacking failed");
        assert_eq!(h[0].size_bytes, 12345);
        let req = c.t.recorded()[0].url.clone();
        assert!(req.contains("mode=history"), "url was {req}");
        assert!(req.contains("apikey=KEY123"), "url was {req}");
    }

    #[test]
    fn human_size() {
        assert_eq!(parse_human_size("1.5 GB"), 1_500_000_000);
        assert_eq!(parse_human_size("200 MB"), 200_000_000);
        assert_eq!(parse_human_size(""), 0);
    }

    #[test]
    fn bad_key_maps_to_bad_credential() {
        let mock = MockTransport::new(vec![HttpResponse { status: 403, body: "Forbidden".into() }]);
        let c = SabClient::new(cfg(), mock);
        assert_eq!(c.queue().unwrap_err(), ClientError::BadCredential);
    }

    #[test]
    fn version_probe_needs_no_key() {
        let mock = MockTransport::new(vec![HttpResponse { status: 200, body: r#"{"version":"4.3.2"}"#.into() }]);
        let mut bare = cfg();
        bare.api_key = String::new();
        let c = SabClient::new(bare, mock);
        assert_eq!(c.version().unwrap(), "4.3.2");
        assert!(!c.t.recorded()[0].url.contains("apikey"), "probe must not send a key");
    }
}
