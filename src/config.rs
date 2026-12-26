//! Service configuration types. Config ONLY — credentials are values the
//! user enters on-device and stores in the app's private /data; nothing is
//! hard-coded anywhere in this crate.

use serde::{Deserialize, Serialize};

/// Which of the five v1.0 services a config describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ServiceKind {
    Sabnzbd,
    NzbGet,
    Sonarr,
    Radarr,
    Lidarr,
}

impl ServiceKind {
    /// Plain-words display name.
    pub fn name(&self) -> &'static str {
        match self {
            ServiceKind::Sabnzbd => "SABnzbd",
            ServiceKind::NzbGet => "NZBGet",
            ServiceKind::Sonarr => "Sonarr",
            ServiceKind::Radarr => "Radarr",
            ServiceKind::Lidarr => "Lidarr",
        }
    }
    /// The port the service answers on in Andrew's stack / upstream defaults.
    pub fn default_port(&self) -> u16 {
        match self {
            ServiceKind::Sabnzbd => 8080,
            ServiceKind::NzbGet => 6789,
            ServiceKind::Sonarr => 8989,
            ServiceKind::Radarr => 7878,
            ServiceKind::Lidarr => 8686,
        }
    }
    pub fn all() -> [ServiceKind; 5] {
        [ServiceKind::Sabnzbd, ServiceKind::NzbGet, ServiceKind::Sonarr, ServiceKind::Radarr, ServiceKind::Lidarr]
    }
}

/// One configured service. `api_key` is used by SABnzbd and the *arr services;
/// NZBGet instead uses `username` + `password` (its Control user/pass).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServiceConfig {
    pub kind: ServiceKind,
    pub host: String,
    pub port: u16,
    pub use_tls: bool,
    pub api_key: String,
    pub username: String,
    pub password: String,
}

impl ServiceConfig {
    /// A config with the service's default port and no credentials yet —
    /// the setup wizard's starting point (host pre-filled, editable).
    pub fn new(kind: ServiceKind, host: &str) -> Self {
        ServiceConfig {
            kind,
            host: host.to_string(),
            port: kind.default_port(),
            use_tls: false,
            api_key: String::new(),
            username: String::new(),
            password: String::new(),
        }
    }

    /// `http://host:port` (or https) with no trailing slash.
    pub fn base_url(&self) -> String {
        format!("{}://{}:{}", if self.use_tls { "https" } else { "http" }, self.host, self.port)
    }
}

/// The whole app's service set (one NAS, one instance per service in v1.0).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ServicesConfig {
    pub services: Vec<ServiceConfig>,
}

impl ServicesConfig {
    pub fn get(&self, kind: ServiceKind) -> Option<&ServiceConfig> {
        self.services.iter().find(|s| s.kind == kind)
    }
}

/// Errors every client returns, in plain words at the UI layer.
#[derive(Debug, Clone, PartialEq)]
pub enum ClientError {
    /// Nothing answered at host:port (connection refused / timed out).
    Unreachable(String),
    /// The service answered with a non-success HTTP status.
    HttpStatus(u16, String),
    /// 401/403 — the API key or user/password was refused.
    BadCredential,
    /// The response was not the JSON shape this service speaks.
    Parse(String),
    /// Something answered, but it does not look like this service.
    WrongService(String),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::Unreachable(m) => write!(f, "unreachable: {m}"),
            ClientError::HttpStatus(s, m) => write!(f, "HTTP {s}: {m}"),
            ClientError::BadCredential => write!(f, "the service refused that API key or login"),
            ClientError::Parse(m) => write!(f, "could not read the service's reply: {m}"),
            ClientError::WrongService(m) => write!(f, "a different service answered: {m}"),
        }
    }
}
impl std::error::Error for ClientError {}

impl From<crate::transport::TransportError> for ClientError {
    fn from(e: crate::transport::TransportError) -> Self {
        match e {
            crate::transport::TransportError::Unreachable(m) => ClientError::Unreachable(m),
            crate::transport::TransportError::Invalid(m) => ClientError::Parse(m),
        }
    }
}

pub type Result<T> = std::result::Result<T, ClientError>;

/// Map an HTTP status to the right error kind (2xx passes through).
pub fn check_status(status: u16, body: &str) -> Result<()> {
    match status {
        200..=299 => Ok(()),
        401 | 403 => Err(ClientError::BadCredential),
        s => Err(ClientError::HttpStatus(s, body.chars().take(200).collect())),
    }
}

/// Tolerant JSON number: SABnzbd sends most numerics as strings ("123.4"),
/// other services as real numbers. Accepts both, plus null/missing as None.
pub fn num(v: &serde_json::Value) -> Option<f64> {
    match v {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}
pub fn num_or(v: &serde_json::Value, default: f64) -> f64 {
    num(v).unwrap_or(default)
}
pub fn int_or(v: &serde_json::Value, default: i64) -> i64 {
    match v {
        serde_json::Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(default),
        serde_json::Value::String(s) => s.trim().parse::<i64>().ok().or_else(|| s.trim().parse::<f64>().ok().map(|f| f as i64)).unwrap_or(default),
        _ => default,
    }
}
pub fn str_or(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}
pub fn bool_or(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Bool(b) => *b,
        serde_json::Value::String(s) => s.eq_ignore_ascii_case("true"),
        serde_json::Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_ports_match_scope() {
        assert_eq!(ServiceKind::Sabnzbd.default_port(), 8080);
        assert_eq!(ServiceKind::NzbGet.default_port(), 6789);
        assert_eq!(ServiceKind::Sonarr.default_port(), 8989);
        assert_eq!(ServiceKind::Radarr.default_port(), 7878);
        assert_eq!(ServiceKind::Lidarr.default_port(), 8686);
    }

    #[test]
    fn base_url_shape() {
        let c = ServiceConfig::new(ServiceKind::Sonarr, "192.168.1.217");
        assert_eq!(c.base_url(), "http://192.168.1.217:8989");
    }

    #[test]
    fn tolerant_numbers() {
        assert_eq!(num(&serde_json::json!("42.5")), Some(42.5));
        assert_eq!(num(&serde_json::json!(42.5)), Some(42.5));
        assert_eq!(num(&serde_json::json!(null)), None);
        assert_eq!(int_or(&serde_json::json!("7"), 0), 7);
    }
}
