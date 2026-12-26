//! Pure display models for the 360arr UI: formatting, cycle orders for
//! on-row controls, calendar grouping and config (de)serialisation. No
//! network, no device — everything here is unit-tested on the host.

use crate::arr::{Album, Episode, HealthItem, Release};
use crate::combined::CombinedCalendarEntry;
use crate::config::{ServiceKind, ServicesConfig};
use crate::sab::SabPriority;

// ------------------------------------------------------------------ sizes

/// Human size in words: "0 B", "512 B", "1.5 KB", "2.3 GB".
pub fn fmt_bytes(b: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if b < 1024 {
        return format!("{b} B");
    }
    let mut v = b as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if v >= 100.0 {
        format!("{v:.0} {}", UNITS[u])
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

/// Download speed: fmt_bytes + "/s".
pub fn fmt_speed(bps: u64) -> String {
    if bps == 0 {
        "0 B/s".into()
    } else {
        format!("{}/s", fmt_bytes(bps))
    }
}

/// ETA in words: "—" when unknown, "5m", "1h 05m", "2d 3h".
pub fn fmt_eta(secs: Option<u64>) -> String {
    match secs {
        None => "—".into(),
        Some(0) => "0m".into(),
        Some(s) if s < 3600 => format!("{}m", s.div_ceil(60)),
        Some(s) if s < 86400 => format!("{}h {:02}m", s / 3600, (s % 3600) / 60),
        Some(s) => format!("{}d {}h", s / 86400, (s % 86400) / 3600),
    }
}

pub fn fmt_pct(p: f64) -> String {
    format!("{:.0}%", p.clamp(0.0, 100.0))
}

/// Up/Down word — status is always a word, never colour alone.
pub fn up_word(up: bool) -> &'static str {
    if up { "Up" } else { "Down" }
}

/// One *arr health warning as a single line of words.
pub fn health_line(h: &HealthItem) -> String {
    let kind = if h.kind.is_empty() { "warning" } else { h.kind.as_str() };
    if h.source.is_empty() {
        format!("{kind}: {}", h.message)
    } else {
        format!("{} ({kind}): {}", h.source, h.message)
    }
}

/// Clip a hit rect's vertical span to the visible content viewport
/// (`top..bottom`): returns the visible `(y, height)` part, or `None`
/// when no part of the rect lies inside the viewport. Content hit rects
/// are registered through this, so a row that is only partly above the
/// tab band stays tappable on its visible part, while the part inside
/// the band (or above the header) — where it is not drawn — can never
/// be hit. Pure geometry, in whatever pixel units the caller uses.
pub fn clip_hit_span(y: f32, h: f32, top: f32, bottom: f32) -> Option<(f32, f32)> {
    let y0 = y.max(top);
    let y1 = (y + h).min(bottom);
    if y1 > y0 {
        Some((y0, y1 - y0))
    } else {
        None
    }
}

/// Char-safe truncation with an ellipsis.
pub fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

// ------------------------------------------------------- priority cycles

pub fn sab_priority_label(p: SabPriority) -> &'static str {
    match p {
        SabPriority::Paused => "Paused",
        SabPriority::Low => "Low",
        SabPriority::Normal => "Normal",
        SabPriority::High => "High",
        SabPriority::Force => "Force",
    }
}

/// The next SABnzbd priority when the on-row Priority control is tapped.
/// Cycles Low → Normal → High → Force → Paused → Low… starting from the
/// job's current priority word (unknown words start at Normal).
pub fn sab_next_priority(current: &str) -> SabPriority {
    match current {
        "Low" => SabPriority::Normal,
        "Normal" => SabPriority::High,
        "High" => SabPriority::Force,
        "Force" => SabPriority::Paused,
        "Paused" => SabPriority::Low,
        _ => SabPriority::Normal,
    }
}

/// NZBGet priority label for a numeric priority.
pub fn nzbget_priority_label(v: i64) -> String {
    match v {
        i64::MIN..=-901 => "Force".into(),
        -900..=-50 => "Low".into(),
        -49..=24 => "Normal".into(),
        25..=74 => "High".into(),
        75..=899 => "Very high".into(),
        _ => "Force".into(),
    }
}

/// NZBGet priority cycle: Low(-100) → Normal(0) → High(50) →
/// Very high(100) → Force(900) → Low…
pub fn nzbget_next_priority(cur: i64) -> i64 {
    const CYCLE: [i64; 5] = [-100, 0, 50, 100, 900];
    // Find the first cycle step strictly above the current value.
    for step in CYCLE {
        if step > cur {
            return step;
        }
    }
    CYCLE[0]
}

