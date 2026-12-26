//! Combined models: one downloads list across both download clients, and
//! one calendar across all three *arr services. Both merges are pure
//! functions — every job/entry names the service that reported it (the
//! owning client), which is the v1.0 combined-view contract.

use crate::arr::ArrCalendarEntry;
use crate::config::ServiceKind;
use crate::nzbget::NzbGetGroup;
use crate::sab::SabJob;

/// Which download client owns a combined-queue job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadOwner {
    Sabnzbd,
    NzbGet,
}
impl DownloadOwner {
    pub fn name(&self) -> &'static str {
        match self {
            DownloadOwner::Sabnzbd => "SABnzbd",
            DownloadOwner::NzbGet => "NZBGet",
        }
    }
}

/// One row of the combined downloads view.
#[derive(Debug, Clone, PartialEq)]
pub struct CombinedJob {
    /// The client that reported this job — actions route back to it.
    pub owner: DownloadOwner,
    /// The owning client's own id for the job (nzo_id / NZBID as string).
    pub owner_id: String,
    pub name: String,
    pub category: String,
    pub status: String,
    pub progress_pct: f64,
    pub size_left_bytes: u64,
    pub size_bytes: u64,
    pub speed_bps: u64,
    /// ETA in seconds when it can be derived, else None.
    pub eta_seconds: Option<u64>,
}

/// "HH:MM:SS" → seconds.
pub fn hms_to_seconds(s: &str) -> Option<u64> {
    let parts: Vec<&str> = s.trim().split(':').collect();
    match parts.len() {
        3 => {
            let h: u64 = parts[0].parse().ok()?;
            let m: u64 = parts[1].parse().ok()?;
            let sec: u64 = parts[2].parse().ok()?;
            Some(h * 3600 + m * 60 + sec)
        }
        2 => {
            let m: u64 = parts[0].parse().ok()?;
            let sec: u64 = parts[1].parse().ok()?;
            Some(m * 60 + sec)
        }
        _ => None,
    }
}

/// Merge SABnzbd slots + NZBGet groups into one list. Order: actively
/// downloading jobs first (either client), then the rest, each group keeping
/// its source order. Every job names its owning client.
pub fn merge_downloads(sab: &[SabJob], nzbget: &[NzbGetGroup]) -> Vec<CombinedJob> {
    let mut out: Vec<CombinedJob> = Vec::with_capacity(sab.len() + nzbget.len());
    for j in sab {
        out.push(CombinedJob {
            owner: DownloadOwner::Sabnzbd,
            owner_id: j.nzo_id.clone(),
            name: j.filename.clone(),
            category: j.category.clone(),
            status: j.status.clone(),
            progress_pct: j.progress_pct,
            size_left_bytes: j.size_left_bytes,
            size_bytes: j.size_bytes,
            speed_bps: if j.status.eq_ignore_ascii_case("Downloading") { j.speed_bps } else { 0 },
            eta_seconds: hms_to_seconds(&j.time_left),
        });
    }
    for g in nzbget {
        out.push(CombinedJob {
            owner: DownloadOwner::NzbGet,
            owner_id: g.id.to_string(),
            name: g.name.clone(),
            category: g.category.clone(),
            status: g.status.clone(),
            progress_pct: g.progress_pct,
            size_left_bytes: g.remaining_bytes,
            size_bytes: g.file_size_bytes,
            speed_bps: g.rate_bps,
            eta_seconds: g.eta_seconds,
        });
    }
    // Stable sort: downloading first, source order preserved within a state.
    out.sort_by_key(|j| if j.status.eq_ignore_ascii_case("Downloading") { 0 } else { 1 });
    out
}

/// Totals for the combined downloads header.
#[derive(Debug, Clone, PartialEq)]
pub struct CombinedTotals {
    pub job_count: usize,
    pub total_speed_bps: u64,
    pub total_left_bytes: u64,
}

pub fn combined_totals(jobs: &[CombinedJob]) -> CombinedTotals {
    CombinedTotals {
        job_count: jobs.len(),
        total_speed_bps: jobs.iter().map(|j| j.speed_bps).sum(),
        total_left_bytes: jobs.iter().map(|j| j.size_left_bytes).sum(),
    }
}

/// One row of the combined calendar, naming its source service.
#[derive(Debug, Clone, PartialEq)]
pub struct CombinedCalendarEntry {
    pub source: ServiceKind, // Sonarr | Radarr | Lidarr
    pub entry: ArrCalendarEntry,
}

