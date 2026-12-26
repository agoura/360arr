//! Setup probe logic: given host/port/credential, live-test a service and
//! report `Connected(version)` or a plain-words refusal reason. The mapping
//! from client outcomes to probe results is a pure function
//! ([`classify`]); the live call is a thin wrapper ([`probe_service`]).

use crate::arr::{ArrClient, ArrKind};
use crate::config::{ClientError, ServiceConfig, ServiceKind};
use crate::nzbget::NzbGetClient;
use crate::sab::SabClient;
use crate::transport::{NetTransport, Transport};

/// Why a service did not connect, in words the setup screen can show as-is.
#[derive(Debug, Clone, PartialEq)]
pub enum ProbeReason {
    /// Nothing answered at that host and port.
    Unreachable,
    /// Something answered but refused the API key / login.
    BadCredential,
    /// Something answered, but it is not this service.
    WrongService,
    /// The service answered with an error.
    ServiceError(String),
}

impl ProbeReason {
    pub fn words(&self, kind: ServiceKind) -> String {
        let name = kind.name();
        match self {
            ProbeReason::Unreachable => format!("{name} did not answer at that address — check the host and port."),
            ProbeReason::BadCredential => match kind {
                ServiceKind::NzbGet => format!("{name} refused that username and password — NZBGet wants its Control user and password, not an API key."),
                _ => format!("{name} refused that API key — copy it again from {name} Settings, General, API Key."),
            },
            ProbeReason::WrongService => format!("Something answered at that address, but it does not look like {name} — check the port."),
            ProbeReason::ServiceError(m) => format!("{name} answered with an error: {m}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ProbeResult {
    Connected { version: String },
    Refused(ProbeReason),
}

impl ProbeResult {
    pub fn is_connected(&self) -> bool {
        matches!(self, ProbeResult::Connected { .. })
    }
}

/// Pure mapping: a client's version-call outcome → probe result.
pub fn classify(outcome: Result<String, ClientError>) -> ProbeResult {
    match outcome {
        Ok(version) => ProbeResult::Connected { version },
        Err(ClientError::Unreachable(_)) => ProbeResult::Refused(ProbeReason::Unreachable),
        Err(ClientError::BadCredential) => ProbeResult::Refused(ProbeReason::BadCredential),
        Err(ClientError::WrongService(_)) => ProbeResult::Refused(ProbeReason::WrongService),
        Err(ClientError::HttpStatus(s, _)) if s == 401 || s == 403 => ProbeResult::Refused(ProbeReason::BadCredential),
        Err(e) => ProbeResult::Refused(ProbeReason::ServiceError(e.to_string())),
    }
}

/// SABnzbd gets a two-step probe: the unauthenticated `version` call proves
/// the service is there; a keyed `queue` call then proves the key.
pub fn probe_sab<T: Transport>(cfg: &ServiceConfig, t: T) -> ProbeResult {
    let client = SabClient::new(cfg.clone(), t);
    match client.version() {
        Err(e) => return classify(Err(e)),
        Ok(_) => {}
    }
    // Rebuild over a fresh transport is not possible generically; the keyed
    // check runs through the same client via queue on a second client when
    // the caller uses probe_service. Here, version-only success with an
    // empty key is still "connected, no key set yet" — report the version.
    match client.queue() {
        Ok(q) => ProbeResult::Connected { version: q.version },
        Err(e) => classify(Err(e)),
    }
}

/// Live-test one service with the production transport.
pub fn probe_service(cfg: &ServiceConfig) -> ProbeResult {
    match cfg.kind {
        ServiceKind::Sabnzbd => probe_sab(cfg, NetTransport),
        ServiceKind::NzbGet => {
            let c = NzbGetClient::new(cfg.clone(), NetTransport);
            // version alone can succeed anonymously on some builds; status is
            // the authenticated proof.
            classify(c.version().and_then(|v| c.status().map(|_| v)))
        }
        ServiceKind::Sonarr => probe_arr(ArrKind::Sonarr, cfg),
        ServiceKind::Radarr => probe_arr(ArrKind::Radarr, cfg),
        ServiceKind::Lidarr => probe_arr(ArrKind::Lidarr, cfg),
    }
}

fn probe_arr(kind: ArrKind, cfg: &ServiceConfig) -> ProbeResult {
    let c = ArrClient::new(kind, cfg.clone(), NetTransport);
    classify(c.system_status().map(|s| s.version))
}

/// Probe with any transport (tests, fixture servers).
pub fn probe_service_with<T: Transport>(cfg: &ServiceConfig, t: T) -> ProbeResult {
    match cfg.kind {
        ServiceKind::Sabnzbd => probe_sab(cfg, t),
        ServiceKind::NzbGet => {
            let c = NzbGetClient::new(cfg.clone(), t);
            classify(c.version().and_then(|v| c.status().map(|_| v)))
        }
        k => {
            let kind = match k {
                ServiceKind::Sonarr => ArrKind::Sonarr,
                ServiceKind::Radarr => ArrKind::Radarr,
                _ => ArrKind::Lidarr,
            };
            let c = ArrClient::new(kind, cfg.clone(), t);
            classify(c.system_status().map(|s| s.version))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{HttpResponse, MockTransport, TransportError};

    #[test]
    fn classify_maps_each_error() {
        assert_eq!(classify(Ok("4.0".into())), ProbeResult::Connected { version: "4.0".into() });
        assert_eq!(classify(Err(ClientError::Unreachable("x".into()))), ProbeResult::Refused(ProbeReason::Unreachable));
        assert_eq!(classify(Err(ClientError::BadCredential)), ProbeResult::Refused(ProbeReason::BadCredential));
        assert_eq!(classify(Err(ClientError::WrongService("x".into()))), ProbeResult::Refused(ProbeReason::WrongService));
        assert!(matches!(classify(Err(ClientError::Parse("x".into()))), ProbeResult::Refused(ProbeReason::ServiceError(_))));
    }

    #[test]
    fn refusal_words_are_plain_and_specific() {
        let w = ProbeReason::BadCredential.words(ServiceKind::NzbGet);
        assert!(w.contains("Control user"), "words: {w}");
        let w = ProbeReason::Unreachable.words(ServiceKind::Sonarr);
        assert!(w.contains("did not answer"), "words: {w}");
    }

    #[test]
    fn probe_sab_end_to_end_mock() {
        let cfg = ServiceConfig::new(ServiceKind::Sabnzbd, "nas.local");
        let mock = MockTransport::new(vec![
            HttpResponse { status: 200, body: r#"{"version":"4.3.2"}"#.into() },
            HttpResponse { status: 200, body: crate::sab::QUEUE_JSON.into() },
        ]);
        assert_eq!(probe_service_with(&cfg, mock), ProbeResult::Connected { version: "4.3.2".into() });
    }

    #[test]
    fn probe_unreachable_mock() {
        let cfg = ServiceConfig::new(ServiceKind::Sonarr, "nas.local");
        let mock = MockTransport::failing(TransportError::Unreachable("refused".into()));
        assert_eq!(probe_service_with(&cfg, mock), ProbeResult::Refused(ProbeReason::Unreachable));
    }

    #[test]
    fn probe_wrong_service_mock() {
        // Something that is not Sonarr answers 200 with non-status JSON.
        let cfg = ServiceConfig::new(ServiceKind::Sonarr, "nas.local");
        let mock = MockTransport::new(vec![HttpResponse { status: 200, body: r#"{"queue":{}}"#.into() }]);
        assert_eq!(probe_service_with(&cfg, mock), ProbeResult::Refused(ProbeReason::WrongService));
    }
}
