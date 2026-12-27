//! HTTP transport abstraction.
//!
//! Clients are generic over [`Transport`] so host tests can run against a
//! recording mock, and the on-device binary can plug in [`NetTransport`].
//!
//! NOTE (verified 2026-12-25 against apps/lib/violet/src/http.rs):
//! `violet::http` is HTTPS-only — its `split()` rejects any URL that does not
//! start with `https://`. Andrew's NAS services are plain HTTP on the LAN, so
//! [`NetTransport`] uses `violet::http` for `https://` URLs and a small
//! plain-HTTP/1.1 exchange over `std::net::TcpStream` for `http://` URLs.
//! Both paths return the same [`HttpResponse`] shape.

use std::io::{Read, Write};
use std::time::Duration;

/// One HTTP response: status code plus the body decoded as UTF-8 (lossy).
#[derive(Debug, Clone, PartialEq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

/// Why a transport call failed before a usable HTTP response existed.
#[derive(Debug, Clone, PartialEq)]
pub enum TransportError {
    /// Could not connect / connection dropped — the service is unreachable.
    Unreachable(String),
    /// The request itself was malformed (bad URL, bad header).
    Invalid(String),
}

impl std::fmt::Display for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TransportError::Unreachable(m) => write!(f, "unreachable: {m}"),
            TransportError::Invalid(m) => write!(f, "invalid request: {m}"),
        }
    }
}
impl std::error::Error for TransportError {}

/// One HTTP response with a raw byte body (for binary payloads such as
/// mediacover JPEGs, which must not go through lossy UTF-8 conversion).
#[derive(Debug, Clone, PartialEq)]
pub struct HttpBytesResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

/// The narrow HTTP surface every service client needs.
pub trait Transport {
    /// GET a binary body. The default routes through `request` (correct for
    /// text-shaped mocks); NetTransport overrides it with a true byte path.
    fn get_bytes(&self, url: &str, headers: &[(String, String)]) -> Result<HttpBytesResponse, TransportError> {
        let r = self.request("GET", url, headers, None)?;
        Ok(HttpBytesResponse { status: r.status, body: r.body.into_bytes() })
    }
    fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<&[u8]>,
    ) -> Result<HttpResponse, TransportError>;

    fn get(&self, url: &str, headers: &[(String, String)]) -> Result<HttpResponse, TransportError> {
        self.request("GET", url, headers, None)
    }
    fn post(&self, url: &str, headers: &[(String, String)], body: &[u8]) -> Result<HttpResponse, TransportError> {
        self.request("POST", url, headers, Some(body))
    }
    fn put(&self, url: &str, headers: &[(String, String)], body: &[u8]) -> Result<HttpResponse, TransportError> {
        self.request("PUT", url, headers, Some(body))
    }
    fn delete(&self, url: &str, headers: &[(String, String)]) -> Result<HttpResponse, TransportError> {
        self.request("DELETE", url, headers, None)
    }
}

/// Production transport: violet::http for https, plain TCP for http.
pub struct NetTransport;

impl Transport for NetTransport {
    fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<&[u8]>,
    ) -> Result<HttpResponse, TransportError> {
        if url.starts_with("https://") {
            let hs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            let r = violet::http::request(method, url, &hs, body.unwrap_or(&[]))
                .map_err(|e| TransportError::Unreachable(e.to_string()))?;
            return Ok(HttpResponse { status: r.status, body: r.text() });
        }
        plain_http(method, url, headers, body)
    }

    fn get_bytes(&self, url: &str, headers: &[(String, String)]) -> Result<HttpBytesResponse, TransportError> {
        if url.starts_with("https://") {
            let hs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            let r = violet::http::request("GET", url, &hs, &[]).map_err(|e| TransportError::Unreachable(e.to_string()))?;
            return Ok(HttpBytesResponse { status: r.status, body: r.body });
        }
        let (status, body) = plain_http_bytes("GET", url, headers, None)?;
        Ok(HttpBytesResponse { status, body })
    }
}

/// Minimal HTTP/1.1 client for LAN `http://` services (no chunked responses
/// expected from the *arr / SABnzbd / NZBGet APIs; Content-Length and
/// close-delimited bodies are handled, chunked is decoded too).
fn plain_http(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
) -> Result<HttpResponse, TransportError> {
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| TransportError::Invalid(format!("unsupported URL scheme in {url}")))?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse::<u16>().map_err(|_| TransportError::Invalid("bad port".into()))?),
        None => (authority.to_string(), 80),
    };
    let mut stream = std::net::TcpStream::connect((host.as_str(), port))
        .map_err(|e| TransportError::Unreachable(e.to_string()))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let payload = body.unwrap_or(&[]);
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n");
    let mut has_ct = false;
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("content-type") {
            has_ct = true;
        }
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if body.is_some() {
        if !has_ct {
            req.push_str("Content-Type: application/json\r\n");
        }
        req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).and_then(|_| stream.write_all(payload)).map_err(|e| TransportError::Unreachable(e.to_string()))?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|e| TransportError::Unreachable(e.to_string()))?;
    parse_plain_response(&raw)
}

