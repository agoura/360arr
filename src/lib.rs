//! 360arr client library: typed service clients for SABnzbd, NZBGet,
//! Sonarr, Radarr and Lidarr, the combined downloads/calendar models, and
//! the setup probe. See CLIENT-API.md for the pinned public API.
//!
//! Credentials are never hard-coded: every client is built from a
//! [`config::ServiceConfig`] the user entered on-device.

pub mod arr;
pub mod combined;
pub mod model;
pub mod config;
pub mod nzbget;
pub mod probe;
pub mod sab;
pub mod transport;

pub use arr::{ArrClient, ArrKind};
pub use combined::{merge_calendar, merge_downloads, CombinedJob, DownloadOwner};
pub use config::{ClientError, ServiceConfig, ServiceKind, ServicesConfig};
pub use nzbget::NzbGetClient;
pub use probe::{probe_service, ProbeResult};
pub use sab::SabClient;
pub use transport::{HttpBytesResponse, NetTransport, Transport};