/// Merge the three *arr calendars into one date-sorted list. Sorting is by
/// the ISO-8601 date string (lexicographic order is chronological for the
/// uniform `...Z` shapes the *arr services emit); ties keep service order
/// Sonarr → Radarr → Lidarr.
pub fn merge_calendar(
    sonarr: &[ArrCalendarEntry],
    radarr: &[ArrCalendarEntry],
    lidarr: &[ArrCalendarEntry],
) -> Vec<CombinedCalendarEntry> {
    let mut out: Vec<CombinedCalendarEntry> = Vec::with_capacity(sonarr.len() + radarr.len() + lidarr.len());
    for e in sonarr {
        out.push(CombinedCalendarEntry { source: ServiceKind::Sonarr, entry: e.clone() });
    }
    for e in radarr {
        out.push(CombinedCalendarEntry { source: ServiceKind::Radarr, entry: e.clone() });
    }
    for e in lidarr {
        out.push(CombinedCalendarEntry { source: ServiceKind::Lidarr, entry: e.clone() });
    }
    out.sort_by(|a, b| a.entry.date.cmp(&b.entry.date));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nzbget::NzbGetGroup;
    use crate::sab::SabJob;

    fn sab_job(id: &str, status: &str) -> SabJob {
        SabJob {
            nzo_id: id.into(),
            filename: format!("{id}.movie"),
            progress_pct: 50.0,
            size_left_bytes: 100,
            size_bytes: 200,
            speed_bps: 1000,
            eta: "0:01:40".into(),
            time_left: "0:01:40".into(),
            category: "movies".into(),
            status: status.into(),
            priority: "Normal".into(),
        }
    }
    fn nzb_group(id: i64, status: &str) -> NzbGetGroup {
        NzbGetGroup {
            id,
            name: format!("group{id}"),
            category: "tv".into(),
            status: status.into(),
            progress_pct: 25.0,
            file_size_bytes: 400,
            remaining_bytes: 300,
            downloaded_bytes: 100,
            rate_bps: 500,
            eta_seconds: Some(60),
            priority: 0,
        }
    }

    #[test]
    fn merge_names_owning_client_per_job() {
        let merged = merge_downloads(&[sab_job("a", "Queued")], &[nzb_group(7, "DOWNLOADING")]);
        assert_eq!(merged.len(), 2);
        // downloading first
        assert_eq!(merged[0].owner, DownloadOwner::NzbGet);
        assert_eq!(merged[0].owner_id, "7");
        assert_eq!(merged[0].owner.name(), "NZBGet");
        assert_eq!(merged[1].owner, DownloadOwner::Sabnzbd);
        assert_eq!(merged[1].owner_id, "a");
    }

    #[test]
    fn merge_empty_inputs() {
        assert!(merge_downloads(&[], &[]).is_empty());
        assert!(merge_calendar(&[], &[], &[]).is_empty());
    }

    #[test]
    fn totals_sum_both_clients() {
        let merged = merge_downloads(&[sab_job("a", "Downloading")], &[nzb_group(7, "DOWNLOADING")]);
        let t = combined_totals(&merged);
        assert_eq!(t.job_count, 2);
        assert_eq!(t.total_left_bytes, 400);
        assert_eq!(t.total_speed_bps, 1500);
    }

    #[test]
    fn hms_parsing() {
        assert_eq!(hms_to_seconds("0:01:40"), Some(100));
        assert_eq!(hms_to_seconds("2:00:00"), Some(7200));
        assert_eq!(hms_to_seconds("soon"), None);
    }

    fn cal(id: i64, date: &str) -> ArrCalendarEntry {
        ArrCalendarEntry { id, title: format!("t{id}"), owner_title: "o".into(), date: date.into(), detail: "".into(), has_file: false, has_file_known: true, monitored: true }
    }

    #[test]
    fn calendar_merges_date_sorted_with_sources() {
        let merged = merge_calendar(
            &[cal(1, "2026-12-27T00:00:00Z")],
            &[cal(2, "2026-12-26T00:00:00Z")],
            &[cal(3, "2026-12-28T00:00:00Z")],
        );
        let order: Vec<(i64, ServiceKind)> = merged.iter().map(|e| (e.entry.id, e.source)).collect();
        assert_eq!(order, vec![(2, ServiceKind::Radarr), (1, ServiceKind::Sonarr), (3, ServiceKind::Lidarr)]);
    }
}