fn plain_http_bytes(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
) -> Result<(u16, Vec<u8>), TransportError> {
    // Byte-exact twin of plain_http: same wire exchange, but the body is
    // returned as raw bytes (chunked decoding already works on bytes).
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| TransportError::Invalid(format!("unsupported URL scheme in {url}")))?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse::<u16>().map_err(|_| TransportError::Invalid("bad port".into()))?),
        None => (authority.to_string(), 80),
    };
    let mut stream = std::net::TcpStream::connect((host.as_str(), port))
        .map_err(|e| TransportError::Unreachable(e.to_string()))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let payload = body.unwrap_or(&[]);
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if body.is_some() {
        req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).and_then(|_| stream.write_all(payload)).map_err(|e| TransportError::Unreachable(e.to_string()))?;
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).map_err(|e| TransportError::Unreachable(e.to_string()))?;
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| TransportError::Unreachable("malformed HTTP response".into()))?;
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut lines = head.lines();
    let status: u16 = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| TransportError::Unreachable("malformed HTTP status line".into()))?;
    let mut chunked = false;
    let mut content_length: Option<usize> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked") {
                chunked = true;
            }
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().ok();
            }
        }
    }
    let body_bytes = &raw[split + 4..];
    let decoded;
    let out: &[u8] = if chunked {
        decoded = decode_chunked(body_bytes);
        &decoded
    } else if let Some(n) = content_length {
        &body_bytes[..n.min(body_bytes.len())]
    } else {
        body_bytes
    };
    Ok((status, out.to_vec()))
}

fn parse_plain_response(raw: &[u8]) -> Result<HttpResponse, TransportError> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| TransportError::Unreachable("malformed HTTP response".into()))?;
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut lines = head.lines();
    let status: u16 = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| TransportError::Unreachable("malformed HTTP status line".into()))?;
    let mut chunked = false;
    let mut content_length: Option<usize> = None;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked") {
                chunked = true;
            }
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().ok();
            }
        }
    }
    let body_bytes = &raw[split + 4..];
    let decoded;
    let body_bytes: &[u8] = if chunked {
        decoded = decode_chunked(body_bytes);
        &decoded
    } else if let Some(n) = content_length {
        &body_bytes[..n.min(body_bytes.len())]
    } else {
        body_bytes
    };
    Ok(HttpResponse { status, body: String::from_utf8_lossy(body_bytes).into_owned() })
}

fn decode_chunked(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = data;
    loop {
        let Some(eol) = rest.windows(2).position(|w| w == b"\r\n") else { break };
        let size_str = String::from_utf8_lossy(&rest[..eol]).into_owned();
        let Ok(size) = usize::from_str_radix(size_str.trim().split(';').next().unwrap_or(""), 16) else { break };
        if size == 0 {
            break;
        }
        let start = eol + 2;
        if rest.len() < start + size {
            out.extend_from_slice(&rest[start..]);
            break;
        }
        out.extend_from_slice(&rest[start..start + size]);
        rest = &rest[start + size + 2.min(rest.len() - (start + size))..];
    }
    out
}

/// Recording mock transport for tests and for Workstream B's previews.
/// Responses are consumed in FIFO order; every request is recorded.
pub struct MockTransport {
    pub requests: std::sync::Mutex<Vec<RecordedRequest>>,
    pub responses: std::sync::Mutex<std::collections::VecDeque<Result<HttpResponse, TransportError>>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecordedRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl MockTransport {
    pub fn new(responses: Vec<HttpResponse>) -> Self {
        MockTransport {
            requests: std::sync::Mutex::new(Vec::new()),
            responses: std::sync::Mutex::new(responses.into_iter().map(Ok).collect()),
        }
    }
    pub fn failing(err: TransportError) -> Self {
        MockTransport {
            requests: std::sync::Mutex::new(Vec::new()),
            responses: std::sync::Mutex::new(vec![Err(err)].into_iter().collect()),
        }
    }
    pub fn recorded(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl Transport for MockTransport {
    fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<&[u8]>,
    ) -> Result<HttpResponse, TransportError> {
        self.requests.lock().unwrap().push(RecordedRequest {
            method: method.to_string(),
            url: url.to_string(),
            headers: headers.to_vec(),
            body: body.map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default(),
        });
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Ok(HttpResponse { status: 200, body: "{}".into() }))
    }
}

/// Percent-encode a query value (RFC 3986 unreserved characters pass through).
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Standard base64 encoding (for NZBGet's HTTP Basic credentials header).
pub fn base64_encode(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_known_vectors() {
        assert_eq!(base64_encode(b"nzbget:secret"), "bnpiZ2V0OnNlY3JldA==");
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
    }

    #[test]
    fn url_encode_escapes() {
        assert_eq!(url_encode("a b&c=d"), "a%20b%26c%3Dd");
        assert_eq!(url_encode("plain-1_2.3~"), "plain-1_2.3~");
    }

    #[test]
    fn plain_response_parsing() {
        let raw = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}";
        let r = parse_plain_response(raw).unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.body, "{}");
    }

    #[test]
    fn plain_response_chunked() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n";
        let r = parse_plain_response(raw).unwrap();
        assert_eq!(r.body, "{}");
    }
}