// ------------------------------------------------------- speed-limit cycles

/// SABnzbd speed limits are percentages of the line speed.
pub const SAB_LIMIT_CYCLE: [u32; 5] = [0, 25, 50, 75, 100];

pub fn sab_next_limit(cur: u32) -> u32 {
    for step in SAB_LIMIT_CYCLE {
        if step > cur {
            return step;
        }
    }
    SAB_LIMIT_CYCLE[0]
}

pub fn sab_limit_words(v: u32) -> String {
    if v == 0 {
        "No limit".into()
    } else {
        format!("{v}% of line speed")
    }
}

/// Parse SABnzbd's read-back `speedlimit` string into the percentage the
/// on-screen cycle works in. Plain percentages ("50", "50%") parse; an
/// absolute form ("5M", "400K") is not a percentage and returns `None`
/// (the raw string is still shown verbatim by
/// [`sab_readback_limit_words`]).
pub fn sab_limit_from_readback(raw: Option<&str>) -> Option<u32> {
    let raw = raw?.trim().trim_end_matches('%').trim();
    if raw.is_empty() { return None; }
    raw.parse::<f64>().ok().filter(|v| *v >= 0.0).map(|v| v as u32)
}

/// The read-back speed limit in words: "No limit", "50% of line speed",
/// or the raw absolute form SABnzbd reported (e.g. "5M limit").
pub fn sab_readback_limit_words(raw: Option<&str>) -> String {
    match sab_limit_from_readback(raw) {
        Some(p) => sab_limit_words(p),
        None => match raw {
            Some(r) if !r.trim().is_empty() => format!("{} limit", r.trim()),
            _ => "No limit".into(),
        },
    }
}

/// NZBGet speed limits are KB/s — its own unit, labelled as such.
pub const NZBGET_RATE_CYCLE: [u32; 6] = [0, 1024, 5120, 10240, 51200, 102400];

pub fn nzbget_next_rate(cur: u32) -> u32 {
    for step in NZBGET_RATE_CYCLE {
        if step > cur {
            return step;
        }
    }
    NZBGET_RATE_CYCLE[0]
}

pub fn nzbget_rate_words(kbps: u32) -> String {
    if kbps == 0 {
        "No limit".into()
    } else {
        format!("{kbps} KB/s")
    }
}

// ------------------------------------------------------------------ dates

