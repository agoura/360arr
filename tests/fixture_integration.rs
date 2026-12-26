//! Integration tests against the Python fixture servers.
//! Skipped unless ARR360_FIXTURE_TEST=1 (fixtures must be running, see
//! fixtures/README.md). Run on the Rig:
//!   python3 fixtures/fixture_servers.py &  (ports 28080/26789/28989/27878/28686)
//!   ARR360_FIXTURE_TEST=1 cargo test -p arr360 --test fixture_integration
use arr360::arr::{ArrClient, ArrKind};
use arr360::combined::{merge_calendar, merge_downloads};
use arr360::config::{ServiceConfig, ServiceKind};
use arr360::nzbget::{EditAction, NzbGetClient};
use arr360::probe::{probe_service_with, ProbeResult};
use arr360::sab::SabClient;
use arr360::transport::NetTransport;

fn enabled() -> bool {
    std::env::var("ARR360_FIXTURE_TEST").is_ok()
}
fn cfg(kind: ServiceKind, port: u16) -> ServiceConfig {
    let mut c = ServiceConfig::new(kind, "127.0.0.1");
    c.port = port;
    c.api_key = "fixturekey".into();
    c.username = "nzbget".into();
    c.password = "secret".into();
    c
}

#[test]
fn fixtures_end_to_end() {
    if !enabled() {
        eprintln!("skipped: set ARR360_FIXTURE_TEST=1 with fixture servers running");
        return;
    }
    // SABnzbd: string numbers parse, version probe works
    let sab = SabClient::new(cfg(ServiceKind::Sabnzbd, 28080), NetTransport);
    assert_eq!(sab.version().unwrap(), "4.3.2");
    let q = sab.queue().unwrap();
    assert_eq!(q.speed_limit.as_deref(), Some("50"), "SAB read-back speed limit");
    assert_eq!(q.jobs.len(), 2);
    assert_eq!(q.jobs[0].progress_pct, 74.0);
    let hist = sab.history(10).unwrap();
    assert_eq!(hist[1].fail_message, "Unpacking failed, archive corrupt");
    sab.pause_job("SABnzbd_nzo_aaa").unwrap();

    // NZBGet: Lo/Hi 6 GiB group, status, pause group 42
    let nzb = NzbGetClient::new(cfg(ServiceKind::NzbGet, 26789), NetTransport);
    assert_eq!(nzb.version().unwrap(), "25.3");
    let groups = nzb.list_groups().unwrap();
    assert_eq!(groups[0].file_size_bytes, 6 * 1_073_741_824);
    let st = nzb.status().unwrap();
    assert_eq!(st.free_disk_bytes, 40u64 << 32);
    nzb.edit_queue(EditAction::Pause, &[42]).unwrap();
    // Runtime-string category: lands on NZBGet's editqueue as GroupSetCategory
    // (asserted against calls.log by the fixture smoke / coordinator check).
    let runtime_cat = format!("mus{}", "ic");
    nzb.edit_queue(EditAction::SetCategory(runtime_cat), &[42]).unwrap();

    // Combined downloads: both clients' jobs, owners named
    let merged = merge_downloads(&q.jobs, &groups);
    assert_eq!(merged.len(), 4);
    assert!(merged.iter().any(|j| j.owner.name() == "SABnzbd"));
    assert!(merged.iter().any(|j| j.owner.name() == "NZBGet"));

    // *arr: Lidarr on v1, Sonarr/Radarr on v3
    let sonarr = ArrClient::new(ArrKind::Sonarr, cfg(ServiceKind::Sonarr, 28989), NetTransport);
    let radarr = ArrClient::new(ArrKind::Radarr, cfg(ServiceKind::Radarr, 27878), NetTransport);
    let lidarr = ArrClient::new(ArrKind::Lidarr, cfg(ServiceKind::Lidarr, 28686), NetTransport);
    assert_eq!(sonarr.system_status().unwrap().app_name, "Sonarr");
    assert_eq!(lidarr.library().unwrap()[0].title, "The Band");
    // Lidarr full album catalogue for the artist
    let albums = lidarr.albums_of(4).unwrap();
    assert_eq!(albums.len(), 2);
    assert_eq!(albums[0].title, "First Album");
    assert_eq!(albums[0].has_file, Some(true));
    assert_eq!(albums[1].has_file, Some(false));
    // Radarr detail completeness: CF score + file quality name
    let movie = radarr.library().unwrap().into_iter().next().unwrap();
    assert_eq!(movie.custom_format_score, Some(42));
    assert_eq!(movie.file_quality_name.as_deref(), Some("WEBDL-1080p"));
    // Lidarr calendar file state derives from album statistics
    let lid_cal = lidarr.calendar("2026-12-26", "2026-12-31").unwrap();
    assert!(lid_cal[0].has_file_known && !lid_cal[0].has_file);
    let eps = sonarr.episodes(3).unwrap();
    assert_eq!(eps.len(), 2);
    let rels = radarr.release_search_movie(7).unwrap();
    assert!(rels[1].rejected);
    radarr.release_push(&rels[0]).unwrap();

    // Combined calendar across all three, date-sorted
    let cal = merge_calendar(
        &sonarr.calendar("2026-12-26", "2026-12-31").unwrap(),
        &radarr.calendar("2026-12-26", "2026-12-31").unwrap(),
        &lidarr.calendar("2026-12-26", "2026-12-31").unwrap(),
    );
    assert_eq!(cal.len(), 3);
    assert_eq!(cal[0].source, ServiceKind::Sonarr);
    assert_eq!(cal[2].source, ServiceKind::Lidarr);

    // Probes against fixtures
    assert!(matches!(probe_service_with(&cfg(ServiceKind::Sonarr, 28989), NetTransport), ProbeResult::Connected { .. }));
    let mut bad = cfg(ServiceKind::Sonarr, 28989);
    bad.api_key = "BADKEY".into();
    assert_eq!(
        probe_service_with(&bad, NetTransport),
        ProbeResult::Refused(arr360::probe::ProbeReason::BadCredential)
    );
}