/// Days since the unix epoch → (year, month, day). Howard Hinnant's
/// civil-from-days algorithm (same math violet::time uses).
pub fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y_adj = if m <= 2 { y - 1 } else { y };
    let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
    let yoe = (y_adj - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + (d as u64) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// Unix seconds → "2026-12-27T04:05:06Z".
pub fn iso_of_unix(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    let (y, m, d) = civil(days);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", secs / 3600, (secs % 3600) / 60, secs % 60)
}

/// The *arr calendar query range: today (UTC) through `days` later.
pub fn calendar_range(now_unix: i64, days: i64) -> (String, String) {
    let start_day = now_unix.div_euclid(86_400);
    (iso_of_unix(start_day * 86_400), iso_of_unix((start_day + days) * 86_400))
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"]; // day 0 (1970-01-01) was a Thursday

/// "2026-12-27" (first 10 chars of an ISO date/datetime).
pub fn day_key(iso: &str) -> String {
    iso.chars().take(10).collect()
}

/// A day heading in words: "Today — Sat 27 Dec", "Tomorrow — Sun 28 Dec",
/// or "Mon 30 Dec".
pub fn day_label(iso: &str, today_unix: i64) -> String {
    let key = day_key(iso);
    let parts: Vec<i64> = key.split('-').filter_map(|p| p.parse().ok()).collect();
    if parts.len() != 3 {
        return key;
    }
    let (y, m, d) = (parts[0], parts[1] as u32, parts[2] as u32);
    let days = days_from_civil(y, m, d);
    let wd = WEEKDAYS[days.rem_euclid(7) as usize];
    let base = format!("{wd} {} {}", d, MONTHS[(m - 1) as usize]);
    let today = today_unix.div_euclid(86_400);
    match days - today {
        0 => format!("Today — {base}"),
        1 => format!("Tomorrow — {base}"),
        _ => base,
    }
}

/// Group combined-calendar entries under day headings, preserving the
/// merge's date order. Returns (heading, entry indices) pairs.
pub fn group_calendar(entries: &[CombinedCalendarEntry], today_unix: i64) -> Vec<(String, Vec<usize>)> {
    let mut out: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        let label = day_label(&e.entry.date, today_unix);
        match out.last_mut() {
            Some((l, idx)) if *l == label => idx.push(i),
            _ => out.push((label, vec![i])),
        }
    }
    out
}

/// One calendar entry as a line: "Sonarr — The Show S01E02 · Has file".
pub fn calendar_line(e: &CombinedCalendarEntry) -> String {
    let name = e.source.name();
    let owner = if e.entry.owner_title.is_empty() || e.entry.owner_title == e.entry.title {
        e.entry.title.clone()
    } else {
        format!("{} {}", e.entry.owner_title, e.entry.detail).trim().to_string()
    };
    let file = if !e.entry.has_file_known {
        String::new() // no file-presence signal in the payload — omit, never guess
    } else if e.entry.has_file {
        " · Has file".into()
    } else {
        " · No file yet".into()
    };
    format!("{name} — {owner}{file}")
}

// --------------------------------------------------------------- episodes

/// Sonarr episodes grouped by season, seasons and episodes in order.
pub fn episode_groups(eps: &[Episode]) -> Vec<(i64, Vec<Episode>)> {
    let mut sorted: Vec<Episode> = eps.to_vec();
    sorted.sort_by_key(|e| (e.season_number, e.episode_number));
    let mut out: Vec<(i64, Vec<Episode>)> = Vec::new();
    for ep in sorted {
        match out.last_mut() {
            Some((s, v)) if *s == ep.season_number => v.push(ep),
            _ => out.push((ep.season_number, vec![ep])),
        }
    }
    out
}

/// One episode line: "S01E02 Episode title — File saved" / "— No file yet".
pub fn episode_line(e: &Episode) -> String {
    let file = if e.has_file { "File saved" } else { "No file yet" };
    let title = if e.title.is_empty() { "Untitled episode" } else { e.title.as_str() };
    format!("S{:02}E{:02} {title} — {file}", e.season_number, e.episode_number)
}

// ---------------------------------------------------------------- albums

/// One Lidarr album line: "First Album — Has file · 10 tracks · Released 2020-05-01".
/// File state is shown only when the album payload's statistics carried it.
pub fn album_line(a: &Album) -> String {
    let mut out = a.title.clone();
    match a.has_file {
        Some(true) => out.push_str(" — Has file"),
        Some(false) => out.push_str(" — No file yet"),
        None => {}
    }
    if let Some(n) = a.track_count {
        out.push_str(&format!(" · {n} track{}", if n == 1 { "" } else { "s" }));
    }
    if !a.release_date.is_empty() {
        out.push_str(&format!(" · Released {}", day_key(&a.release_date)));
    }
    out
}

// --------------------------------------------------------------- releases

/// Release age in words: "3h old", "2d old".
pub fn age_words(hours: f64) -> String {
    if hours < 1.0 {
        "under 1h old".into()
    } else if hours < 24.0 {
        format!("{:.0}h old", hours)
    } else {
        format!("{:.0}d old", hours / 24.0)
    }
}

/// One interactive-search release line (before any rejection reasons).
pub fn release_line(r: &Release) -> String {
    let q = if r.quality.is_empty() { "Unknown quality" } else { r.quality.as_str() };
    format!("{} · {} · {} · via {}", q, fmt_bytes(r.size_bytes), age_words(r.age_hours), r.indexer)
}

// ----------------------------------------------------------------- config

pub fn config_to_json(cfg: &ServicesConfig) -> String {
    serde_json::to_string(cfg).unwrap_or_else(|_| "{}".into())
}

pub fn config_from_json(s: &str) -> Option<ServicesConfig> {
    if s.trim().is_empty() {
        return None;
    }
    serde_json::from_str(s).ok()
}

/// Does this service have a credential entered? (API key for SABnzbd and
/// the *arr services; username + password for NZBGet.)
pub fn has_credential(cfg: &ServicesConfig, kind: ServiceKind) -> bool {
    match cfg.get(kind) {
        None => false,
        Some(s) => match kind {
            ServiceKind::NzbGet => !s.username.is_empty() && !s.password.is_empty(),
            _ => !s.api_key.is_empty(),
        },
    }
}

pub fn any_configured(cfg: &ServicesConfig) -> bool {
    ServiceKind::all().iter().any(|k| has_credential(cfg, *k))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arr::ArrCalendarEntry;
    use crate::config::ServiceConfig;

    #[test]
    fn sizes_and_speeds() {
        assert_eq!(fmt_bytes(0), "0 B");
        assert_eq!(fmt_bytes(512), "512 B");
        assert_eq!(fmt_bytes(1536), "1.5 KB");
        assert_eq!(fmt_bytes(2_500_000_000), "2.3 GB");
        assert_eq!(fmt_speed(0), "0 B/s");
        assert_eq!(fmt_speed(1_048_576), "1.0 MB/s");
    }

    #[test]
    fn etas() {
        assert_eq!(fmt_eta(None), "—");
        assert_eq!(fmt_eta(Some(90)), "2m");
        assert_eq!(fmt_eta(Some(3660)), "1h 01m");
        assert_eq!(fmt_eta(Some(90000)), "1d 1h");
    }

    #[test]
    fn priority_cycles() {
        assert_eq!(sab_next_priority("Normal"), SabPriority::High);
        assert_eq!(sab_next_priority("Force"), SabPriority::Paused);
        assert_eq!(sab_next_priority("Paused"), SabPriority::Low);
        assert_eq!(sab_next_priority("weird"), SabPriority::Normal);
        assert_eq!(nzbget_next_priority(0), 50);
        assert_eq!(nzbget_next_priority(100), 900);
        assert_eq!(nzbget_next_priority(900), -100);
        assert_eq!(nzbget_priority_label(0), "Normal");
        assert_eq!(nzbget_priority_label(900), "Force");
    }

    #[test]
    fn limit_cycles_wrap() {
        assert_eq!(sab_next_limit(0), 25);
        assert_eq!(sab_next_limit(100), 0);
        assert_eq!(sab_limit_words(0), "No limit");
        assert_eq!(sab_limit_words(50), "50% of line speed");
        assert_eq!(nzbget_next_rate(0), 1024);
        assert_eq!(nzbget_next_rate(102400), 0);
        assert_eq!(nzbget_rate_words(5120), "5120 KB/s");
    }

    #[test]
    fn iso_and_calendar_range() {
        // 2026-12-27T00:00:00Z = 1798262400? compute from civil roundtrip instead.
        let days = days_from_civil(2026, 12, 27);
        let unix = days * 86_400 + 3600;
        assert_eq!(iso_of_unix(unix), "2026-12-27T01:00:00Z");
        assert_eq!(civil(days), (2026, 12, 27));
        let (a, b) = calendar_range(unix, 7);
        assert_eq!(a, "2026-12-27T00:00:00Z");
        assert_eq!(b, "2027-01-03T00:00:00Z");
    }

    #[test]
    fn day_labels() {
        let today = days_from_civil(2026, 12, 26) * 86_400; // a Saturday
        assert_eq!(day_label("2026-12-26T10:00:00Z", today), "Today — Sat 26 Dec");
        assert_eq!(day_label("2026-12-27T10:00:00Z", today), "Tomorrow — Sun 27 Dec");
        assert_eq!(day_label("2026-12-30T10:00:00Z", today), "Wed 30 Dec");
    }

    #[test]
    fn calendar_grouping_and_lines() {
        let mk = |id: i64, date: &str, src: ServiceKind| CombinedCalendarEntry {
            source: src,
            entry: ArrCalendarEntry { id, title: "Ep".into(), owner_title: "The Show".into(), date: date.into(), detail: "S01E02".into(), has_file: true, has_file_known: true, monitored: true },
        };
        let entries = vec![
            mk(1, "2026-12-27T00:00:00Z", ServiceKind::Sonarr),
            mk(2, "2026-12-27T12:00:00Z", ServiceKind::Radarr),
            mk(3, "2026-12-28T00:00:00Z", ServiceKind::Lidarr),
        ];
        let today = days_from_civil(2026, 12, 26) * 86_400;
        let groups = group_calendar(&entries, today);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].1, vec![0, 1]);
        assert_eq!(calendar_line(&entries[0]), "Sonarr — The Show S01E02 · Has file");
        // Lidarr entry here carries statistics-derived file state (known).
        assert_eq!(calendar_line(&entries[2]), "Lidarr — The Show S01E02 · Has file");
    }

    #[test]
    fn sab_readback_limit() {
        assert_eq!(sab_limit_from_readback(Some("50")), Some(50));
        assert_eq!(sab_limit_from_readback(Some("50%")), Some(50));
        assert_eq!(sab_limit_from_readback(Some("0")), Some(0));
        assert_eq!(sab_limit_from_readback(Some("5M")), None);
        assert_eq!(sab_limit_from_readback(Some("")), None);
        assert_eq!(sab_limit_from_readback(None), None);
        assert_eq!(sab_readback_limit_words(Some("50")), "50% of line speed");
        assert_eq!(sab_readback_limit_words(Some("0")), "No limit");
        assert_eq!(sab_readback_limit_words(Some("5M")), "5M limit");
        assert_eq!(sab_readback_limit_words(None), "No limit");
    }

    #[test]
    fn album_lines() {
        let a = Album { id: 21, artist_id: 4, title: "First Album".into(), release_date: "2020-05-01T00:00:00Z".into(), monitored: true, track_count: Some(10), track_file_count: Some(10), has_file: Some(true) };
        assert_eq!(album_line(&a), "First Album — Has file · 10 tracks · Released 2020-05-01");
        let b = Album { has_file: None, track_count: None, track_file_count: None, release_date: String::new(), ..a.clone() };
        assert_eq!(album_line(&b), "First Album", "unknown file state is omitted, not guessed");
    }

    #[test]
    fn episode_grouping() {
        let ep = |s: i64, n: i64, f: bool| Episode { id: s * 100 + n, season_number: s, episode_number: n, title: format!("E{n}"), air_date: String::new(), has_file: f, monitored: true, episode_file_id: 0 };
        let groups = episode_groups(&[ep(2, 1, false), ep(1, 2, true), ep(1, 1, false)]);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].0, 1);
        assert_eq!(groups[0].1.len(), 2);
        assert_eq!(episode_line(&groups[0].1[1]), "S01E02 E2 — File saved");
    }

    #[test]
    fn release_lines() {
        let r = Release { guid: "g".into(), title: "Rel".into(), indexer: "Idx".into(), size_bytes: 2_000_000_000, age_hours: 30.0, quality: "WEBDL-1080p".into(), rejected: false, rejections: vec![], raw: serde_json::json!({}) };
        assert_eq!(release_line(&r), "WEBDL-1080p · 1.9 GB · 1d old · via Idx");
        assert_eq!(age_words(0.5), "under 1h old");
    }

    #[test]
    fn config_roundtrip_and_credentials() {
        let mut cfg = ServicesConfig::default();
        let mut s = ServiceConfig::new(ServiceKind::Sonarr, "192.168.1.217");
        s.api_key = "KEY".into();
        cfg.services.push(s);
        let mut n = ServiceConfig::new(ServiceKind::NzbGet, "192.168.1.217");
        n.username = "nzbget".into();
        cfg.services.push(n);
        let back = config_from_json(&config_to_json(&cfg)).unwrap();
        assert_eq!(back, cfg);
        assert!(has_credential(&cfg, ServiceKind::Sonarr));
        assert!(!has_credential(&cfg, ServiceKind::NzbGet), "password missing means not credentialed");
        assert!(any_configured(&cfg));
        assert_eq!(config_from_json(""), None);
        assert_eq!(config_from_json("junk"), None);
    }

    #[test]
    fn hit_spans_clip_to_the_content_viewport() {
        // The 360x800 layout's content viewport: header bottom 88, tab
        // band top 748 (= 800 - TAB_H 52).
        // Fully inside: unchanged.
        assert_eq!(clip_hit_span(700.0, 30.0, 88.0, 748.0), Some((700.0, 30.0)));
        // The Downloads defect shape: a button row running 730..760 is
        // visible (and tappable) only down to the band top.
        assert_eq!(clip_hit_span(730.0, 30.0, 88.0, 748.0), Some((730.0, 18.0)));
        // Fully inside the tab band (the old rects reached y=778): no hit.
        assert_eq!(clip_hit_span(748.0, 30.0, 88.0, 748.0), None);
        assert_eq!(clip_hit_span(760.0, 30.0, 88.0, 748.0), None);
        // Straddling the header: only the part below it registers.
        assert_eq!(clip_hit_span(70.0, 30.0, 88.0, 748.0), Some((88.0, 12.0)));
        // Fully above the header: no hit.
        assert_eq!(clip_hit_span(40.0, 30.0, 88.0, 748.0), None);
    }

    #[test]
    fn truncate_is_char_safe() {
        assert_eq!(truncate("hello", 10), "hello");
        assert_eq!(truncate("hello world", 6), "hello…");
        assert_eq!(truncate("héllo wörld", 6), "héllo…");
    }
}
