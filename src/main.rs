//! 360arr — on-device UI (Workstream B).
//!
//! One remote for SABnzbd, NZBGet, Sonarr, Radarr and Lidarr, built on the
//! shipped apps' faceplate kit: dark layered paper, cream ink, Typography
//! labels, the violet keyboard for text entry, and a foreground poll whose
//! interval is named on screen. Every control calls the pinned client API
//! in CLIENT-API.md; nothing here talks to the network directly and no
//! credential is hard-coded — config comes from the on-device setup wizard
//! and is stored with violet::store's Journal in the app's private /data.
//!
//! Golden Rule throughout: controls live on the object they act on, and
//! every state is named in words (Up/Down, Connected/Down, Monitored /
//! Not monitored), never colour alone.

mod image;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use arr360::arr::{
    Album, ArrClient, ArrKind, ArrQueueItem, HealthItem, LibraryItem, LookupItem, MissingItem,
    QualityProfile, Release, RootFolder,
};
use arr360::combined::{combined_totals, merge_calendar, merge_downloads, CombinedCalendarEntry, CombinedJob, DownloadOwner};
use arr360::config::{ServiceConfig, ServiceKind, ServicesConfig};
use arr360::model;
use arr360::nzbget::{EditAction, NzbGetClient, NzbGetGroup, NzbGetHistoryItem, NzbGetStatus};
use arr360::probe::{probe_service, ProbeResult};
use arr360::sab::{SabClient, SabHistoryItem, SabQueue};
use arr360::transport::NetTransport;
use violet::faceplate::{self as fp, Typography};
use violet::keyboard::{Key, Keyboard};
use violet::{Canvas, Color, Fonts, Rect, Screen as DeviceScreen};

const W: f32 = 360.0;
const H: f32 = 800.0;
const MARGIN: f32 = 20.0;
const CONTENT_W: f32 = W - 2.0 * MARGIN;
const HEAD_H: f32 = 88.0; // header (Home/Back + title) bottom edge
const TAB_H: f32 = 52.0; // legacy content band (fling clamp only)
// R4 FLOATING BAR geometry: a rounded slab detached from every edge.
const BAR_X: f32 = 10.0;
const BAR_W: f32 = W - 2.0 * BAR_X;
const BAR_H: f32 = 56.0;
const BAR_Y: f32 = H - 10.0 - BAR_H;
const BAR_SLOT: f32 = BAR_W / 7.0; // 6 tabs + centre slot
fn bar_slot_cx(slot: usize) -> f32 { BAR_X + (slot as f32 + 0.5) * BAR_SLOT }
fn tab_slot(tab: Tab) -> usize { match tab { Tab::Home => 0, Tab::Downloads => 1, Tab::Tv => 2, Tab::Movies => 4, Tab::Music => 5, Tab::Calendar => 6, Tab::More => 3 } }
/// Per-screen accent: violet for Home/Downloads, gold for the Library
/// family (TV/Movies/Music, NZB360's Library gold), blue Calendar,
/// green Health.
fn screen_accent(tab: Tab) -> Color { match tab { Tab::Home | Tab::Downloads => 0xff9d_8cff, Tab::Tv | Tab::Movies | Tab::Music => 0xffff_b340, Tab::Calendar => 0xff6e_a8ff, Tab::More => 0xff35_c759 } }
fn on_accent_for(tab: Tab) -> Color { match tab { Tab::Tv | Tab::Movies | Tab::Music => 0xff16_1002, Tab::Calendar => 0xff0a_1220, Tab::More => 0xff06_130a, _ => 0xff12_1216 } }

// ------------------------------------------------------------------ skin
// MODERN PASS: this build dresses itself in a dark cinematic
// palette instead of following the phone's Studio-light look, so the new
// design can be judged on its own terms. `skin::g()` / `skin::b()`
// mirror `skin::g()` / `skin::b()` role-for-role and every draw call below
// reads the skin. One accent (violet); artwork supplies the rest of the
// colour. The real build can offer this same palette as the app theme.
//
// Type: the handset carries Inter alone (Space Grotesk exists only in
// the design reference), so display type is Inter at the large end of
// the faceplate scale — thin readouts, medium display titles.
mod skin {
    use violet::faceplate::{Roles, Style};

    pub fn g() -> &'static Roles {
        &GROUND
    }
    pub fn b() -> &'static Roles {
        &BOXES
    }

    /// Hero titles over fanart.
    pub const DISPLAY: Style = Style { mono: false, size: 39.0, line: 43.0, weight: 500, tracking_em: -0.03, uppercase: false };
    /// Hero title steps down for long titles (never ellipsised).
    pub const DISPLAY_M: Style = Style { mono: false, size: 32.0, line: 36.0, weight: 500, tracking_em: -0.03, uppercase: false };
    pub const DISPLAY_S: Style = Style { mono: false, size: 27.0, line: 31.0, weight: 500, tracking_em: -0.025, uppercase: false };
    /// The header's screen title.
    pub const SCREEN_TITLE: Style = Style { mono: false, size: 23.0, line: 27.0, weight: 500, tracking_em: -0.02, uppercase: false };
    /// Big dashboard numbers (download speed).
    pub const READOUT: Style = Style { mono: true, size: 44.0, line: 46.0, weight: 300, tracking_em: -0.04, uppercase: false };
    /// Card and section headings.
    pub const CARD_HEAD: Style = Style { mono: false, size: 16.0, line: 20.0, weight: 500, tracking_em: -0.01, uppercase: false };

    const GROUND: Roles = Roles {
        chassis: 0xff06_0609,
        recess: 0xff0c_0c11,
        key: 0xff16_161d,
        key_pressed: 0xff22_22_2c,
        key_well: 0xff0e_0e13,
        key_quiet: 0xff12_1219,
        key_field: 0xff12_1218,
        strong: 0xfff5_f5f7,
        strong_pressed: 0xffd8_d8de,
        on_strong: 0xff0b_0b0f,
        on_strong_2: 0xff55_555f,
        strong_well: 0xff1b_1b23,
        strong_line: 0xff38_3844,
        ink_1: 0xfff5_f5f7,
        ink_2: 0xffa6_a6b1,
        ink_3: 0xff6f_6f7b,
        ink_4: 0xff47_4753,
        line: 0xff23_232d,
        line_strong: 0xff38_3844,
        scrim: 0xcc00_0000,
        focus: 0xff9d_8cff,
        lamp_off: 0xff38_3844,
        accent: 0xff9d_8cff,
        on_accent: 0xff12_1216,
        accent_soft: 0xff2a_2444,
        accent_pressed: 0xff7d_66e8,
        active: 0xff35_c759,
        on_active: 0xff06_130a,
        active_soft: 0xff13_2f1c,
        active_pressed: 0xff2a_a347,
        level: 0xff9d_8cff,
        on_level: 0xff12_1216,
        level_soft: 0xff2a_2444,
        caution: 0xffff_b340,
        on_caution: 0xff16_1002,
        fault: 0xffff_453a,
        on_fault: 0xffff_ffff,
        fault_soft: 0xff38_1418,
        fault_pressed: 0xffd9_2f26,
        fault_level: 0xffff_7847,
        link: 0xff6e_a8ff,
        on_link: 0xff0a_1220,
        link_soft: 0xff15_2740,
        system: 0xffa6_a6b1,
        on_system: 0xff10_1013,
        system_soft: 0xff1d_1d26,
    };

    const BOXES: Roles = Roles {
        chassis: 0xff06_0609,
        recess: 0xff0c_0c11,
        key: 0xff16_161d,
        key_pressed: 0xff21_212b,
        key_well: 0xff0d_0d12,
        key_quiet: 0xff12_1218,
        key_field: 0xff10_1015,
        strong: 0xfff5_f5f7,
        strong_pressed: 0xffd8_d8de,
        on_strong: 0xff0b_0b0f,
        on_strong_2: 0xff55_555f,
        strong_well: 0xff1b_1b23,
        strong_line: 0xff38_3844,
        ink_1: 0xfff5_f5f7,
        ink_2: 0xffa6_a6b1,
        ink_3: 0xff6f_6f7b,
        ink_4: 0xff47_4753,
        line: 0xff23_232d,
        line_strong: 0xff38_3844,
        scrim: 0xcc00_0000,
        focus: 0xff9d_8cff,
        lamp_off: 0xff38_3844,
        accent: 0xff9d_8cff,
        on_accent: 0xff12_1216,
        accent_soft: 0xff2a_2444,
        accent_pressed: 0xff7d_66e8,
        active: 0xff35_c759,
        on_active: 0xff06_130a,
        active_soft: 0xff13_2f1c,
        active_pressed: 0xff2a_a347,
        level: 0xff9d_8cff,
        on_level: 0xff12_1216,
        level_soft: 0xff2a_2444,
        caution: 0xffff_b340,
        on_caution: 0xff16_1002,
        fault: 0xffff_453a,
        on_fault: 0xffff_ffff,
        fault_soft: 0xff38_1418,
        fault_pressed: 0xffd9_2f26,
        fault_level: 0xffff_7847,
        link: 0xff6e_a8ff,
        on_link: 0xff0a_1220,
        link_soft: 0xff15_2740,
        system: 0xffa6_a6b1,
        on_system: 0xff10_1013,
        system_soft: 0xff1d_1d26,
    };
}
const DEFAULT_HOST: &str = "192.168.1.217";
const PAGE: u32 = 20; // capped page size for every paged list

// ---------------------------------------------------------------- screens

#[derive(Clone, PartialEq, Debug)]
enum Screen {
    Setup,
    SetupEdit(ServiceKind),
    Home,
    Downloads,
    DlHistory,
    AddNzb,
    Tv,
    TvDetail(i64),
    TvWanted,
    TvQueue,
    TvAdd,
    TvReleases(i64, String), // episode id, label
    Movies,
    MovieDetail(i64),
    MovieWanted,
    MovieQueue,
    MovieAdd,
    MovieReleases(i64, String), // movie id, label
    Music,
    MusicDetail(i64),
    MusicAdd,
    MusicWanted,
    MusicQueue,
    Calendar,
    More,
}

impl Screen {
    fn tab(&self) -> Tab {
        match self {
            Screen::Setup | Screen::SetupEdit(_) | Screen::More => Tab::More,
            Screen::Home => Tab::Home,
            Screen::Downloads | Screen::DlHistory | Screen::AddNzb => Tab::Downloads,
            Screen::Tv | Screen::TvDetail(_) | Screen::TvWanted | Screen::TvQueue | Screen::TvAdd | Screen::TvReleases(..) => Tab::Tv,
            Screen::Movies | Screen::MovieDetail(_) | Screen::MovieWanted | Screen::MovieQueue | Screen::MovieAdd | Screen::MovieReleases(..) => Tab::Movies,
            Screen::Music | Screen::MusicDetail(_) | Screen::MusicAdd | Screen::MusicWanted | Screen::MusicQueue => Tab::Music,
            Screen::Calendar => Tab::Calendar,
        }
    }
    fn root(tab: Tab) -> Screen {
        match tab {
            Tab::Home => Screen::Home,
            Tab::Downloads => Screen::Downloads,
            Tab::Tv => Screen::Tv,
            Tab::Movies => Screen::Movies,
            Tab::Music => Screen::Music,
            Tab::Calendar => Screen::Calendar,
            Tab::More => Screen::More,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Tab {
    Home,
    Downloads,
    Tv,
    Movies,
    Music,
    Calendar,
    More,
}

const TABS: [(Tab, &str); 7] = [
    (Tab::Home, "Home"),
    (Tab::Downloads, "Down"),
    (Tab::Tv, "TV"),
    (Tab::Movies, "Movies"),
    (Tab::Music, "Music"),
    (Tab::Calendar, "Cal"),
    (Tab::More, "More"),
];

// ----------------------------------------------------------------- fields

/// Which text field the violet keyboard is editing.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Field {
    Host,
    Port,
    ApiKey,
    Username,
    Password,
    AddUrl,
    AddCategory,
    LookupTerm,
    /// NZBGet per-job category typed on the violet keyboard (group id).
    JobCategory(i64),
}

// ------------------------------------------------------------ r3 state
#[derive(Clone, Debug)]
enum Sheet {
    Job { owner: DownloadOwner, id: String, name: String, paused: bool, delete_open: bool },
    Item { kind: ArrKind, id: i64, title: String, monitored: bool },
}
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}
fn days_in_month(y: i64, m: u32) -> u32 {
    match m { 1 | 3 | 5 | 7 | 8 | 10 | 12 => 31, 4 | 6 | 9 | 11 => 30, _ => if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 { 29 } else { 28 } }
}
fn kind_idx(kind: ArrKind) -> usize { match kind { ArrKind::Sonarr => 0, ArrKind::Radarr => 1, ArrKind::Lidarr => 2 } }
/// Stable per-title palette colour (hash -> small skin-family palette).
fn title_color(title: &str) -> Color {
    let mut h: u32 = 2166136261;
    for b in title.bytes() { h ^= b as u32; h = h.wrapping_mul(16777619); }
    const PAL: [Color; 8] = [0xff3b2f63, 0xff173f35, 0xff4a2c14, 0xff14324a, 0xff4a1430, 0xff2c4a14, 0xff144a4a, 0xff3a3a14];
    PAL[(h % 8) as usize]
}

// ---------------------------------------------------------------- actions

#[derive(Clone, Debug)]
enum Action {
    Go(Screen),
    TabGo(Tab),
    Back,
    LauncherHome,
    OpenDrawer,
    CloseDrawer,
    Refresh,
    // setup / settings edit
    FieldTap(Field),
    DoneTyping,
    TestService(ServiceKind),
    // downloads
    SabPauseAll,
    SabResumeAll,
    NzbPauseAll,
    NzbResumeAll,
    JobPause(DownloadOwner, String),
    JobResume(DownloadOwner, String),
    JobPriority(DownloadOwner, String),
    JobCategory(DownloadOwner, String),
    JobCategoryType(String), // NZBGet group id — open the keyboard to type a category
    JobMoveTop(String), // NZBGet group id
    JobMoveBottom(String),
    JobDeleteAsk(DownloadOwner, String, String), // owner, id, name
    JobDelete(DownloadOwner, String, bool),      // owner, id, with_files
    ConfirmCancel,
    SabLimitCycle,
    NzbLimitCycle,
    AddClientCycle,
    AddCategoryCycle,
    AddNzbSubmit,
    // *arr
    ToggleMonitored(ArrKind, i64, bool),
    SeriesSearch(i64),
    SeasonSearch(i64, i64), // series id, season number
    EpisodeSearch(i64),
    MissingSearch, // Sonarr MissingEpisodeSearch
    MovieSearch(i64),
    ArtistSearch(i64),
    AlbumSearch(i64),
    ReleaseGrab(usize), // index into App::releases
    LookupSubmit(ArrKind),
    LookupPick(usize),
    RootCycle,
    ProfileCycle,
    AddMonitoredToggle,
    AddSubmit(ArrKind),
    Retest(ServiceKind),
    RetestAll,
    CentreAction,
    // r3: sheets / segments / filters / cross-links
    OpenJobSheet(DownloadOwner, String),
    OpenItemSheet(ArrKind, i64),
    SheetClose,
    SheetDeleteOpen,
    SegDownloads(bool), // true = History segment
    SegSeries(bool),    // true = Episodes segment
    LibFilter(ArrKind, u8),
    LibSort(ArrKind),
    NextUp(usize),
    HealthGo,
    // r3b (NZB360 reference patterns)
    DlFilter(u8),
    DlSortToggle,
    DlCatCycle,
    DlPauseAllToggle,
    CalSelect(String),
    CalToday,
    HealthToggle(ServiceKind),
    SvcStop(ServiceKind),
    RelExpand(usize),
    LibViewToggle(ArrKind),
    HeroGo(usize),
}

// ------------------------------------------------------------------- data

#[derive(Default)]
struct DlData {
    loaded: bool,
    sab: Option<SabQueue>,
    sab_err: Option<String>,
    nzb_status: Option<NzbGetStatus>,
    nzb_groups: Vec<NzbGetGroup>,
    nzb_err: Option<String>,
    jobs: Vec<CombinedJob>,
    sab_cats: Vec<String>,
    sab_hist: Vec<SabHistoryItem>,
    nzb_hist: Vec<NzbGetHistoryItem>,
    hist_loaded: bool,
}

#[derive(Default)]
struct ArrData {
    loaded: bool,
    version: String,
    status_err: Option<String>,
    health: Vec<HealthItem>,
    library: Vec<LibraryItem>,
    lib_err: Option<String>,
    missing: Vec<MissingItem>,
    missing_total: u32,
    missing_err: Option<String>,
    queue: Vec<ArrQueueItem>,
    queue_total: u32,
    queue_err: Option<String>,
    /// Lidarr: full album catalogue for the artist detail screen.
    albums: Vec<Album>,
    albums_for: Option<i64>,
    albums_err: Option<String>,
}

#[derive(Default)]
struct AddState {
    term: String,
    results: Vec<LookupItem>,
    searched: bool,
    err: Option<String>,
    picked: Option<usize>,
    roots: Vec<RootFolder>,
    root_idx: usize,
    profiles: Vec<QualityProfile>,
    prof_idx: usize,
    monitored: bool,
}

struct SvcState {
    up: bool,
    version: String,
    err: String,
}

// -------------------------------------------------------------------- app

struct App {
    journal: violet::store::Journal,
    /// Persisted config — credentials land here ONLY after a live probe
    /// said Connected.
    cfg: ServicesConfig,
    /// Working copy the setup/settings screens edit.
    draft: ServicesConfig,
    probes: HashMap<ServiceKind, ProbeResult>,
    svc: HashMap<ServiceKind, SvcState>,
    stack: Vec<Screen>,
    scroll: f32,
    content_h: f32,
    notice: Option<String>,
    notice_until: Option<Instant>,
    dl: DlData,
    dl_at: Option<Instant>,
    sab_limit_pct: u32,
    nzb_rate_kbps: u32,
    sonarr: ArrData,
    radarr: ArrData,
    lidarr: ArrData,
    home_cal: Vec<CombinedCalendarEntry>,
    home_cal_err: Option<String>,
    cal: Vec<CombinedCalendarEntry>,
    cal_errs: Vec<String>,
    cal_loaded: bool,
    episodes: Vec<arr360::arr::Episode>,
    episodes_for: Option<i64>,
    episodes_err: Option<String>,
    releases: Vec<Release>,
    releases_label: String,
    releases_err: Option<String>,
    confirm_delete: Option<(DownloadOwner, String)>,
    add: AddState,
    add_client: DownloadOwner,
    add_url: String,
    add_category: String,
    /// Typed NZBGet category (keyboard entry from a job row).
    nzb_cat_input: String,
    add_cats: Vec<String>,
    kb: Keyboard,
    fonts: Fonts,
    art: image::ImageCache,
    art_tried: HashSet<String>,
    tab_pill: fp::spring::Motion,
    trans: fp::spring::Motion,
    centre_s: fp::spring::Motion,
    top_spring: Option<fp::spring::Motion>,
    centre_rect: Option<Rect>,
    drawer_open: bool,
    drawer_x: fp::spring::Motion,
    boot: Instant,
    editing: Option<Field>,
    edit_buf: String,
    touch: TouchState,
    /// Modern pass: the hit rect currently under the finger (device px),
    /// drawn pressed. Held for a minimum beat after touch-down so the
    /// press state reads as a physical press, not a flicker.
    sheet: Option<Sheet>,
    sheet_y: fp::spring::Motion,
    dl_history_seg: bool,
    dl_seg_x: fp::spring::Motion,
    series_episodes_seg: bool,
    series_seg_x: fp::spring::Motion,
    lib_filter: [u8; 3],
    lib_recent: [bool; 3],
    speed_hist: Vec<u64>,
    dl_filter: u8,
    dl_sort_prog: bool,
    dl_cat_idx: usize,
    cal_sel: String,
    health_sel: Option<ServiceKind>,
    rel_expanded: Option<usize>,
    grabbed_idx: Option<usize>,
    hero_idx: usize,
    lib_list: [bool; 3],
    pressed: Option<Rect>,
    press_until: Option<Instant>,
    /// Modern pass: momentum — the scroll velocity (logical px/s) a
    /// flick leaves behind, decayed by the frame loop after lift-off.
    fling: f32,
}

#[derive(Default)]
struct TouchState {
    down: Option<(i32, i32)>,
    last_y: i32,
    scrolled: bool,
    /// Smoothed drag velocity, logical px/s (positive = scrolling down).
    vel: f32,
    last_t: Option<Instant>,
}

type Hit = (Rect, Action);

impl App {
    fn screen(&self) -> &Screen {
        self.stack.last().expect("stack never empty")
    }

    fn cfg_of(&self, kind: ServiceKind) -> Option<ServiceConfig> {
        self.cfg.get(kind).cloned()
    }
    fn draft_of(&self, kind: ServiceKind) -> ServiceConfig {
        self.draft.get(kind).cloned().unwrap_or_else(|| ServiceConfig::new(kind, DEFAULT_HOST))
    }
    fn draft_set(&mut self, svc: ServiceConfig) {
        if let Some(s) = self.draft.services.iter_mut().find(|s| s.kind == svc.kind) {
            *s = svc;
        } else {
            self.draft.services.push(svc);
        }
    }
    fn save_cfg(&mut self) {
        self.journal.save_str(&model::config_to_json(&self.cfg));
    }
    fn persist_service(&mut self, svc: ServiceConfig) {
        if let Some(s) = self.cfg.services.iter_mut().find(|s| s.kind == svc.kind) {
            *s = svc;
        } else {
            self.cfg.services.push(svc);
        }
        self.save_cfg();
    }

    // -- client constructors (config values only, production transport) --
    fn sab(&self) -> Option<SabClient<NetTransport>> {
        self.cfg_of(ServiceKind::Sabnzbd).map(|c| SabClient::new(c, NetTransport))
    }
    fn nzbget(&self) -> Option<NzbGetClient<NetTransport>> {
        self.cfg_of(ServiceKind::NzbGet).map(|c| NzbGetClient::new(c, NetTransport))
    }
    fn arr(&self, kind: ArrKind) -> Option<ArrClient<NetTransport>> {
        self.cfg_of(kind.service_kind()).map(|c| ArrClient::new(kind, c, NetTransport))
    }

    fn note(&mut self, msg: impl Into<String>) {
        self.notice = Some(msg.into());
        self.notice_until = Some(Instant::now() + Duration::from_secs(4));
    }

    fn set_svc(&mut self, kind: ServiceKind, r: &Result<(), String>, version: String) {
        match r {
            Ok(_) => self.svc.insert(kind, SvcState { up: true, version, err: String::new() }),
            Err(e) => self.svc.insert(kind, SvcState { up: false, version: String::new(), err: e.clone() }),
        };
    }
}

// ------------------------------------------------------------- data loads

impl App {
    fn load_downloads(&mut self) {
        self.dl.loaded = true;
        self.dl_at = Some(Instant::now());
        let mut sab_jobs: Vec<arr360::sab::SabJob> = Vec::new();
        let mut nzb_groups: Vec<NzbGetGroup> = Vec::new();
        match self.sab() {
            None => {
                self.dl.sab = None;
                self.dl.sab_err = Some("SABnzbd is not set up yet.".into());
                self.set_svc(ServiceKind::Sabnzbd, &Err("not set up".to_string()), String::new());
            }
            Some(c) => match c.queue() {
                Ok(q) => {
                    // Initialise the speed-limit control from SABnzbd's own
                    // read-back value, not a blind "No limit" default.
                    if let Some(p) = model::sab_limit_from_readback(q.speed_limit.as_deref()) {
                        self.sab_limit_pct = p;
                    }
                    sab_jobs = q.jobs.clone();
                    self.dl.sab_cats = q.categories.clone();
                    self.set_svc(ServiceKind::Sabnzbd, &Ok(()), q.version.clone());
                    self.dl.sab = Some(q);
                    self.dl.sab_err = None;
                }
                Err(e) => {
                    self.dl.sab = None;
                    self.dl.sab_err = Some(format!("SABnzbd is Down — {e}"));
                    self.set_svc(ServiceKind::Sabnzbd, &Err(e.to_string()), String::new());
                }
            },
        }
        match self.nzbget() {
            None => {
                self.dl.nzb_status = None;
                self.dl.nzb_groups = Vec::new();
                self.dl.nzb_err = Some("NZBGet is not set up yet.".into());
                self.set_svc(ServiceKind::NzbGet, &Err("not set up".to_string()), String::new());
            }
            Some(c) => match c.status().and_then(|st| c.list_groups().map(|g| (st, g))) {
                Ok((st, groups)) => {
                    nzb_groups = groups;
                    if st.rate_limit_bps > 0 && self.dl_at.is_some() {
                        self.nzb_rate_kbps = (st.rate_limit_bps / 1024) as u32;
                    }
                    match c.version() {
                        Ok(v) => self.set_svc(ServiceKind::NzbGet, &Ok(()), v),
                        Err(_) => self.set_svc(ServiceKind::NzbGet, &Ok(()), String::new()),
                    }
                    self.dl.nzb_status = Some(st);
                    self.dl.nzb_err = None;
                }
                Err(e) => {
                    self.dl.nzb_status = None;
                    self.dl.nzb_err = Some(format!("NZBGet is Down — {e}"));
                    self.set_svc(ServiceKind::NzbGet, &Err(e.to_string()), String::new());
                }
            },
        }
        self.dl.nzb_groups = nzb_groups.clone();
        self.dl.jobs = merge_downloads(&sab_jobs, &nzb_groups);
        { let sp = combined_totals(&self.dl.jobs).total_speed_bps; self.speed_hist.push(sp); if self.speed_hist.len() > 30 { self.speed_hist.remove(0); } }
        if matches!(self.screen(), Screen::Home) { self.hero_idx = self.hero_idx.wrapping_add(1); }
    }

    fn load_history(&mut self) {
        self.dl.hist_loaded = true;
        if let Some(c) = self.sab() {
            match c.history(20) {
                Ok(h) => self.dl.sab_hist = h,
                Err(e) => self.note(format!("SABnzbd history: {e}")),
            }
        }
        if let Some(c) = self.nzbget() {
            match c.history(false) {
                Ok(h) => self.dl.nzb_hist = h,
                Err(e) => self.note(format!("NZBGet history: {e}")),
            }
        }
    }

    fn load_arr(&mut self, kind: ArrKind) {
        let sk = kind.service_kind();
        let mut d = ArrData { loaded: true, ..Default::default() };
        match self.arr(kind) {
            None => {
                d.status_err = Some(format!("{} is not set up yet.", sk.name()));
                self.set_svc(sk, &Err("not set up".to_string()), String::new());
            }
            Some(c) => {
                match c.system_status() {
                    Ok(s) => {
                        d.version = s.version.clone();
                        self.set_svc(sk, &Ok(()), s.version);
                    }
                    Err(e) => {
                        d.status_err = Some(e.to_string());
                        self.set_svc(sk, &Err(e.to_string()), String::new());
                    }
                }
                if d.status_err.is_none() {
                    if let Ok(h) = c.health() {
                        d.health = h;
                    }
                    match c.library() {
                        Ok(l) => d.library = l,
                        Err(e) => d.lib_err = Some(e.to_string()),
                    }
                    match c.wanted_missing(1, PAGE) {
                        Ok(p) => {
                            d.missing_total = p.total_records;
                            d.missing = p.records;
                        }
                        Err(e) => d.missing_err = Some(e.to_string()),
                    }
                    match c.queue(1, PAGE) {
                        Ok(p) => {
                            d.queue_total = p.total_records;
                            d.queue = p.records;
                        }
                        Err(e) => d.queue_err = Some(e.to_string()),
                    }
                }
            }
        }
        let ids: Vec<i64> = d.library.iter().map(|i| i.id).collect();
        match kind {
            ArrKind::Sonarr => self.sonarr = d,
            ArrKind::Radarr => self.radarr = d,
            ArrKind::Lidarr => self.lidarr = d,
        }
        for id in ids {
            self.load_art(kind, id, "poster", 256);
        }
    }

    /// Fetch + decode one mediacover image into the ArtCache (synchronous;
    /// a placeholder tile is drawn until the image lands). Logs timing as
    /// `360arr: art <kind> <id> <poster|fanart> <ms> ms`.
    fn load_art(&mut self, kind: ArrKind, id: i64, which: &str, max_w: u32) {
        let key = art_key(kind, id, which);
        if self.art.peek(&key).is_some() {
            return; // already decoded and cached
        }
        if self.art_tried.contains(&key) {
            return; // known 404 — do not refetch
        }
        let Some(c) = self.arr(kind) else { return };
        let t = Instant::now();
        match c.mediacover_bytes(id, which) {
            Ok(Some(bytes)) => match image::decode(&bytes, max_w) {
                Some(img) => {
                    let img = if which == "poster" { rounded_img(&img, 20) } else { img };
                    println!("360arr: art {} {} {} {} ms", kind.name().to_lowercase(), id, which, t.elapsed().as_millis());
                    self.art.insert(key.clone(), Rc::new(img));
                }
                None => {
                    println!("360arr: art {} {} {} decode-failed {} ms", kind.name().to_lowercase(), id, which, t.elapsed().as_millis());
                    self.art_tried.remove(&key);
                }
            },
            Ok(None) => {
                println!("360arr: art {} {} {} 404 {} ms", kind.name().to_lowercase(), id, which, t.elapsed().as_millis());
                self.art_tried.insert(key.clone());
            }
            Err(e) => {
                println!("360arr: art {} {} {} failed {} {} ms", kind.name().to_lowercase(), id, which, e, t.elapsed().as_millis());
                self.art_tried.remove(&key);
            }
        }
    }

    fn load_detail_art(&mut self, kind: ArrKind, id: i64) {
        self.load_art(kind, id, "fanart", 720);
        self.load_art(kind, id, "poster", 342);
    }

    fn arr_data(&self, kind: ArrKind) -> &ArrData {
        match kind {
            ArrKind::Sonarr => &self.sonarr,
            ArrKind::Radarr => &self.radarr,
            ArrKind::Lidarr => &self.lidarr,
        }
    }

    fn load_calendar(&mut self, home_only: bool) {
        let now = violet::time::now_utc();
        let (start, end) = model::calendar_range(now, 7);
        let mut parts: [Vec<arr360::arr::ArrCalendarEntry>; 3] = Default::default();
        let mut errs: Vec<String> = Vec::new();
        for (i, kind) in [ArrKind::Sonarr, ArrKind::Radarr, ArrKind::Lidarr].iter().enumerate() {
            match self.arr(*kind) {
                None => errs.push(format!("{} is not set up yet.", kind.name())),
                Some(c) => match c.calendar(&start, &end) {
                    Ok(v) => parts[i] = v,
                    Err(e) => errs.push(format!("{} calendar: {e}", kind.name())),
                },
            }
        }
        let merged = merge_calendar(&parts[0], &parts[1], &parts[2]);
        if home_only {
            self.home_cal = merged.iter().take(3).cloned().collect();
            self.home_cal_err = if errs.len() == 3 { Some(errs.join(" ")) } else { None };
        } else {
            self.cal = merged;
            self.cal_errs = errs;
            self.cal_loaded = true;
        }
    }

    fn load_albums(&mut self, artist_id: i64) {
        self.lidarr.albums_for = Some(artist_id);
        self.lidarr.albums_err = None;
        match self.arr(ArrKind::Lidarr) {
            None => self.lidarr.albums_err = Some("Lidarr is not set up yet.".into()),
            Some(c) => match c.albums_of(artist_id) {
                Ok(a) => self.lidarr.albums = a,
                Err(e) => {
                    self.lidarr.albums = Vec::new();
                    self.lidarr.albums_err = Some(e.to_string());
                }
            },
        }
    }

    fn load_episodes(&mut self, series_id: i64) {
        self.episodes_for = Some(series_id);
        self.episodes_err = None;
        match self.arr(ArrKind::Sonarr) {
            None => self.episodes_err = Some("Sonarr is not set up yet.".into()),
            Some(c) => match c.episodes(series_id) {
                Ok(e) => self.episodes = e,
                Err(e) => {
                    self.episodes = Vec::new();
                    self.episodes_err = Some(e.to_string());
                }
            },
        }
    }

    fn load_releases(&mut self, screen: &Screen) {
        self.releases = Vec::new();
        self.releases_err = None;
        match screen {
            Screen::TvReleases(ep_id, label) => {
                self.releases_label = label.clone();
                match self.arr(ArrKind::Sonarr) {
                    None => self.releases_err = Some("Sonarr is not set up yet.".into()),
                    Some(c) => match c.release_search_episode(*ep_id) {
                        Ok(r) => self.releases = r,
                        Err(e) => self.releases_err = Some(e.to_string()),
                    },
                }
            }
            Screen::MovieReleases(movie_id, label) => {
                self.releases_label = label.clone();
                match self.arr(ArrKind::Radarr) {
                    None => self.releases_err = Some("Radarr is not set up yet.".into()),
                    Some(c) => match c.release_search_movie(*movie_id) {
                        Ok(r) => self.releases = r,
                        Err(e) => self.releases_err = Some(e.to_string()),
                    },
                }
            }
            _ => {}
        }
    }

    /// Refresh whatever the current screen shows. Called on screen open,
    /// on the manual Refresh control, on focus regain, and (Downloads
    /// only) by the 5-second foreground poll.
    fn refresh(&mut self) {
        let screen = self.screen().clone();
        match &screen {
            Screen::Home => {
                self.load_downloads();
                for k in [ArrKind::Sonarr, ArrKind::Radarr, ArrKind::Lidarr] {
                    // Home needs health + version per *arr; the full tab
                    // load is the same calls, so reuse it.
                    if !self.arr_data(k).loaded {
                        self.load_arr(k);
                    } else {
                        // Light status re-check so the health card is fresh.
                        if let Some(c) = self.arr(k) {
                            match c.system_status() {
                                Ok(s) => {
                                    let v = s.version.clone();
                                    if let Ok(h) = c.health() {
                                        match k {
                                            ArrKind::Sonarr => self.sonarr.health = h,
                                            ArrKind::Radarr => self.radarr.health = h,
                                            ArrKind::Lidarr => self.lidarr.health = h,
                                        }
                                    }
                                    self.set_svc(k.service_kind(), &Ok(()), v);
                                }
                                Err(e) => self.set_svc(k.service_kind(), &Err(e.to_string()), String::new()),
                            }
                        }
                    }
                }
                self.load_calendar(true);
                { let ids: Vec<i64> = self.sonarr.library.iter().take(5).map(|i| i.id).collect(); for id in ids { self.load_art(ArrKind::Sonarr, id, "fanart", 720); } }
            }
            Screen::Downloads => self.load_downloads(),
            Screen::DlHistory => {
                if !self.dl.loaded {
                    self.load_downloads();
                }
                self.load_history();
            }
            Screen::AddNzb => {
                self.load_add_cats();
            }
            Screen::Tv | Screen::TvWanted | Screen::TvQueue => self.load_arr(ArrKind::Sonarr),
            Screen::TvDetail(id) => {
                if !self.sonarr.loaded {
                    self.load_arr(ArrKind::Sonarr);
                }
                self.load_detail_art(ArrKind::Sonarr, *id);
                if self.episodes_for != Some(*id) {
                    self.load_episodes(*id);
                }
            }
            Screen::TvReleases(..) | Screen::MovieReleases(..) => self.load_releases(&screen),
            Screen::Movies | Screen::MovieWanted | Screen::MovieQueue => self.load_arr(ArrKind::Radarr),
            Screen::MovieDetail(id) => {
                self.load_arr(ArrKind::Radarr);
                self.load_detail_art(ArrKind::Radarr, *id);
            }
            Screen::Music | Screen::MusicWanted | Screen::MusicQueue => self.load_arr(ArrKind::Lidarr),
            Screen::MusicDetail(id) => {
                if !self.lidarr.loaded {
                    self.load_arr(ArrKind::Lidarr);
                }
                self.load_detail_art(ArrKind::Lidarr, *id);
                if self.lidarr.albums_for != Some(*id) {
                    self.load_albums(*id);
                }
            }
            Screen::Calendar => self.load_calendar(false),
            Screen::Setup | Screen::SetupEdit(_) | Screen::TvAdd | Screen::MovieAdd | Screen::MusicAdd | Screen::More => {}
        }
    }

    fn load_add_cats(&mut self) {
        self.add_cats = match self.add_client {
            DownloadOwner::Sabnzbd => match self.sab() {
                Some(c) => c.categories().unwrap_or_default(),
                None => Vec::new(),
            },
            DownloadOwner::NzbGet => {
                // NZBGet has no category-list call in the pinned client;
                // its categories are the ones its queue groups already use.
                let mut cats: Vec<String> = Vec::new();
                if let Some(c) = self.nzbget() {
                    if let Ok(groups) = c.list_groups() {
                        for g in groups {
                            if !g.category.is_empty() && !cats.contains(&g.category) {
                                cats.push(g.category);
                            }
                        }
                    }
                }
                cats
            }
        };
        if !self.add_cats.is_empty() && !self.add_cats.contains(&self.add_category) {
            self.add_category = self.add_cats[0].clone();
        }
    }
}

// ---------------------------------------------------------------- actions

impl App {
    fn go(&mut self, screen: Screen) {
        self.trans.set(1.0); self.trans.aim(0.0);
        if matches!(screen, Screen::TvAdd | Screen::MovieAdd | Screen::MusicAdd) {
            self.add = AddState::default();
        }
        self.stack.push(screen);
        self.scroll = 0.0;
        self.sheet = None;
        self.confirm_delete = None;
        self.stop_editing();
        self.refresh();
    }

    fn go_tab(&mut self, tab: Tab) {
        // Re-tapping the active tab pops its stack to root; at the root
        // already, the scroll back to top ANIMATES (top_spring) instead
        // of jumping. Switching tabs fades through (trans).
        let retap_root = self.screen().tab() == tab && self.stack.len() == 1;
        if retap_root && self.scroll > 1.0 {
            let mut m = fp::spring::Motion::at(self.scroll); m.aim(0.0); self.top_spring = Some(m);
        } else {
            self.trans.set(1.0); self.trans.aim(0.0);
        }
        self.sheet = None;
        self.tab_pill.aim(bar_slot_cx(tab_slot(tab)));
        self.stack = vec![Screen::root(tab)];
        self.scroll = 0.0;
        self.confirm_delete = None;
        self.stop_editing();
        self.refresh();
    }

    fn back(&mut self) {
        if self.stack.len() > 1 {
            self.trans.set(1.0); self.trans.aim(0.0);
            self.stack.pop();
            self.scroll = 0.0;
            self.sheet = None;
            self.confirm_delete = None;
            self.stop_editing();
            self.refresh();
        }
    }

    fn act(&mut self, a: Action) {
        match a {
            Action::Go(s) => self.go(s),
            Action::TabGo(t) => { self.drawer_open = false; self.drawer_x.aim(0.0); self.go_tab(t) }
            Action::OpenDrawer => { if self.sheet.is_none() { self.drawer_open = true; self.drawer_x.aim(1.0); } }
            Action::CloseDrawer => { self.drawer_open = false; self.drawer_x.aim(0.0); }
            Action::Back => self.back(),
            Action::LauncherHome => violet::device::home(),
            Action::Refresh => {
                // Force full reload of the visible tab's data.
                self.dl.loaded = false;
                self.sonarr.loaded = false;
                self.radarr.loaded = false;
                self.lidarr.loaded = false;
                self.cal_loaded = false;
                self.episodes_for = None;
                self.lidarr.albums_for = None;
                self.refresh();
            }
            Action::FieldTap(f) => self.start_editing(f),
            Action::DoneTyping => self.commit_edit(),
            Action::TestService(kind) => self.test_service(kind),
            Action::SabPauseAll => {
                let r = self.sab().map(|c| c.pause_all());
                self.after_dl(r, "SABnzbd paused — all jobs held.");
            }
            Action::SabResumeAll => {
                let r = self.sab().map(|c| c.resume_all());
                self.after_dl(r, "SABnzbd resumed.");
            }
            Action::NzbPauseAll => {
                let r = self.nzbget().map(|c| c.pause_download().map(|_| ()));
                self.after_dl(r, "NZBGet paused — all groups held.");
            }
            Action::NzbResumeAll => {
                let r = self.nzbget().map(|c| c.resume_download().map(|_| ()));
                self.after_dl(r, "NZBGet resumed.");
            }
            Action::JobPause(owner, id) => { self.sheet = None; self.job_pause_resume(owner, &id, true) }
            Action::JobResume(owner, id) => { self.sheet = None; self.job_pause_resume(owner, &id, false) }
            Action::JobPriority(owner, id) => { self.sheet = None; self.job_priority(owner, &id) }
            Action::JobCategory(owner, id) => { self.sheet = None; self.job_category(owner, &id) }
            Action::JobCategoryType(id) => {
                let gid: i64 = id.parse().unwrap_or(0);
                self.nzb_cat_input = self.dl.nzb_groups.iter().find(|g| g.id == gid).map(|g| g.category.clone()).unwrap_or_default();
                self.start_editing(Field::JobCategory(gid));
            }
            Action::JobMoveTop(id) => {
                let gid: i64 = id.parse().unwrap_or(0);
                let r = self.nzbget().map(|c| c.edit_queue(EditAction::MoveTop, &[gid]).map(|_| ()));
                self.after_dl(r, "Moved to the top of the NZBGet queue.");
            }
            Action::JobMoveBottom(id) => {
                let gid: i64 = id.parse().unwrap_or(0);
                let r = self.nzbget().map(|c| c.edit_queue(EditAction::MoveBottom, &[gid]).map(|_| ()));
                self.after_dl(r, "Moved to the bottom of the NZBGet queue.");
            }
            Action::JobDeleteAsk(owner, id, _name) => {
                self.confirm_delete = Some((owner, id));
            }
            Action::JobDelete(owner, id, with_files) => {
                self.sheet = None;
                self.confirm_delete = None;
                let r = match owner {
                    DownloadOwner::Sabnzbd => self.sab().map(|c| c.delete_job(&id, with_files)),
                    DownloadOwner::NzbGet => {
                        let gid: i64 = id.parse().unwrap_or(0);
                        self.nzbget().map(|c| c.edit_queue(EditAction::Delete, &[gid]).map(|_| ()))
                    }
                };
                let msg = if with_files { "Deleted, with its files." } else { "Deleted." };
                self.after_dl(r, msg);
            }
            Action::ConfirmCancel => self.confirm_delete = None,
            Action::SabLimitCycle => {
                let next = model::sab_next_limit(self.sab_limit_pct);
                match self.sab() {
                    None => self.note("SABnzbd is not set up yet."),
                    Some(c) => match c.set_speedlimit(&next.to_string()) {
                        Ok(()) => {
                            self.sab_limit_pct = next;
                            self.note(format!("SABnzbd speed limit: {}.", model::sab_limit_words(next)));
                        }
                        Err(e) => self.note(format!("SABnzbd refused the speed limit: {e}")),
                    },
                }
            }
            Action::NzbLimitCycle => {
                let next = model::nzbget_next_rate(self.nzb_rate_kbps);
                match self.nzbget() {
                    None => self.note("NZBGet is not set up yet."),
                    Some(c) => match c.set_rate_kbps(next) {
                        Ok(_) => {
                            self.nzb_rate_kbps = next;
                            self.note(format!("NZBGet speed limit: {}.", model::nzbget_rate_words(next)));
                        }
                        Err(e) => self.note(format!("NZBGet refused the speed limit: {e}")),
                    },
                }
            }
            Action::AddClientCycle => {
                self.add_client = match self.add_client {
                    DownloadOwner::Sabnzbd => DownloadOwner::NzbGet,
                    DownloadOwner::NzbGet => DownloadOwner::Sabnzbd,
                };
                self.add_category = String::new();
                self.load_add_cats();
            }
            Action::AddCategoryCycle => {
                if !self.add_cats.is_empty() {
                    let idx = self.add_cats.iter().position(|c| *c == self.add_category).map(|i| (i + 1) % self.add_cats.len()).unwrap_or(0);
                    self.add_category = self.add_cats[idx].clone();
                }
            }
            Action::AddNzbSubmit => self.add_submit(),
            Action::ToggleMonitored(kind, id, to) => { self.sheet = None;
                match self.arr(kind) {
                    None => self.note(format!("{} is not set up yet.", kind.name())),
                    Some(c) => match c.set_monitored(id, to) {
                        Ok(item) => {
                            self.note(format!("{} is now {}.", item.title, if to { "Monitored" } else { "Not monitored" }));
                            self.load_arr(kind);
                            if kind == ArrKind::Sonarr {
                                self.episodes_for = None;
                            }
                        }
                        Err(e) => self.note(format!("{} refused the change: {e}", kind.name())),
                    },
                }
            }
            Action::SeriesSearch(id) => { self.sheet = None;
                let r = self.arr(ArrKind::Sonarr).map(|c| c.series_search(id).map(|_| ()));
                self.after_cmd(r, "Sonarr");
            }
            Action::SeasonSearch(id, season) => {
                let r = self.arr(ArrKind::Sonarr).map(|c| c.season_search(id, season).map(|_| ()));
                self.after_cmd(r, "Sonarr");
            }
            Action::EpisodeSearch(id) => {
                let r = self.arr(ArrKind::Sonarr).map(|c| c.episode_search(&[id]).map(|_| ()));
                self.after_cmd(r, "Sonarr");
            }
            Action::MissingSearch => {
                let r = self.arr(ArrKind::Sonarr).map(|c| c.missing_episode_search().map(|_| ()));
                self.after_cmd(r, "Sonarr");
            }
            Action::MovieSearch(id) => { self.sheet = None;
                let r = self.arr(ArrKind::Radarr).map(|c| c.movies_search(&[id]).map(|_| ()));
                self.after_cmd(r, "Radarr");
            }
            Action::ArtistSearch(id) => { self.sheet = None;
                let r = self.arr(ArrKind::Lidarr).map(|c| c.artist_search(id).map(|_| ()));
                self.after_cmd(r, "Lidarr");
            }
            Action::AlbumSearch(id) => {
                let r = self.arr(ArrKind::Lidarr).map(|c| c.album_search(&[id]).map(|_| ()));
                self.after_cmd(r, "Lidarr");
            }
            Action::ReleaseGrab(idx) => {
                self.grabbed_idx = Some(idx);
                if let Some(rel) = self.releases.get(idx).cloned() {
                    let kind = match self.screen() {
                        Screen::MovieReleases(..) => ArrKind::Radarr,
                        _ => ArrKind::Sonarr,
                    };
                    match self.arr(kind) {
                        None => self.note(format!("{} is not set up yet.", kind.name())),
                        Some(c) => match c.release_push(&rel) {
                            Ok(_) => self.note(format!("Grab started — {} is downloading that release.", kind.name())),
                            Err(e) => self.note(format!("{} refused the grab: {e}", kind.name())),
                        },
                    }
                }
            }
            Action::LookupSubmit(kind) => self.lookup_submit(kind),
            Action::LookupPick(idx) => {
                self.add.picked = Some(idx);
                self.load_add_options();
            }
            Action::RootCycle => {
                if !self.add.roots.is_empty() {
                    self.add.root_idx = (self.add.root_idx + 1) % self.add.roots.len();
                }
            }
            Action::ProfileCycle => {
                if !self.add.profiles.is_empty() {
                    self.add.prof_idx = (self.add.prof_idx + 1) % self.add.profiles.len();
                }
            }
            Action::AddMonitoredToggle => self.add.monitored = !self.add.monitored,
            Action::AddSubmit(kind) => self.add_item_submit(kind),
            Action::Retest(kind) => self.test_service(kind),
            Action::RetestAll => { for k in ServiceKind::all() { self.test_service(k); } self.note("Re-tested all five services — states above are live."); }
            Action::CentreAction => {
                // The floating bar's raised centre button: one context
                // action per tab root, fired through the same act() paths
                // as the on-screen controls it mirrors.
                match self.screen().tab() {
                    Tab::Home => self.act(Action::Refresh),
                    Tab::Downloads => self.act(Action::DlPauseAllToggle),
                    Tab::Tv => self.go(Screen::TvAdd),
                    Tab::Movies => self.go(Screen::MovieAdd),
                    Tab::Music => self.go(Screen::MusicAdd),
                    Tab::Calendar => self.act(Action::CalToday),
                    Tab::More => self.act(Action::RetestAll),
                }
            }
            Action::OpenJobSheet(owner, id) => {
                if let Some(j) = self.dl.jobs.iter().find(|j| j.owner == owner && j.owner_id == id).cloned() {
                    let paused = j.status.eq_ignore_ascii_case("Paused") || j.status.eq_ignore_ascii_case("PAUSED");
                    self.sheet = Some(Sheet::Job { owner, id, name: j.name.clone(), paused, delete_open: false });
                    self.sheet_y.set(800.0); self.sheet_y.aim(0.0);
                }
            }
            Action::OpenItemSheet(kind, id) => {
                if let Some(it) = self.arr_data(kind).library.iter().find(|i| i.id == id).cloned() {
                    self.sheet = Some(Sheet::Item { kind, id, title: it.title.clone(), monitored: it.monitored });
                    self.sheet_y.set(800.0); self.sheet_y.aim(0.0);
                }
            }
            Action::SheetClose => { self.sheet = None; }
            Action::SheetDeleteOpen => { if let Some(Sheet::Job { delete_open, .. }) = &mut self.sheet { *delete_open = true; } }
            Action::SegDownloads(hist) => { self.dl_history_seg = hist; self.dl_seg_x.aim(if hist { 180.0 } else { 20.0 }); if hist && !self.dl.hist_loaded { self.load_history(); } }
            Action::SegSeries(eps) => { self.series_episodes_seg = eps; self.series_seg_x.aim(if eps { 180.0 } else { 20.0 }); }
            Action::LibFilter(kind, f) => { self.lib_filter[kind_idx(kind)] = f; self.scroll = 0.0; }
            Action::LibSort(kind) => { let i = kind_idx(kind); self.lib_recent[i] = !self.lib_recent[i]; self.scroll = 0.0; }
            Action::HealthGo => self.go_tab(Tab::More),
            Action::DlFilter(f) => { self.dl_filter = f; self.dl_history_seg = f == 3; if f == 3 && !self.dl.hist_loaded { self.load_history(); } self.scroll = 0.0; }
            Action::DlSortToggle => { self.dl_sort_prog = !self.dl_sort_prog; }
            Action::DlCatCycle => { self.dl_cat_idx += 1; }
            Action::DlPauseAllToggle => {
                let any_paused = self.dl.sab.as_ref().map(|q| q.paused).unwrap_or(false) || self.dl.nzb_status.as_ref().map(|st| st.download_paused).unwrap_or(false);
                if any_paused {
                    let r1 = self.sab().map(|c| c.resume_all()); let _ = r1;
                    let r2 = self.nzbget().map(|c| c.resume_download().map(|_| ())); let _ = r2;
                    self.note("All download clients resumed.");
                } else {
                    let r1 = self.sab().map(|c| c.pause_all()); let _ = r1;
                    let r2 = self.nzbget().map(|c| c.pause_download().map(|_| ())); let _ = r2;
                    self.note("All download clients paused — every job held.");
                }
                self.load_downloads();
            }
            Action::CalSelect(day) => { self.cal_sel = day; }
            Action::CalToday => { self.cal_sel = String::new(); self.scroll = 0.0; }
            Action::HealthToggle(kind) => { self.health_sel = if self.health_sel == Some(kind) { None } else { Some(kind) }; }
            Action::SvcStop(kind) => {
                match kind {
                    ServiceKind::Sabnzbd => { let r = self.sab().map(|c| c.pause_all()); self.after_dl(r, "SABnzbd stopped — all jobs held."); }
                    ServiceKind::NzbGet => { let r = self.nzbget().map(|c| c.pause_download().map(|_| ())); self.after_dl(r, "NZBGet stopped — all groups held."); }
                    _ => self.note(format!("{} has no remote stop in its API — Stop is a download-client action.", kind.name())),
                }
            }
            Action::RelExpand(i) => { self.rel_expanded = if self.rel_expanded == Some(i) { None } else { Some(i) }; }
            Action::LibViewToggle(kind) => { let i = kind_idx(kind); self.lib_list[i] = !self.lib_list[i]; self.scroll = 0.0; }
            Action::HeroGo(idx) => {
                let items: Vec<i64> = self.sonarr.library.iter().take(5).map(|i| i.id).collect();
                if let Some(id) = items.get(idx).copied() { self.go(Screen::TvDetail(id)); }
            }
            Action::NextUp(idx) => {
                if let Some(e) = self.home_cal.get(idx).cloned() {
                    let kind = match e.source { ServiceKind::Sonarr => ArrKind::Sonarr, ServiceKind::Radarr => ArrKind::Radarr, _ => ArrKind::Lidarr };
                    let want = if e.entry.owner_title.is_empty() { e.entry.title.clone() } else { e.entry.owner_title.clone() };
                    let found = self.arr_data(kind).library.iter().find(|i| i.title == want || i.title == e.entry.title).map(|i| i.id);
                    match found { Some(id) => self.go(match kind { ArrKind::Sonarr => Screen::TvDetail(id), ArrKind::Radarr => Screen::MovieDetail(id), ArrKind::Lidarr => Screen::MusicDetail(id) }), None => self.go_tab(Tab::Calendar) }
                }
            }
        }
    }

    fn after_dl(&mut self, r: Option<arr360::config::Result<()>>, ok_msg: &str) {
        match r {
            None => self.note("That download client is not set up yet."),
            Some(Ok(())) => {
                self.note(ok_msg);
                self.load_downloads();
            }
            Some(Err(e)) => self.note(format!("The download client refused: {e}")),
        }
    }

    fn after_cmd(&mut self, r: Option<arr360::config::Result<()>>, name: &str) {
        match r {
            None => self.note(format!("{name} is not set up yet.")),
            Some(Ok(())) => self.note("Search started"),
            Some(Err(e)) => self.note(format!("{name} refused the search: {e}")),
        }
    }

    fn job_pause_resume(&mut self, owner: DownloadOwner, id: &str, pause: bool) {
        let r = match owner {
            DownloadOwner::Sabnzbd => self.sab().map(|c| if pause { c.pause_job(id) } else { c.resume_job(id) }),
            DownloadOwner::NzbGet => {
                let gid: i64 = id.parse().unwrap_or(0);
                let act = if pause { EditAction::Pause } else { EditAction::Resume };
                self.nzbget().map(|c| c.edit_queue(act, &[gid]).map(|_| ()))
            }
        };
        self.after_dl(r, if pause { "Paused." } else { "Resumed." });
    }

    fn job_priority(&mut self, owner: DownloadOwner, id: &str) {
        let job = self.dl.jobs.iter().find(|j| j.owner == owner && j.owner_id == id).cloned();
        let Some(job) = job else { return };
        match owner {
            DownloadOwner::Sabnzbd => {
                // The combined model carries no priority; read it from the SAB job itself.
                let cur = self.dl.sab.as_ref().and_then(|q| q.jobs.iter().find(|j| j.nzo_id == id)).map(|j| j.priority.clone()).unwrap_or_default();
                let next = model::sab_next_priority(&cur);
                let r = self.sab().map(|c| c.set_job_priority(id, next));
                self.after_dl(r, &format!("Priority set to {}.", model::sab_priority_label(next)));
            }
            DownloadOwner::NzbGet => {
                let cur = self.dl.nzb_groups.iter().find(|g| g.id.to_string() == id).map(|g| g.priority).unwrap_or(0);
                let next = model::nzbget_next_priority(cur);
                let gid: i64 = id.parse().unwrap_or(0);
                let r = self.nzbget().map(|c| c.edit_queue(EditAction::SetPriority(next), &[gid]).map(|_| ()));
                self.after_dl(r, &format!("Priority set to {}.", model::nzbget_priority_label(next)));
                let _ = job;
            }
        }
    }

    fn job_category(&mut self, owner: DownloadOwner, id: &str) {
        match owner {
            DownloadOwner::Sabnzbd => {
                if self.dl.sab_cats.is_empty() {
                    self.note("SABnzbd reported no categories.");
                    return;
                }
                let cur = self.dl.jobs.iter().find(|j| j.owner == owner && j.owner_id == id).map(|j| j.category.clone()).unwrap_or_default();
                let idx = self.dl.sab_cats.iter().position(|c| *c == cur).map(|i| (i + 1) % self.dl.sab_cats.len()).unwrap_or(0);
                let next = self.dl.sab_cats[idx].clone();
                let r = self.sab().map(|c| c.set_job_category(id, &next));
                self.after_dl(r, &format!("Category set to {next}."));
            }
            DownloadOwner::NzbGet => {
                // Cycle through the categories in use on the NZBGet queue.
                // SetCategory owns its String, so any runtime category name
                // is sent as-is. A category that is not in use yet is set
                // from the row's "Type category" keyboard control instead.
                let cats: Vec<String> = {
                    let mut v: Vec<String> = Vec::new();
                    for g in &self.dl.nzb_groups {
                        if !g.category.is_empty() && !v.contains(&g.category) {
                            v.push(g.category.clone());
                        }
                    }
                    v
                };
                if cats.len() < 2 {
                    self.note("NZBGet has only one category in use — use Type category on the row to set a new one.");
                    return;
                }
                let cur = self.dl.jobs.iter().find(|j| j.owner == owner && j.owner_id == id).map(|j| j.category.clone()).unwrap_or_default();
                let idx = cats.iter().position(|c| *c == cur).map(|i| (i + 1) % cats.len()).unwrap_or(0);
                let next = cats[idx].clone();
                let gid: i64 = id.parse().unwrap_or(0);
                let r = self.nzbget().map(|c| c.edit_queue(EditAction::SetCategory(next.clone()), &[gid]).map(|_| ()));
                self.after_dl(r, &format!("Category set to {next}."));
            }
        }
    }

    fn add_submit(&mut self) {
        let url = self.add_url.trim().to_string();
        if url.is_empty() {
            self.note("Type the NZB URL first.");
            return;
        }
        let cat = if self.add_category.is_empty() { None } else { Some(self.add_category.as_str()) };
        match self.add_client {
            DownloadOwner::Sabnzbd => match self.sab() {
                None => self.note("SABnzbd is not set up yet."),
                Some(c) => match c.add_url(&url, cat, None) {
                    Ok(ids) => {
                        self.note(format!("Added to SABnzbd ({} job{}).", ids.len(), if ids.len() == 1 { "" } else { "s" }));
                        self.add_url.clear();
                        self.go(Screen::Downloads);
                    }
                    Err(e) => self.note(format!("SABnzbd refused the URL: {e}")),
                },
            },
            DownloadOwner::NzbGet => match self.nzbget() {
                None => self.note("NZBGet is not set up yet."),
                Some(c) => match c.append_url("", &url, cat.unwrap_or(""), 0, false) {
                    Ok(id) if id > 0 => {
                        self.note("Added to NZBGet.");
                        self.add_url.clear();
                        self.go(Screen::Downloads);
                    }
                    Ok(_) => self.note("NZBGet refused that URL."),
                    Err(e) => self.note(format!("NZBGet refused the URL: {e}")),
                },
            },
        }
    }

    // ------------------------------------------------------------ setup

    fn test_service(&mut self, kind: ServiceKind) {
        let cfg = self.draft_of(kind);
        let result = probe_service(&cfg);
        match &result {
            ProbeResult::Connected { version } => {
                // Only a live-connected credential is ever saved.
                self.persist_service(cfg);
                self.set_svc(kind, &Ok(()), version.clone());
                self.note(format!("Connected — {} {version}. Saved.", kind.name()));
            }
            ProbeResult::Refused(reason) => {
                self.note(reason.words(kind));
            }
        }
        self.probes.insert(kind, result);
    }

    fn lookup_submit(&mut self, kind: ArrKind) {
        let term = self.add.term.trim().to_string();
        if term.is_empty() {
            self.note("Type a title to look up first.");
            return;
        }
        match self.arr(kind) {
            None => self.note(format!("{} is not set up yet.", kind.name())),
            Some(c) => match c.lookup(&term) {
                Ok(results) => {
                    self.add.searched = true;
                    self.add.err = None;
                    self.add.picked = None;
                    if results.is_empty() {
                        self.add.err = Some(format!("{} found nothing for “{term}”.", kind.name()));
                    }
                    self.add.results = results;
                }
                Err(e) => {
                    self.add.searched = true;
                    self.add.err = Some(format!("{} lookup failed: {e}", kind.name()));
                    self.add.results = Vec::new();
                }
            },
        }
    }

    fn load_add_options(&mut self) {
        let kind = match self.screen() {
            Screen::MovieAdd => ArrKind::Radarr,
            Screen::MusicAdd => ArrKind::Lidarr,
            _ => ArrKind::Sonarr,
        };
        if let Some(c) = self.arr(kind) {
            if let Ok(r) = c.root_folders() {
                self.add.roots = r;
                self.add.root_idx = 0;
            }
            if let Ok(p) = c.quality_profiles() {
                self.add.profiles = p;
                self.add.prof_idx = 0;
            }
        }
    }

    fn add_item_submit(&mut self, kind: ArrKind) {
        let Some(idx) = self.add.picked else {
            self.note("Pick a result first.");
            return;
        };
        let Some(item) = self.add.results.get(idx).cloned() else { return };
        if self.add.roots.is_empty() || self.add.profiles.is_empty() {
            self.note(format!("{} has no root folder or quality profile to add with.", kind.name()));
            return;
        }
        let opts = arr360::arr::AddOptions {
            root_folder_path: self.add.roots[self.add.root_idx].path.clone(),
            quality_profile_id: self.add.profiles[self.add.prof_idx].id,
            monitored: self.add.monitored,
            monitor_option: if kind == ArrKind::Sonarr { Some("all".into()) } else { None },
            search_option: if kind == ArrKind::Sonarr { Some("aired".into()) } else { None },
        };
        match self.arr(kind) {
            None => self.note(format!("{} is not set up yet.", kind.name())),
            Some(c) => match c.add(&item, &opts) {
                Ok(added) => {
                    self.note(format!("Added {} to {}.", added.title, kind.name()));
                    self.add = AddState::default();
                    self.back();
                    self.load_arr(kind);
                }
                Err(e) => self.note(format!("{} refused the add: {e}", kind.name())),
            },
        }
    }
}

// --------------------------------------------------------------- keyboard

impl App {
    fn field_value(&self, f: Field) -> String {
        if let Screen::SetupEdit(kind) = self.screen() {
            let c = self.draft_of(*kind);
            return match f {
                Field::Host => c.host,
                Field::Port => c.port.to_string(),
                Field::ApiKey => c.api_key,
                Field::Username => c.username,
                Field::Password => c.password,
                _ => String::new(),
            };
        }
        match f {
            Field::JobCategory(_) => self.nzb_cat_input.clone(),
            Field::AddUrl => self.add_url.clone(),
            Field::AddCategory => self.add_category.clone(),
            Field::LookupTerm => self.add.term.clone(),
            _ => String::new(),
        }
    }

    fn start_editing(&mut self, f: Field) {
        self.edit_buf = self.field_value(f);
        self.editing = Some(f);
        self.kb = Keyboard::with_action("done");
        if matches!(f, Field::ApiKey | Field::Password | Field::AddUrl) {
            self.kb.exact = true; // codes and addresses are taken as typed
        }
        if matches!(f, Field::AddUrl) {
            self.kb = Keyboard::address();
            self.kb.exact = true;
        }
        self.kb.show();
    }

    fn stop_editing(&mut self) {
        if self.editing.is_some() {
            self.editing = None;
            self.kb.hide();
        }
    }

    /// Write the finished buffer back to the field it came from.
    fn commit_edit(&mut self) {
        let Some(f) = self.editing else { return };
        let buf = std::mem::take(&mut self.edit_buf);
        match f {
            Field::Host | Field::Port | Field::ApiKey | Field::Username | Field::Password => {
                let kind = kind_from_screen(self.screen());
                let mut c = self.draft_of(kind);
                match f {
                    Field::Host => c.host = buf.trim().to_string(),
                    Field::Port => {
                        if let Ok(p) = buf.trim().parse::<u16>() {
                            c.port = p;
                        }
                    }
                    Field::ApiKey => c.api_key = buf.trim().to_string(),
                    Field::Username => c.username = buf.trim().to_string(),
                    Field::Password => c.password = buf,
                    _ => {}
                }
                self.draft_set(c);
                // A changed credential has not been tested: drop any stale
                // Connected state for this service.
                if matches!(f, Field::ApiKey | Field::Username | Field::Password | Field::Host | Field::Port) {
                    self.probes.remove(&kind);
                }
            }
            Field::JobCategory(gid) => {
                let cat = buf.trim().to_string();
                self.nzb_cat_input = cat.clone();
                self.stop_editing();
                if cat.is_empty() {
                    self.note("Type a category name first.");
                    return;
                }
                let r = self.nzbget().map(|c| c.edit_queue(EditAction::SetCategory(cat.clone()), &[gid]).map(|_| ()));
                self.after_dl(r, &format!("Category set to {cat}."));
                return;
            }
            Field::AddUrl => self.add_url = buf.trim().to_string(),
            Field::AddCategory => {
                self.add_category = buf.trim().to_string();
            }
            Field::LookupTerm => {
                self.add.term = buf;
                let kind = match self.screen() {
                    Screen::MovieAdd => ArrKind::Radarr,
                    _ => ArrKind::Sonarr,
                };
                self.stop_editing();
                self.lookup_submit(kind);
                return;
            }
        }
        self.stop_editing();
    }

    fn kb_event(&mut self, kind: u16, x: i32, y: i32) {
        let keys = self.kb.touch(kind, x, y, "");
        for key in keys {
            if key == Key::Go {
                self.commit_edit();
                return;
            }
            self.kb.press(key, &mut self.edit_buf, 512);
        }
    }
}

fn kind_from_screen(s: &Screen) -> ServiceKind {
    match s {
        Screen::SetupEdit(k) => *k,
        _ => ServiceKind::Sonarr,
    }
}

// ------------------------------------------------------------------- main

fn main() {
    let mut journal = violet::store::Journal::new("360arr");
    let saved = journal.load_str("");
    let cfg = model::config_from_json(&saved).unwrap_or_else(|| ServicesConfig {
        services: ServiceKind::all().iter().map(|k| ServiceConfig::new(*k, DEFAULT_HOST)).collect(),
    });
    let mut draft = cfg.clone();
    // Make sure the draft always carries all five services.
    for k in ServiceKind::all() {
        if draft.get(k).is_none() {
            draft.services.push(ServiceConfig::new(k, DEFAULT_HOST));
        }
    }
    let configured = model::any_configured(&cfg);
    let mut app = App {
        journal,
        cfg,
        draft,
        probes: HashMap::new(),
        svc: HashMap::new(),
        stack: vec![if configured { Screen::Home } else { Screen::Setup }],
        scroll: 0.0,
        content_h: 0.0,
        notice: None,
        notice_until: None,
        dl: DlData::default(),
        dl_at: None,
        sab_limit_pct: 0,
        nzb_rate_kbps: 0,
        sonarr: ArrData::default(),
        radarr: ArrData::default(),
        lidarr: ArrData::default(),
        home_cal: Vec::new(),
        home_cal_err: None,
        cal: Vec::new(),
        cal_errs: Vec::new(),
        cal_loaded: false,
        episodes: Vec::new(),
        episodes_for: None,
        episodes_err: None,
        releases: Vec::new(),
        releases_label: String::new(),
        releases_err: None,
        confirm_delete: None,
        add: AddState::default(),
        add_client: DownloadOwner::Sabnzbd,
        add_url: String::new(),
        add_category: String::new(),
        nzb_cat_input: String::new(),
        add_cats: Vec::new(),
        kb: Keyboard::default(),
        fonts: Fonts::load(),
        art: image::ImageCache::default(),
        art_tried: HashSet::new(),
        sheet: None,
        sheet_y: fp::spring::Motion::at(800.0),
        dl_history_seg: false,
        dl_seg_x: fp::spring::Motion::at(20.0),
        series_episodes_seg: false,
        series_seg_x: fp::spring::Motion::at(20.0),
        lib_filter: [0; 3],
        lib_recent: [false; 3],
        speed_hist: Vec::new(),
        dl_filter: 0,
        dl_sort_prog: true,
        dl_cat_idx: 0,
        cal_sel: String::new(),
        health_sel: None,
        rel_expanded: None,
        grabbed_idx: None,
        hero_idx: 0,
        lib_list: [false; 3],
        tab_pill: fp::spring::Motion::at(bar_slot_cx(0)),
        trans: fp::spring::Motion::at(0.0),
        centre_s: fp::spring::Motion::at(1.0),
        top_spring: None,
        centre_rect: None,
        drawer_open: false,
        drawer_x: fp::spring::Motion::at(0.0),
        boot: Instant::now(),
        editing: None,
        edit_buf: String::new(),
        touch: TouchState::default(),
        pressed: None,
        press_until: None,
        fling: 0.0,
    };
    app.refresh();

    let mut scr = DeviceScreen::open().expect("display");
    let events = violet::events().expect("input");
    let f = Typography::load();
    let mut cv = scr.canvas();
    draw(&mut cv, &f, &mut app);
    scr.show_all(&cv);
    println!("360arr: up");

    loop {
        // One frame of the keyboard's rise or fall, before anything is
        // drawn or waited on - the Store drives its keyboard exactly
        // here (Store::advance at the top of its loop calls
        // self.keyboard.advance(now) with the frame instant). Without
        // this the tray never rises and Keyboard::touch maps taps
        // through the full-height drop.
        app.kb.advance(violet::frame::time());
        app.tab_pill.advance(violet::frame::time(), &fp::tokens::spring::MOVE, 0.05);
        app.trans.advance(violet::frame::time(), &fp::tokens::spring::MOVE, 0.05);
        app.centre_s.advance(violet::frame::time(), &fp::tokens::spring::MOVE, 0.05);
        app.drawer_x.advance(violet::frame::time(), &fp::tokens::spring::MOVE, 0.05);
        if let Some(m) = &mut app.top_spring { m.advance(violet::frame::time(), &fp::tokens::spring::MOVE, 0.05); }
        app.sheet_y.advance(violet::frame::time(), &fp::tokens::spring::MOVE, 0.05);
        app.dl_seg_x.advance(violet::frame::time(), &fp::tokens::spring::MOVE, 0.05);
        app.series_seg_x.advance(violet::frame::time(), &fp::tokens::spring::MOVE, 0.05);
        // Foreground-only polling: Downloads refreshes every 5 s while it
        // is the visible screen (the interval is named on that screen).
        // The keyboard animates on a short tick while it is moving.
        let timeout = if app.kb.moving() || app.tab_pill.moving() || app.trans.moving() || app.centre_s.moving() || app.top_spring.as_ref().map(|m| m.moving()).unwrap_or(false) || app.sheet_y.moving() || app.dl_seg_x.moving() || app.series_seg_x.moving() || app.drawer_x.moving() {
            Duration::from_millis(16)
        } else if matches!(app.screen(), Screen::Downloads | Screen::Home) && app.dl.loaded {
            let elapsed = app.dl_at.map(|t| t.elapsed()).unwrap_or(Duration::from_secs(5));
            Duration::from_secs(5).saturating_sub(elapsed)
        } else {
            Duration::from_secs(3600)
        };
        // Momentum and the press beat both need the frame loop awake.
        let timeout = if app.fling.abs() > 4.0 { Duration::from_millis(16) } else { timeout };
        let timeout = match app.press_until {
            Some(t) if app.pressed.is_some() => timeout.min(t.saturating_duration_since(Instant::now()) + Duration::from_millis(40)),
            _ => timeout,
        };
        let timeout = match app.notice_until {
            Some(t) => timeout.min(t.saturating_duration_since(Instant::now()) + Duration::from_millis(40)),
            _ => timeout,
        };
        match events.recv_timeout(timeout) {
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                // Toast lifetime over: the pill dismisses itself.
                if app.notice.is_some() && app.notice_until.map(|t| Instant::now() >= t).unwrap_or(false) {
                    app.notice = None;
                    app.notice_until = None;
                }
                // Press beat over: release the pressed look.
                if app.pressed.is_some() && app.press_until.map(|t| Instant::now() >= t).unwrap_or(false) {
                    app.pressed = None;
                    app.press_until = None;
                }
                // Momentum: carry the scroll on, decaying, until it
                // settles or hits either end of the content.
                if app.fling.abs() > 4.0 {
                    let max = (app.content_h - (H - HEAD_H - TAB_H)).max(0.0);
                    app.scroll = (app.scroll + app.fling / 60.0).clamp(0.0, max);
                    app.fling *= 0.90;
                    if app.scroll <= 0.0 || app.scroll >= max {
                        app.fling = 0.0;
                    }
                }
                if let Some(m) = &app.top_spring { app.scroll = m.value.max(0.0); if !m.moving() { app.scroll = 0.0; app.top_spring = None; } }
                if app.tab_pill.moving() && !app.kb.moving() {
                    // pill spring tick: just redraw
                } else if app.kb.moving() {
                    let (keys, _) = app.kb.tick();
                    for key in keys {
                        if key == Key::Go {
                            app.commit_edit();
                        } else {
                            app.kb.press(key, &mut app.edit_buf, 512);
                        }
                    }
                } else if matches!(app.screen(), Screen::Downloads | Screen::Home) {
                    app.load_downloads();
                }
                draw(&mut cv, &f, &mut app);
                scr.show_all(&cv);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
            Ok(e) => {
                if e.focus_gained() {
                    let _ = fp::refresh();
                    app.refresh();
                    draw(&mut cv, &f, &mut app);
                    scr.show_all(&cv);
                    continue;
                }
                let mut acted = false;
                if app.editing.is_some() {
                    // While the keyboard is up, touches belong to it —
                    // except taps above the tray, which go to the UI
                    // (the Done key commits; tapping another field moves).
                    let kb_top_dev = (H - violet::keyboard::HEIGHT) * fp::SCALE;
                    if (e.y as f32) < kb_top_dev - 8.0 && e.kind == violet::device::TOUCH_UP && !app.kb.moving() {
                        // fall through to UI handling below
                    } else {
                        if matches!(e.kind, violet::device::TOUCH_DOWN | violet::device::TOUCH_MOVE | violet::device::TOUCH_UP) {
                            app.kb_event(e.kind, e.x, e.y);
                        }
                        draw(&mut cv, &f, &mut app);
                        scr.show_all(&cv);
                        continue;
                    }
                }
                match e.kind {
                    violet::device::TOUCH_DOWN => {
                        app.touch.down = Some((e.x, e.y));
                        app.touch.last_y = e.y;
                        app.touch.scrolled = false;
                        app.touch.vel = 0.0;
                        app.touch.last_t = Some(Instant::now());
                        app.fling = 0.0;
                        // Press state: whatever was hit at touch-down
                        // draws pressed for at least a short beat.
                        app.top_spring = None;
                        app.pressed = take_hits().into_iter().find(|(r, _)| r.contains(e.x, e.y)).map(|(r, _)| r);
                        if app.pressed.is_some() && app.pressed == app.centre_rect { app.centre_s.set(0.84); app.centre_s.aim(1.0); }
                        app.press_until = Some(Instant::now() + Duration::from_millis(380));
                    }
                    violet::device::TOUCH_MOVE => {
                        if app.touch.down.is_some() {
                            let dy = app.touch.last_y - e.y;
                            if dy.abs() > 2 {
                                app.touch.scrolled = true;
                                // A drag is not a press: drop the pressed look.
                                app.pressed = None;
                            }
                            if let Some(t) = app.touch.last_t {
                                let dt = t.elapsed().as_secs_f32();
                                if dt > 0.001 {
                                    let v = (dy as f32 / fp::SCALE) / dt;
                                    app.touch.vel = app.touch.vel * 0.6 + v * 0.4;
                                }
                            }
                            app.touch.last_t = Some(Instant::now());
                            app.scroll = (app.scroll + dy as f32 / fp::SCALE).clamp(0.0, (app.content_h - (H - HEAD_H - TAB_H)).max(0.0));
                            app.touch.last_y = e.y;
                            draw(&mut cv, &f, &mut app);
                            scr.show_all(&cv);
                        }
                    }
                    violet::device::TOUCH_UP => {
                        let was_scroll = app.touch.scrolled;
                        app.touch.down = None;
                        if was_scroll && app.touch.vel.abs() > 90.0 {
                            // Flick: the scroll keeps the finger's
                            // velocity and decays it in the frame loop.
                            app.fling = app.touch.vel.clamp(-1800.0, 1800.0);
                        }
                        if !was_scroll {
                            // Hit-test against the last drawn frame.
                            let hits = take_hits();
                            for (r, a) in hits {
                                if r.contains(e.x, e.y) {
                                    app.act(a);
                                    acted = true;
                                    break;
                                }
                            }
                        }
                    }
                    _ => {}
                }
                let _ = acted;
                draw(&mut cv, &f, &mut app);
                scr.show_all(&cv);
            }
        }
    }
}

// Hit registry: rebuilt by every draw, read by the next tap. The UI is
// single-threaded, so a thread-local Vec is the whole mechanism.
thread_local! {
    static HITS: std::cell::RefCell<Vec<Hit>> = const { std::cell::RefCell::new(Vec::new()) };
}
fn take_hits() -> Vec<Hit> {
    HITS.with(|h| h.borrow().clone())
}
fn set_hits(hits: Vec<Hit>) {
    HITS.with(|h| *h.borrow_mut() = hits);
}

// ---------------------------------------------------------------- drawing

struct Ctx<'a> {
    cv: &'a mut Canvas,
    f: &'a Typography,
    hits: Vec<Hit>,
    y: f32,      // cursor in screen-logical coords (scroll already applied)
    bottom: f32, // lowest y content may draw at
    hit_bottom: f32, // lowest y a content hit may register at (the bar's
    // top edge while the floating bar is shown: content still DRAWS under
    // the translucent bar, but a tap in the band must only reach the bar)
    pressed: Option<Rect>, // hit rect under the finger, drawn pressed
}

/// A soft two-layer shadow under a card: a wide faint lift plus a
/// tighter contact shade (the toolkit has no arbitrary-shape blur;
/// layered alpha rounded rects are the audited substitute).
fn card_shadow(cv: &mut Canvas, x: f32, y: f32, w: f32, h: f32) {
    let rad = 23.0 * fp::SCALE;
    cv.round_rect_alpha(fp::bounds(x, y + 7.0, w, h), rad, 0xff00_0000, 0.32);
    cv.round_rect_alpha(fp::bounds(x, y + 3.0, w, h), rad, 0xff00_0000, 0.20);
}

impl<'a> Ctx<'a> {
    fn visible(&self, h: f32) -> bool {
        self.y + h >= HEAD_H && self.y <= self.bottom
    }
    fn text(&mut self, style: fp::Style, s: &str, x: f32, color: Color) {
        if self.y + style.line >= HEAD_H - 4.0 && self.y <= self.bottom {
            self.f.label(self.cv, style, s, x, self.y, color);
        }
    }
    fn line(&mut self, style: fp::Style, s: &str, color: Color) {
        self.text(style, s, MARGIN, color);
        self.y += style.line + 4.0;
    }
    fn fit_line(&mut self, style: fp::Style, s: &str, color: Color) {
        let s = self.f.fit(style, s, CONTENT_W);
        self.line(style, &s, color);
    }
    fn gap(&mut self, h: f32) {
        self.y += h;
    }
    /// A paper card (tile) at the cursor; returns its rect.
    fn card(&mut self, h: f32) -> Rect {
        let r = fp::bounds(MARGIN, self.y, CONTENT_W, h);
        if self.visible(h) {
            if self.pressed == Some(r) {
                // Pressed in: shadow gone, surface sunk to key_pressed.
                fp::tile(self.cv, r, skin::b().key_pressed);
            } else {
                card_shadow(self.cv, MARGIN, self.y, CONTENT_W, h);
                fp::tile(self.cv, r, skin::b().key);
            }
        }
        self.y += h + 14.0;
        r
    }
    /// Register a content hit rect, clipped to the visible content
    /// viewport (header bottom .. this frame's content bottom, which is
    /// the tab band's top edge when the tab bar is shown). A row or
    /// button that is only partly visible stays tappable on its visible
    /// part; the part below the fold registers nothing, so a tap in the
    /// tab band can only ever reach a tab — content hits are tested
    /// before tab hits, and the last Downloads card's buttons used to
    /// register down to y=778, inside the band. EVERY content hit goes
    /// through here (buttons, fields, tappable cards on all screens).
    fn push_hit(&mut self, r: Rect, a: Action) {
        let top = fp::px(HEAD_H);
        let bottom = fp::px(self.hit_bottom);
        if let Some((y0, hh)) = model::clip_hit_span(r.y0 as f32, (r.y1 - r.y0) as f32, top as f32, bottom as f32) {
            self.hits.push((Rect::new(r.x0, y0 as i32, r.x1, (y0 + hh) as i32), a));
        }
    }
    /// A button at an absolute rect inside a card. `primary` = accent fill.
    fn btn(&mut self, x: f32, y: f32, w: f32, h: f32, label: &str, primary: bool, danger: bool, a: Action) {
        if y + h < HEAD_H || y > self.bottom {
            return;
        }
        let r = fp::bounds(x, y, w, h);
        let g = skin::g();
        let b = skin::b();
        let pressed = self.pressed == Some(r);
        let (fill, ink) = if danger {
            (if pressed { g.fault_pressed } else { g.fault }, g.on_fault)
        } else if primary {
            (if pressed { g.accent_pressed } else { g.accent }, g.on_accent)
        } else {
            (if pressed { b.key } else { b.key_well }, b.ink_1)
        };
        fp::plate(self.cv, r, fill);
        let style = fp::t().label;
        let label = self.f.fit(style, label, w - 8.0);
        self.f.label_mid(self.cv, style, &label, x, x + w, y + (h - style.line) / 2.0, ink);
        self.push_hit(r, a);
    }
    /// Full-width button at the cursor.
    fn wide_btn(&mut self, label: &str, primary: bool, a: Action) {
        let y = self.y;
        self.btn(MARGIN, y, CONTENT_W, 40.0, label, primary, false, a);
        self.y += 50.0;
    }
    /// Two half-width buttons at the cursor.
    fn btn_pair(&mut self, l: (&str, Action), r: (&str, Action)) {
        let y = self.y;
        let w = (CONTENT_W - 8.0) / 2.0;
        self.btn(MARGIN, y, w, 40.0, l.0, false, false, l.1);
        self.btn(MARGIN + w + 8.0, y, w, 40.0, r.0, false, false, r.1);
        self.y += 50.0;
    }
    /// A tappable text field showing its current value (or a hint).
    fn field(&mut self, label: &str, value: &str, secret: bool, a: Action) {
        let g = skin::g();
        let b = skin::b();
        self.line(fp::t().caption, label, g.ink_3);
        let y = self.y;
        let r = fp::bounds(MARGIN, y, CONTENT_W, 44.0);
        if self.visible(44.0) {
            fp::plate(self.cv, r, b.key_field);
            let shown = if value.is_empty() {
                "Tap to type".to_string()
            } else if secret {
                "•".repeat(value.chars().count().min(24))
            } else {
                self.f.fit(fp::t().body, value, CONTENT_W - 20.0)
            };
            let ink = if value.is_empty() { g.ink_4 } else { b.ink_1 };
            self.f.label(self.cv, fp::t().body, &shown, MARGIN + 10.0, y + 8.0, ink);
            self.push_hit(r, a);
        }
        self.y += 54.0;
    }
}

fn draw(cv: &mut Canvas, f: &Typography, app: &mut App) {
    let g = skin::g();
    cv.fill(cv.bounds(), g.chassis);
    let screen = app.screen().clone();

    // CHROME CHOICE (r3): tab bar on tab-root screens only; drill-down
    // detail screens hide it and get a top bar: back chevron + item title
    // + service chip + overflow (opens the item's bottom sheet).
    let is_detail = app.stack.len() > 1;
    // Hero detail screens (series/movie/artist) start content at the
    // very top of the canvas: the hero runs full-bleed UNDER the
    // translucent top slab, which is re-drawn over it after content
    // (draw_top_chrome_over) — the Search & Grab detail pattern.
    let hero_detail = matches!(screen, Screen::TvDetail(_) | Screen::MovieDetail(_) | Screen::MusicDetail(_));
    let mut hits: Vec<Hit> = Vec::new();
    // R4: the top bar is the floating bar's sibling — same translucent
    // slab, same layered-alpha shadow, same corner language.
    {
        let sr = fp::bounds(10.0, 38.0, W - 20.0, 50.0);
        cv.round_rect_alpha(fp::bounds(10.0, 44.0, W - 20.0, 50.0), 18.0 * fp::SCALE, 0xff00_0000, 0.30);
        cv.round_rect_alpha(fp::bounds(10.0, 41.0, W - 20.0, 50.0), 18.0 * fp::SCALE, 0xff00_0000, 0.18);
        cv.round_rect_alpha(sr, 18.0 * fp::SCALE, 0xff14_141c, 0.92);
    }
    if is_detail {
        let hr = fp::bounds(18.0, 46.0, 34.0, 34.0);
        fp::plate(cv, hr, skin::b().key);
        draw_hamburger(cv, 23.0, 51.0, skin::b().ink_1);
        hits.push((hr, Action::OpenDrawer));
        let r = fp::bounds(58.0, 46.0, 34.0, 34.0);
        fp::plate(cv, r, skin::b().key);
        draw_icon(cv, "chev", 63.0, 51.0, 24.0, skin::b().ink_1);
        hits.push((r, Action::Back));
        // Item title + service for detail screens.
        let (title, svc_name, overflow): (String, Option<&str>, Option<Action>) = match &screen {
            Screen::TvDetail(id) => (app.sonarr.library.iter().find(|i| i.id == *id).map(|i| i.title.clone()).unwrap_or_else(|| "Series".into()), Some("Sonarr"), Some(Action::OpenItemSheet(ArrKind::Sonarr, *id))),
            Screen::MovieDetail(id) => (app.radarr.library.iter().find(|i| i.id == *id).map(|i| i.title.clone()).unwrap_or_else(|| "Movie".into()), Some("Radarr"), Some(Action::OpenItemSheet(ArrKind::Radarr, *id))),
            Screen::MusicDetail(id) => (app.lidarr.library.iter().find(|i| i.id == *id).map(|i| i.title.clone()).unwrap_or_else(|| "Artist".into()), Some("Lidarr"), Some(Action::OpenItemSheet(ArrKind::Lidarr, *id))),
            _ => (screen_title(&screen), None, None),
        };
        let title = f.fit(skin::SCREEN_TITLE, &title, 128.0);
        f.label(cv, skin::SCREEN_TITLE, &title, 100.0, 47.0, g.ink_1);
        if let Some(name) = svc_name {
            let cw = 26.0 + f.width(fp::t().caption, name) + 8.0;
            let cx0 = 232.0;
            let cr = fp::bounds(cx0, 50.0, cw, 26.0);
            cv.round_rect_alpha(cr, 13.0 * fp::SCALE, skin::b().key, 1.0);
            draw_service_glyph(cv, name, cx0 + 5.0, 54.0, 18.0, g.accent);
            f.label(cv, fp::t().caption, name, cx0 + 26.0, 55.0, skin::b().ink_1);
        }
        if let Some(a) = overflow {
            let r = fp::bounds(306.0, 46.0, 34.0, 34.0);
            fp::plate(cv, r, skin::b().key);
            draw_icon(cv, "dots", 311.0, 51.0, 24.0, skin::b().ink_1);
            hits.push((r, a));
        }
    } else {
        // R6: hamburger (opens the navigation drawer) + title; a
        // right-side Home pill on non-Home roots keeps Home one tap
        // away without the drawer.
        let hr = fp::bounds(18.0, 46.0, 34.0, 34.0);
        fp::plate(cv, hr, skin::b().key);
        draw_hamburger(cv, 23.0, 51.0, skin::b().ink_1);
        hits.push((hr, Action::OpenDrawer));
        let title = screen_title(&screen);
        f.label(cv, skin::SCREEN_TITLE, &title, 62.0, 47.0, g.ink_1);
        if !matches!(screen, Screen::Home) {
            let r = fp::bounds(252.0, 46.0, 90.0, 34.0);
            fp::plate(cv, r, skin::b().key);
            f.label_mid(cv, fp::t().label, "\u{2039} Home", 252.0, 342.0, 52.0, skin::b().ink_1);
            hits.push((r, Action::TabGo(Tab::Home)));
        }
    }

    let editing = app.editing.is_some();
    let bottom = if editing { H - violet::keyboard::HEIGHT - 6.0 } else { H };
    let hit_bottom = bottom;
    let top_edge = if hero_detail { 34.0 } else { HEAD_H };
    let mut ctx = Ctx { cv, f, hits, y: top_edge - app.scroll, bottom, hit_bottom, pressed: app.pressed };
    // Content clips to its window so rows never bleed into header or tabs.
    let win = fp::bounds(0.0, top_edge, W, bottom - top_edge);
    ctx.cv.set_clip(win);

    match &screen {
        Screen::Setup => draw_setup(&mut ctx, app, false),
        Screen::SetupEdit(kind) => draw_service_edit(&mut ctx, app, *kind),
        Screen::Home => draw_home(&mut ctx, app),
        Screen::Downloads => draw_downloads(&mut ctx, app),
        Screen::DlHistory => draw_history(&mut ctx, app, true),
        Screen::AddNzb => draw_add_nzb(&mut ctx, app),
        Screen::Tv => draw_arr_library(&mut ctx, app, ArrKind::Sonarr),
        Screen::TvDetail(id) => draw_series_detail(&mut ctx, app, *id),
        Screen::TvWanted => draw_arr_wanted(&mut ctx, app, ArrKind::Sonarr),
        Screen::TvQueue => draw_arr_queue(&mut ctx, app, ArrKind::Sonarr),
        Screen::TvAdd => draw_add_item(&mut ctx, app, ArrKind::Sonarr),
        Screen::TvReleases(..) | Screen::MovieReleases(..) => draw_releases(&mut ctx, app),
        Screen::Movies => draw_arr_library(&mut ctx, app, ArrKind::Radarr),
        Screen::MovieDetail(id) => draw_movie_detail(&mut ctx, app, *id),
        Screen::MovieWanted => draw_arr_wanted(&mut ctx, app, ArrKind::Radarr),
        Screen::MovieQueue => draw_arr_queue(&mut ctx, app, ArrKind::Radarr),
        Screen::MovieAdd => draw_add_item(&mut ctx, app, ArrKind::Radarr),
        Screen::Music => draw_arr_library(&mut ctx, app, ArrKind::Lidarr),
        Screen::MusicAdd => draw_add_item(&mut ctx, app, ArrKind::Lidarr),
        Screen::MusicDetail(id) => draw_artist_detail(&mut ctx, app, *id),
        Screen::MusicWanted => draw_arr_wanted(&mut ctx, app, ArrKind::Lidarr),
        Screen::MusicQueue => draw_arr_queue(&mut ctx, app, ArrKind::Lidarr),
        Screen::Calendar => draw_calendar(&mut ctx, app),
        Screen::More => draw_more(&mut ctx, app),
    }
    ctx.cv.reset_clip();
    app.content_h = ctx.y + app.scroll - top_edge + if app.notice.is_some() && !editing { 36.0 } else { 0.0 };
    let mut hits = ctx.hits;
    if !editing { app.content_h += 30.0; } // tail spacer above the FAB
    if hero_detail {
        draw_top_chrome_over(cv, f, app, &screen);
    }
    // Soft scroll edges: content fades under the top slab and the
    // floating bar (per-row alpha strips — the audited scrim technique),
    // never a hard clip line.
    if !editing && !hero_detail {
        for i in 0..12 {
            let a = 0.55 * (1.0 - i as f32 / 12.0);
            cv.round_rect_alpha(fp::bounds(0.0, HEAD_H + i as f32 * 2.0, W, 2.0), 0.0, g.chassis, a);
        }
    }
    // Navigation fade-through: every stack/tab change dips the content
    // through the ground colour (Motion spring, ~250 ms). The Canvas
    // exposes shift_y only — no X translation — so a horizontal slide
    // is not available; the fade is the consistent substitute for push,
    // back and tab switches alike. Hits always follow the settled
    // layout, and a second navigation mid-fade just re-arms it.
    if app.trans.value > 0.01 {
        let a = (app.trans.value * 0.88).min(0.88);
        cv.round_rect_alpha(fp::bounds(0.0, top_edge, W, H - top_edge), 0.0, g.chassis, a);
    }

    // Toast: the last action's result, in words, as a floating dark
    // pill bottom-centre above the bar (detail screens: bottom edge).
    if let Some(n) = &app.notice {
        if !editing {
            let s = f.fit(fp::t().caption, n, CONTENT_W - 60.0);
            let w = (f.width(fp::t().caption, &s) + 28.0).min(CONTENT_W);
            let x = (W - w) / 2.0;
            let y = H - 108.0; // above the FAB (bottom-right) and clear of content tails
            let r = fp::bounds(x, y, w, 28.0);
            cv.round_rect_alpha(fp::bounds(x, y + 4.0, w, 28.0), 14.0 * fp::SCALE, 0xff00_0000, 0.30);
            cv.round_rect_alpha(r, 14.0 * fp::SCALE, 0xff1d_1d26, 0.96);
            f.label_mid(cv, fp::t().caption, &s, x, x + w, y + 4.0, skin::g().ink_1);
        }
    }

    // R6 FAB: the R4 centre action as a floating round button,
    // bottom-right, on the seven root screens only. Accent fill in
    // the screen's colour, its icon, and a label chip naming the
    // action in words (no invisible function). Fires CentreAction,
    // the same act() path as before.
    app.centre_rect = None;
    if !editing && matches!(screen, Screen::Home | Screen::Downloads | Screen::Tv | Screen::Movies | Screen::Music | Screen::Calendar | Screen::More) {
        let cur = screen.tab();
        let accent = screen_accent(cur);
        let on_acc = on_accent_for(cur);
        let any_paused = app.dl.sab.as_ref().map(|q| q.paused).unwrap_or(false) || app.dl.nzb_status.as_ref().map(|st| st.download_paused).unwrap_or(false);
        let (icon, lab): (&str, &str) = match cur {
            Tab::Home => ("refresh", "Refresh"),
            Tab::Downloads => (if any_paused { "play" } else { "pause" }, if any_paused { "Resume all" } else { "Pause all" }),
            Tab::Tv => ("plus", "Add series"),
            Tab::Movies => ("plus", "Add movie"),
            Tab::Music => ("plus", "Add artist"),
            Tab::Calendar => ("today", "Today"),
            Tab::More => ("refresh", "Re-test all"),
        };
        let ccx = W - 44.0; let ccy = H - 46.0;
        let rad = 27.0 * app.centre_s.value;
        // label chip left of the button
        let tw = f.width(fp::t().caption, lab) + 22.0;
        let chip = fp::bounds(ccx - rad - 8.0 - tw, ccy - 13.0, tw, 26.0);
        cv.round_rect_alpha(fp::bounds(chip.x0 as f32 / fp::SCALE, chip.y0 as f32 / fp::SCALE + 3.0, tw, 26.0), 13.0 * fp::SCALE, 0xff00_0000, 0.30);
        cv.round_rect_alpha(chip, 13.0 * fp::SCALE, 0xff1d_1d26, 0.96);
        f.label_mid(cv, fp::t().caption, lab, ccx - rad - 8.0 - tw, ccx - rad - 8.0, ccy - 10.0, skin::g().ink_1);
        // button with layered shadow
        cv.circle(ccx * fp::SCALE, (ccy + 5.0) * fp::SCALE, (rad + 1.0) * fp::SCALE, 0x5500_0000);
        cv.circle(ccx * fp::SCALE, ccy * fp::SCALE, rad * fp::SCALE, accent);
        if icon == "today" { draw_tab_icon(cv, Tab::Calendar, ccx - 12.0, ccy - 12.0, 24.0, on_acc); }
        else { draw_icon(cv, icon, ccx - 12.0, ccy - 12.0, 24.0, on_acc); }
        let cr = fp::bounds(ccx - 30.0, ccy - 30.0, 60.0, 60.0);
        app.centre_rect = Some(cr);
        hits.push((chip, Action::CentreAction));
        hits.push((cr, Action::CentreAction));
    }
    // R6 DRAWER: above content and FAB, below sheets. Its hits are
    // prepended so nothing behind the scrim can be tapped.
    let mut drawer_hits: Vec<Hit> = Vec::new();
    if app.drawer_x.value > 0.01 || app.drawer_open {
        draw_drawer(cv, f, app, &mut drawer_hits);
    }
    if !drawer_hits.is_empty() {
        let mut all = drawer_hits;
        all.extend(hits);
        hits = all;
    }
    if app.sheet.is_some() && !editing {
        draw_sheet(cv, f, app, &mut hits);
    }
    set_hits(hits);

    if editing {
        app.kb.draw(cv, &app.fonts);
        // While editing, the field being edited shows the live buffer.
        let _ = &app.edit_buf;
    }
}

fn screen_title(s: &Screen) -> String {
    match s {
        Screen::Setup => "Set up 360arr".into(),
        Screen::SetupEdit(k) => format!("Set up {}", k.name()),
        Screen::Home => "360arr".into(),
        Screen::Downloads => "Downloads".into(),
        Screen::DlHistory => "History".into(),
        Screen::AddNzb => "Add NZB".into(),
        Screen::Tv => "TV — Sonarr".into(),
        Screen::TvDetail(_) => "Series".into(),
        Screen::TvWanted => "Wanted — TV".into(),
        Screen::TvQueue => "Queue — TV".into(),
        Screen::TvAdd => "Add series".into(),
        Screen::TvReleases(..) => "Releases".into(),
        Screen::Movies => "Movies — Radarr".into(),
        Screen::MovieDetail(_) => "Movie".into(),
        Screen::MovieWanted => "Wanted — Movies".into(),
        Screen::MovieQueue => "Queue — Movies".into(),
        Screen::MovieAdd => "Add movie".into(),
        Screen::MovieReleases(..) => "Releases".into(),
        Screen::Music => "Music — Lidarr".into(),
        Screen::MusicDetail(_) => "Artist".into(),
        Screen::MusicWanted => "Wanted — Music".into(),
        Screen::MusicQueue => "Queue — Music".into(),
        Screen::MusicAdd => "Add artist".into(),
        Screen::Calendar => "Calendar".into(),
        Screen::More => "Health & Settings".into(),
    }
}

/// Refresh hint in words — every tab names how it updates.
fn refresh_hint(ctx: &mut Ctx, auto: bool) {
    if auto {
        ctx.line(fp::t().caption, "Updates every 5 seconds while open", skin::g().ink_3);
    } else {
        ctx.line(fp::t().caption, "Tap Refresh to update", skin::g().ink_3);
    }
    ctx.wide_btn("Refresh", false, Action::Refresh);
}

/// One service's state as a word pair with colour: "Sonarr — Up" /
/// "Sonarr — Down (reason)".
fn svc_word(app: &App, kind: ServiceKind) -> (String, Color) {
    let g = skin::g();
    match app.svc.get(&kind) {
        Some(s) if s.up => {
            let v = if s.version.is_empty() { String::new() } else { format!(" {}", s.version) };
            (format!("{} — Up{v}", kind.name()), g.active)
        }
        Some(s) => {
            let e = if s.err.is_empty() { String::new() } else { format!(" — {}", model::truncate(&s.err, 60)) };
            (format!("{} — Down{e}", kind.name()), g.fault)
        }
        None => (format!("{} — Not checked yet", kind.name()), g.ink_3),
    }
}

// ------------------------------------------------------------- setup flow

/// Setup list (first-run wizard, re-enterable from Settings). Confirmation,
/// not homework: the host is pre-filled, each service is one tap away from
/// its live-tested credential entry.
fn draw_setup(ctx: &mut Ctx, app: &mut App, _settings: bool) {
    let g = skin::g();
    ctx.line(fp::t().body, "Your services run on your NAS.", g.ink_1);
    ctx.fit_line(fp::t().caption, "Tap a service, type its credential, and Test — it is only saved when the service answers.", g.ink_2);
    ctx.gap(6.0);
    for kind in ServiceKind::all() {
        let c = app.draft_of(kind);
        let top = ctx.y;
        let r = ctx.card(64.0);
        let b = skin::b();
        ctx.f.label(ctx.cv, fp::t().body, kind.name(), MARGIN + 12.0, top + 8.0, b.ink_1);
        ctx.f.label(ctx.cv, fp::t().caption, &format!("{}:{}", c.host, c.port), MARGIN + 12.0, top + 34.0, b.ink_2);
        let (words, ink) = match app.probes.get(&kind) {
            Some(ProbeResult::Connected { version }) => (format!("Connected — {} {version}", kind.name()), g.active),
            Some(ProbeResult::Refused(reason)) => (reason.words(kind), g.fault),
            None if model::has_credential(&app.cfg, kind) => ("Saved — tap to re-test".to_string(), g.active),
            None => ("Not tested yet".to_string(), g.ink_3),
        };
        let words = ctx.f.fit(fp::t().caption, &words, 190.0);
        ctx.f.label_end(ctx.cv, fp::t().caption, &words, MARGIN + CONTENT_W - 12.0, top + 20.0, ink);
        ctx.push_hit(r, Action::Go(Screen::SetupEdit(kind)));
    }
    ctx.gap(4.0);
    ctx.wide_btn("Done — go to Home", true, Action::TabGo(Tab::Home));
}

/// One service's setup/edit screen: host, port, and its credential, each
/// tested live. The same screen serves Settings (controls on the row's own
/// object, per the Golden Rule).
fn draw_service_edit(ctx: &mut Ctx, app: &mut App, kind: ServiceKind) {
    let g = skin::g();
    let c = app.draft_of(kind);
    let host = if app.editing == Some(Field::Host) { app.edit_buf.clone() } else { c.host.clone() };
    let port = if app.editing == Some(Field::Port) { app.edit_buf.clone() } else { c.port.to_string() };
    ctx.field("Host (your NAS)", &host, false, Action::FieldTap(Field::Host));
    ctx.field("Port", &port, false, Action::FieldTap(Field::Port));
    if kind == ServiceKind::NzbGet {
        ctx.fit_line(fp::t().caption, "NZBGet uses its Control username and password, not an API key.", g.ink_2);
        let user = if app.editing == Some(Field::Username) { app.edit_buf.clone() } else { c.username.clone() };
        let pass = if app.editing == Some(Field::Password) { app.edit_buf.clone() } else { c.password.clone() };
        ctx.field("Control username", &user, false, Action::FieldTap(Field::Username));
        ctx.field("Control password", &pass, true, Action::FieldTap(Field::Password));
    } else {
        let key = if app.editing == Some(Field::ApiKey) { app.edit_buf.clone() } else { c.api_key.clone() };
        ctx.field(&format!("{} API key", kind.name()), &key, true, Action::FieldTap(Field::ApiKey));
    }
    if app.editing.is_some() {
        ctx.wide_btn("Done typing", true, Action::DoneTyping);
    }
    match app.probes.get(&kind) {
        Some(ProbeResult::Connected { version }) => {
            ctx.line(fp::t().body, &format!("Connected — {} {version}", kind.name()), g.active);
        }
        Some(ProbeResult::Refused(reason)) => {
            ctx.fit_line(fp::t().body, &reason.words(kind), g.fault);
        }
        None => {
            ctx.line(fp::t().caption, "Not tested with these details yet.", g.ink_3);
        }
    }
    ctx.wide_btn("Test connection", true, Action::TestService(kind));
    ctx.fit_line(fp::t().caption, "A credential is saved only when the test connects.", g.ink_3);
}

// ------------------------------------------------------------------- home


// ------------------------------------------------------------ v1.1 helpers

fn tab_cx(tab: Tab) -> f32 { bar_slot_cx(tab_slot(tab)) }

/// Live badge counts for the floating bar, straight from the model:
/// Downloads = jobs in the combined queue; each Library tab = its
/// service's Wanted/Missing total. Zero hides the badge.
fn badge_count(app: &App, tab: Tab) -> u32 {
    match tab {
        Tab::Downloads => app.dl.jobs.len() as u32,
        Tab::Tv => app.sonarr.missing_total,
        Tab::Movies => app.radarr.missing_total,
        Tab::Music => app.lidarr.missing_total,
        _ => 0,
    }
}

/// Designed empty state: centred service-coloured icon disc, a headline
/// and one honest subline. No dead end — the screen's own controls
/// (filters, Refresh, the centre Add button) stay live around it.
fn empty_state(ctx: &mut Ctx, app: &App, tab: Tab, head: &str, sub: &str) {
    let g = skin::g();
    ctx.gap(56.0);
    let cx = W / 2.0; let cy = ctx.y + 30.0;
    if ctx.visible(150.0) {
        ctx.cv.circle(cx * fp::SCALE, cy * fp::SCALE, 30.0 * fp::SCALE, screen_accent(tab));
        draw_tab_icon(ctx.cv, tab, cx - 15.0, cy - 15.0, 30.0, on_accent_for(tab));
        ctx.f.label_mid(ctx.cv, skin::CARD_HEAD, head, MARGIN, W - MARGIN, cy + 44.0, g.ink_1);
        ctx.f.label_mid(ctx.cv, fp::t().caption, sub, MARGIN, W - MARGIN, cy + 68.0, g.ink_2);
    }
    ctx.gap(150.0);
}

fn art_key(kind: ArrKind, id: i64, which: &str) -> String {
    format!("{}:{}:{}", kind.name(), id, which)
}

/// Pre-multiply rounded-corner alpha (radius in device px) into a clone.
fn rounded_img(img: &image::DecodedImage, radius: i32) -> image::DecodedImage {
    let mut out = img.clone();
    let w = img.width as i32;
    let h = img.height as i32;
    let r = radius.min(w / 2).min(h / 2);
    if r <= 0 {
        return out;
    }
    for y in 0..h {
        for x in 0..w {
            let (ccx, ccy) = if x < r && y < r {
                (r, r)
            } else if x >= w - r && y < r {
                (w - 1 - r, r)
            } else if x < r && y >= h - r {
                (r, h - 1 - r)
            } else if x >= w - r && y >= h - r {
                (w - 1 - r, h - 1 - r)
            } else {
                continue;
            };
            let dx = x - ccx;
            let dy = y - ccy;
            let dist = ((dx * dx + dy * dy) as f32).sqrt();
            let a_scale = (r as f32 + 0.5 - dist).clamp(0.0, 1.0);
            if a_scale < 1.0 {
                let i = (y * w + x) as usize;
                let px = out.pixels[i];
                let a = ((px >> 24) & 0xff) as f32 * a_scale;
                out.pixels[i] = ((a as u32) << 24) | (px & 0x00ff_ffff);
            }
        }
    }
    out
}

/// Centre-crop a decoded image to the target aspect (w/h), pixel level.
fn crop_center(img: &image::DecodedImage, target_aspect: f32) -> image::DecodedImage {
    let (w, h) = (img.width as f32, img.height as f32);
    let aspect = w / h;
    let (cw, ch) = if aspect > target_aspect {
        ((h * target_aspect) as u32, img.height)
    } else {
        (img.width, (w / target_aspect) as u32)
    };
    let cw = cw.max(1).min(img.width);
    let ch = ch.max(1).min(img.height);
    let x0 = (img.width - cw) / 2;
    let y0 = (img.height - ch) / 2;
    let mut pixels = Vec::with_capacity((cw * ch) as usize);
    for y in 0..ch {
        let row = ((y0 + y) * img.width + x0) as usize;
        pixels.extend_from_slice(&img.pixels[row..row + cw as usize]);
    }
    image::DecodedImage { width: cw, height: ch, pixels }
}

/// A pill chip with text; returns its width.
fn chip(ctx: &mut Ctx, x: f32, y: f32, text: &str, fill: Color, ink: Color) -> f32 {
    chip_pad(ctx, x, y, text, fill, ink, 8.0)
}

fn chip_pad(ctx: &mut Ctx, x: f32, y: f32, text: &str, fill: Color, ink: Color, pad_left: f32) -> f32 {
    let w = pad_left + ctx.f.width(fp::t().caption, text) + 8.0;
    if y + 20.0 >= HEAD_H && y <= ctx.bottom {
        let r = fp::bounds(x, y, w, 20.0);
        ctx.cv.round_rect_alpha(r, 10.0 * fp::SCALE, fill, 0.92);
        ctx.f.label(ctx.cv, fp::t().caption, text, x + pad_left, y + 2.0, ink);
    }
    w
}

/// A status chip: coloured dot + word.
fn status_chip(ctx: &mut Ctx, x: f32, y: f32, word: &str, up: bool) -> f32 {
    let g = skin::g();
    let (fill, dot) = if up { (g.active, g.active) } else { (g.fault, g.fault) };
    let _ = fill;
    let w = chip_pad(ctx, x, y, word, if up { g.accent_soft } else { g.recess }, skin::b().ink_1, 18.0);
    if y + 20.0 >= HEAD_H && y <= ctx.bottom {
        ctx.cv.circle((x + 7.0) * fp::SCALE, (y + 10.0) * fp::SCALE, 3.0 * fp::SCALE, dot);
    }
    w
}

fn progress_bar(ctx: &mut Ctx, x: f32, y: f32, w: f32, pct: f64) {
    let g = skin::g();
    let b = skin::b();
    let track = fp::bounds(x, y, w, 8.0);
    ctx.cv.round_rect(track, 4.0, b.key_well);
    let fill_w = (w * (pct.clamp(0.0, 100.0) as f32) / 100.0).max(0.0);
    if fill_w > 1.0 {
        ctx.cv.round_rect(fp::bounds(x, y, fill_w, 8.0), 4.0, g.accent);
    }
}

/// Hand-authored line icons (24-unit box, one stroke style) for the tab bar.
fn draw_tab_icon(cv: &mut Canvas, tab: Tab, x: f32, y: f32, side: f32, color: Color) {
    match tab {
        Tab::Home => {
            let ops: [(char, &[f32]); 4] = [('l', &[4.0, 12.0, 12.0, 4.0]), ('l', &[20.0, 12.0, 12.0, 4.0]), ('r', &[7.0, 11.0, 10.0, 9.0, 1.0]), ('l', &[12.0, 20.0, 12.0, 15.0])];
            fp::drawing(cv, &ops, x, y, side, 1.6, color);
        }
        Tab::Downloads => {
            let ops: [(char, &[f32]); 4] = [('l', &[12.0, 3.0, 12.0, 15.0]), ('l', &[7.0, 11.0, 12.0, 16.0]), ('l', &[17.0, 11.0, 12.0, 16.0]), ('l', &[5.0, 21.0, 19.0, 21.0])];
            fp::drawing(cv, &ops, x, y, side, 1.6, color);
        }
        Tab::Tv => {
            let ops: [(char, &[f32]); 4] = [('r', &[3.0, 6.0, 18.0, 12.0, 1.5]), ('l', &[8.0, 21.0, 16.0, 21.0]), ('l', &[6.0, 6.0, 10.0, 2.0]), ('l', &[18.0, 6.0, 14.0, 2.0])];
            fp::drawing(cv, &ops, x, y, side, 1.6, color);
        }
        Tab::Movies => {
            let ops: [(char, &[f32]); 7] = [('r', &[4.0, 3.0, 16.0, 18.0, 1.5]), ('d', &[6.5, 6.0, 1.0]), ('d', &[6.5, 12.0, 1.0]), ('d', &[6.5, 18.0, 1.0]), ('d', &[17.5, 6.0, 1.0]), ('d', &[17.5, 12.0, 1.0]), ('d', &[17.5, 18.0, 1.0])];
            fp::drawing(cv, &ops, x, y, side, 1.6, color);
        }
        Tab::Music => {
            let ops: [(char, &[f32]); 5] = [('l', &[9.0, 18.0, 9.0, 6.0]), ('l', &[9.0, 6.0, 20.0, 5.0]), ('l', &[20.0, 5.0, 20.0, 16.0]), ('c', &[6.5, 18.0, 2.5]), ('c', &[17.5, 16.0, 2.5])];
            fp::drawing(cv, &ops, x, y, side, 1.6, color);
        }
        Tab::Calendar => {
            let ops: [(char, &[f32]); 4] = [('r', &[4.0, 5.0, 16.0, 16.0, 2.0]), ('l', &[4.0, 10.0, 20.0, 10.0]), ('l', &[8.0, 3.0, 8.0, 7.0]), ('l', &[16.0, 3.0, 16.0, 7.0])];
            fp::drawing(cv, &ops, x, y, side, 1.6, color);
        }
        Tab::More => {
            let ops: [(char, &[f32]); 6] = [('l', &[4.0, 7.0, 20.0, 7.0]), ('l', &[4.0, 12.0, 20.0, 12.0]), ('l', &[4.0, 17.0, 20.0, 17.0]), ('c', &[9.0, 7.0, 2.0]), ('c', &[15.0, 12.0, 2.0]), ('c', &[8.0, 17.0, 2.0])];
            fp::drawing(cv, &ops, x, y, side, 1.6, color);
        }
    }
}

/// One consistent 24-unit line-icon family (same ops/stroke as tab icons).
fn draw_icon(cv: &mut Canvas, name: &str, x: f32, y: f32, side: f32, color: Color) {
    let ops: &[ (char, &[f32]) ] = match name {
        "pause" => &[('l', &[7.0,5.0,7.0,19.0]), ('l', &[17.0,5.0,17.0,19.0])],
        "play" => &[('g', &[8.0,5.0,19.0,12.0,8.0,19.0])],
        "priority" => &[('l', &[12.0,20.0,12.0,5.0]), ('l', &[6.0,11.0,12.0,4.0]), ('l', &[18.0,11.0,12.0,4.0])],
        "tag" => &[('r', &[3.0,3.0,13.0,13.0,2.0]), ('c', &[7.5,7.5,1.6]), ('l', &[12.0,12.0,21.0,21.0])],
        "trash" => &[('l', &[4.0,7.0,20.0,7.0]), ('r', &[6.0,7.0,12.0,14.0,1.0]), ('l', &[9.0,4.0,15.0,4.0]), ('l', &[10.0,11.0,10.0,17.0]), ('l', &[14.0,11.0,14.0,17.0])],
        "eye" => &[('c', &[12.0,12.0,3.0]), ('l', &[2.0,12.0,6.0,6.0]), ('l', &[6.0,6.0,18.0,6.0]), ('l', &[18.0,6.0,22.0,12.0]), ('l', &[22.0,12.0,18.0,18.0]), ('l', &[18.0,18.0,6.0,18.0]), ('l', &[6.0,18.0,2.0,12.0])],
        "search" => &[('c', &[10.5,10.5,6.0]), ('l', &[15.0,15.0,21.0,21.0])],
        "x" => &[('l', &[5.0,5.0,19.0,19.0]), ('l', &[19.0,5.0,5.0,19.0])],
        "dots" => &[('c', &[5.0,12.0,1.4]), ('c', &[12.0,12.0,1.4]), ('c', &[19.0,12.0,1.4])],
        "chev" => &[('l', &[15.0,4.0,7.0,12.0]), ('l', &[7.0,12.0,15.0,20.0])],
        "refresh" => &[('c', &[12.0,12.0,7.5]), ('l', &[19.5,5.0,19.5,11.0]), ('l', &[19.5,5.0,13.5,5.0])],
        "plus" => &[('l', &[12.0,5.0,12.0,19.0]), ('l', &[5.0,12.0,19.0,12.0])],
        "list" => &[('l', &[8.0,6.0,21.0,6.0]), ('l', &[8.0,12.0,21.0,12.0]), ('l', &[8.0,18.0,21.0,18.0]), ('c', &[4.0,6.0,1.2]), ('c', &[4.0,12.0,1.2]), ('c', &[4.0,18.0,1.2])],
        "info" => &[('c', &[12.0,12.0,9.0]), ('l', &[12.0,11.0,12.0,16.0]), ('c', &[12.0,7.5,1.2])],
        _ => &[('c', &[12.0,12.0,8.0])],
    };
    fp::drawing(cv, ops, x, y, side, 1.6, color);
}

/// Small service glyphs (same line family), keyed by service name.
fn draw_service_glyph(cv: &mut Canvas, name: &str, x: f32, y: f32, side: f32, color: Color) {
    match name {
        "SABnzbd" => draw_icon(cv, "play", x, y, side, color),
        "NZBGet" => { let ops: [(char, &[f32]); 3] = [('l', &[6.0,20.0,6.0,4.0]), ('l', &[6.0,4.0,18.0,20.0]), ('l', &[18.0,20.0,18.0,4.0])]; fp::drawing(cv, &ops, x, y, side, 1.6, color); }
        "Sonarr" => { let ops: [(char, &[f32]); 3] = [('r', &[3.0,6.0,18.0,12.0,1.5]), ('l', &[8.0,21.0,16.0,21.0]), ('l', &[6.0,6.0,10.0,2.0])]; fp::drawing(cv, &ops, x, y, side, 1.6, color); }
        "Radarr" => { let ops: [(char, &[f32]); 3] = [('r', &[4.0,3.0,16.0,18.0,1.5]), ('l', &[9.0,3.0,9.0,21.0]), ('l', &[15.0,3.0,15.0,21.0])]; fp::drawing(cv, &ops, x, y, side, 1.6, color); }
        "Lidarr" => { let ops: [(char, &[f32]); 4] = [('l', &[9.0,18.0,9.0,6.0]), ('l', &[9.0,6.0,20.0,5.0]), ('l', &[20.0,5.0,20.0,16.0]), ('c', &[6.5,18.0,2.5])]; fp::drawing(cv, &ops, x, y, side, 1.6, color); }
        _ => draw_icon(cv, "info", x, y, side, color),
    }
}

/// Segmented control: pill track, springing selected segment, named state.
/// Returns via hits registered on ctx. Height 38 at cursor.
fn segmented(ctx: &mut Ctx, pill_x: f32, left: (&str, Action), right: (&str, Action), right_active: bool) {
    let g = skin::g(); let b = skin::b();
    let y = ctx.y; let track = fp::bounds(MARGIN, y, CONTENT_W, 38.0);
    if ctx.visible(38.0) {
        ctx.cv.round_rect_alpha(track, 19.0 * fp::SCALE, b.key_well, 1.0);
        let pill = fp::bounds(pill_x, y + 3.0, 156.0, 32.0);
        ctx.cv.round_rect_alpha(pill, 16.0 * fp::SCALE, g.accent, 1.0);
        let seg_w = CONTENT_W / 2.0;
        for (i, (label, _)) in [left.clone(), right.clone()].iter().enumerate() {
            let active = (i == 1) == right_active;
            let ink = if active { g.on_accent } else { b.ink_2 };
            ctx.f.label_mid(ctx.cv, fp::t().label, label, MARGIN + i as f32 * seg_w, MARGIN + (i + 1) as f32 * seg_w, y + 9.0, ink);
        }
    }
    let seg_w = CONTENT_W / 2.0;
    ctx.push_hit(fp::bounds(MARGIN, y, seg_w, 38.0), left.1);
    ctx.push_hit(fp::bounds(MARGIN + seg_w, y, seg_w, 38.0), right.1);
    ctx.y += 48.0;
    let _ = g;
}

fn sheet_height(sheet: &Sheet) -> f32 {
    match sheet {
        Sheet::Job { delete_open, .. } => if *delete_open { 86.0 + 4.0 * 56.0 + 2.0 * 56.0 } else { 86.0 + 4.0 * 56.0 },
        Sheet::Item { .. } => 86.0 + 3.0 * 56.0,
    }
}

/// Bottom sheet over a dimmed scrim. Drawn last in draw(); its hits
/// REPLACE all other hits so nothing underneath is tappable.
fn draw_sheet(cv: &mut Canvas, f: &Typography, app: &App, hits: &mut Vec<Hit>) {
    let Some(sheet) = app.sheet.clone() else { return };
    let g = skin::g(); let b = skin::b();
    cv.round_rect_alpha(fp::bounds(0.0, 0.0, W, H), 0.0, 0xff00_0000, 0.80);
    let h = sheet_height(&sheet);
    let top = H - h + app.sheet_y.value.max(0.0);
    let r = fp::bounds(0.0, top, W, h + 24.0);
    cv.round_rect_alpha(r, 22.0 * fp::SCALE, b.key, 1.0);
    // grab handle
    cv.round_rect_alpha(fp::bounds(W / 2.0 - 18.0, top + 8.0, 36.0, 4.0), 2.0 * fp::SCALE, g.line_strong, 1.0);
    let (title, sub) = match &sheet {
        Sheet::Job { name, owner, .. } => (name.clone(), format!("{} job — choose an action", owner.name())),
        Sheet::Item { title, kind, .. } => (title.clone(), format!("{} — choose an action", kind.name())),
    };
    f.label(cv, skin::CARD_HEAD, &f.fit(skin::CARD_HEAD, &title, CONTENT_W - 60.0), MARGIN, top + 20.0, b.ink_1);
    f.label(cv, fp::t().caption, &sub, MARGIN, top + 44.0, b.ink_2);
    // close X
    draw_icon(cv, "x", W - MARGIN - 22.0, top + 18.0, 20.0, b.ink_2);
    let mut sheet_hits: Vec<Hit> = vec![
        (fp::bounds(0.0, 0.0, W, top), Action::SheetClose),
        (fp::bounds(W - MARGIN - 26.0, top + 14.0, 28.0, 28.0), Action::SheetClose),
    ];
    let mut row = |hits: &mut Vec<Hit>, idx: usize, icon: &str, label: &str, desc: &str, danger: bool, a: Action| {
        let y = top + 74.0 + idx as f32 * 56.0;
        let rr = fp::bounds(MARGIN, y, CONTENT_W, 50.0);
        cv.round_rect_alpha(rr, 12.0 * fp::SCALE, if danger { g.fault_soft } else { b.key_well }, 1.0);
        draw_icon(cv, icon, MARGIN + 12.0, y + 13.0, 24.0, if danger { g.fault } else { g.accent });
        f.label(cv, fp::t().body, label, MARGIN + 46.0, y + 5.0, if danger { g.fault } else { b.ink_1 });
        f.label(cv, fp::t().caption, &f.fit(fp::t().caption, desc, CONTENT_W - 58.0), MARGIN + 46.0, y + 27.0, b.ink_2);
        hits.push((rr, a));
    };
    match &sheet {
        Sheet::Job { owner, id, paused, delete_open, .. } => {
            let o = *owner; let i = id.clone();
            if *paused { row(&mut sheet_hits, 0, "play", "Resume", "let this job download again", false, Action::JobResume(o, i.clone())); }
            else { row(&mut sheet_hits, 0, "pause", "Pause", "hold this job, keep it in the queue", false, Action::JobPause(o, i.clone())); }
            row(&mut sheet_hits, 1, "priority", "Priority", "cycle this job's priority up a step", false, Action::JobPriority(o, i.clone()));
            row(&mut sheet_hits, 2, "tag", "Category", "cycle the category this job files under", false, Action::JobCategory(o, i.clone()));
            row(&mut sheet_hits, 3, "trash", "Delete", "remove this job — you choose about its files", true, Action::SheetDeleteOpen);
            if *delete_open {
                row(&mut sheet_hits, 4, "trash", "Delete only", "remove the job, keep downloaded files", true, Action::JobDelete(o, i.clone(), false));
                row(&mut sheet_hits, 5, "trash", "Delete with files", "remove the job and delete its files", true, Action::JobDelete(o, i.clone(), true));
            }
        }
        Sheet::Item { kind, id, monitored, .. } => {
            let k = *kind; let i = *id;
            row(&mut sheet_hits, 0, "eye", if *monitored { "Stop monitoring" } else { "Monitor" }, if *monitored { "stop watching this title for new files" } else { "watch this title for new files" }, false, Action::ToggleMonitored(k, i, !monitored));
            let search_a = match k { ArrKind::Sonarr => Action::SeriesSearch(i), ArrKind::Radarr => Action::MovieSearch(i), ArrKind::Lidarr => Action::ArtistSearch(i) };
            row(&mut sheet_hits, 1, "search", "Search now", "ask the service to search for this title", false, search_a);
            row(&mut sheet_hits, 2, "x", "Close", "dismiss this menu", false, Action::SheetClose);
        }
    }
    *hits = sheet_hits;
}

/// Hero header for a detail screen: edge-to-edge fanart (centre-cropped)
/// or poster crop or a slab, a deep bottom scrim, the display-size title
/// over it, then a badges row. Advances ctx.y past hero + badges.
fn draw_hero(ctx: &mut Ctx, app: &mut App, kind: ArrKind, item: &LibraryItem) {
    let g = skin::g();
    let b = skin::b();
    let top = ctx.y;
    let hero_h = 200.0;
    let r = fp::bounds(0.0, top, W, hero_h);
    if ctx.visible(hero_h) {
        ctx.cv.fill(r, skin::b().key);
        let fan = app.art.peek(&art_key(kind, item.id, "fanart")).cloned();
        let img = fan.or_else(|| app.art.peek(&art_key(kind, item.id, "poster")).cloned());
        if let Some(img) = img {
            let cropped = crop_center(&img, W / hero_h);
            image::blit(ctx.cv, &cropped, r);
        } else {
            ctx.cv.fill(r, title_color(&item.title));
            let initial = item.title.chars().next().unwrap_or('?').to_string();
            ctx.f.label_mid(ctx.cv, skin::DISPLAY, &initial, 0.0, W, top + 70.0, 0xffff_ffff);
        }
        // Bottom scrim: per-row alpha strips, darkening toward the bottom.
        for i in 0..30 {
            let sy = top + hero_h - 120.0 + i as f32 * 4.0;
            let alpha = 0.18 + 0.76 * (i as f32 / 29.0);
            ctx.cv.round_rect_alpha(fp::bounds(0.0, sy, W, 4.0), 0.0, 0xff00_0000, alpha);
        }
        let title = match item.year {
            Some(y) => format!("{} ({y})", item.title),
            None => item.title.clone(),
        };
        // Step the display size down until the whole title fits — a
        // hero title is never ellipsised.
        let style = [skin::DISPLAY, skin::DISPLAY_M, skin::DISPLAY_S]
            .into_iter()
            .find(|s| ctx.f.width(*s, &title) <= W - 40.0)
            .unwrap_or(skin::DISPLAY_S);
        ctx.f.label(ctx.cv, style, &title, MARGIN, top + hero_h - 92.0 + (skin::DISPLAY.line - style.line), 0xffff_ffff);
        let sub = format!("{} · {}", item.status, if item.monitored { "Monitored" } else { "Not monitored" });
        ctx.f.label(ctx.cv, fp::t().body, &sub, MARGIN, top + hero_h - 40.0, 0xffd9_d9e0);
    }
    ctx.y += hero_h + 14.0;
    // Badges row under the hero.
    let by = ctx.y;
    let mut bx = MARGIN;
    bx += chip(ctx, bx, by, if item.monitored { "Monitored" } else { "Not monitored" }, g.accent_soft, b.ink_1) + 6.0;
    if let Some(q) = &item.file_quality_name {
        bx += chip(ctx, bx, by, q, g.recess, b.ink_1) + 6.0;
    }
    if let Some(cf) = item.custom_format_score {
        let _ = chip(ctx, bx, by, &format!("CF {cf}"), g.recess, b.ink_1);
    }
    ctx.y += 30.0;
    let _ = g;
}


/// Second pass of the top chrome for hero detail screens: the same
/// translucent slab + back/title/service-chip/overflow, drawn AFTER
/// the content so it sits OVER the full-bleed hero art. Hits were
/// registered by the first pass in draw(); this pass is visual only.
fn draw_top_chrome_over(cv: &mut Canvas, f: &Typography, app: &App, screen: &Screen) {
    let g = skin::g();
    {
        let sr = fp::bounds(10.0, 38.0, W - 20.0, 50.0);
        cv.round_rect_alpha(fp::bounds(10.0, 44.0, W - 20.0, 50.0), 18.0 * fp::SCALE, 0xff00_0000, 0.30);
        cv.round_rect_alpha(fp::bounds(10.0, 41.0, W - 20.0, 50.0), 18.0 * fp::SCALE, 0xff00_0000, 0.18);
        cv.round_rect_alpha(sr, 18.0 * fp::SCALE, 0xff14_141c, 0.92);
    }
    let hr = fp::bounds(18.0, 46.0, 34.0, 34.0);
    fp::plate(cv, hr, skin::b().key);
    draw_hamburger(cv, 23.0, 51.0, skin::b().ink_1);
    let r = fp::bounds(58.0, 46.0, 34.0, 34.0);
    fp::plate(cv, r, skin::b().key);
    draw_icon(cv, "chev", 63.0, 51.0, 24.0, skin::b().ink_1);
    let (title, svc_name, overflow): (String, Option<&str>, bool) = match screen {
        Screen::TvDetail(id) => (app.sonarr.library.iter().find(|i| i.id == *id).map(|i| i.title.clone()).unwrap_or_else(|| "Series".into()), Some("Sonarr"), true),
        Screen::MovieDetail(id) => (app.radarr.library.iter().find(|i| i.id == *id).map(|i| i.title.clone()).unwrap_or_else(|| "Movie".into()), Some("Radarr"), true),
        Screen::MusicDetail(id) => (app.lidarr.library.iter().find(|i| i.id == *id).map(|i| i.title.clone()).unwrap_or_else(|| "Artist".into()), Some("Lidarr"), true),
        _ => (screen_title(screen), None, false),
    };
    let title = f.fit(skin::SCREEN_TITLE, &title, 128.0);
    f.label(cv, skin::SCREEN_TITLE, &title, 100.0, 47.0, g.ink_1);
    if let Some(name) = svc_name {
        let cw = 26.0 + f.width(fp::t().caption, name) + 8.0;
        let cx0 = 232.0;
        let cr = fp::bounds(cx0, 50.0, cw, 26.0);
        cv.round_rect_alpha(cr, 13.0 * fp::SCALE, skin::b().key, 1.0);
        draw_service_glyph(cv, name, cx0 + 5.0, 54.0, 18.0, g.accent);
        f.label(cv, fp::t().caption, name, cx0 + 26.0, 55.0, skin::b().ink_1);
    }
    if overflow {
        let r = fp::bounds(306.0, 46.0, 34.0, 34.0);
        fp::plate(cv, r, skin::b().key);
        draw_icon(cv, "dots", 311.0, 51.0, 24.0, skin::b().ink_1);
    }
}

/// Hamburger glyph in the shared 24-unit line family.
fn draw_hamburger(cv: &mut Canvas, x: f32, y: f32, color: Color) {
    let ops: [(char, &[f32]); 3] = [('l', &[5.0, 7.0, 19.0, 7.0]), ('l', &[5.0, 12.0, 19.0, 12.0]), ('l', &[5.0, 17.0, 19.0, 17.0])];
    fp::drawing(cv, &ops, x, y, 24.0, 1.8, color);
}

/// "Saturday 27 December" for the guest clock's today.
fn date_words() -> String {
    const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    let days = violet::time::now_utc().div_euclid(86_400);
    let (_y, m, d) = civil_from_days(days);
    let wd = DAYS[((days + 4).rem_euclid(7)) as usize];
    format!("{wd} {d} {}", MONTHS[(m - 1) as usize])
}

/// "5 of 5 services Up" / "3 of 5 Up \u{b7} 2 Down" from live state.
fn services_summary(app: &App) -> String {
    let total = ServiceKind::all().len();
    let up = ServiceKind::all().iter().filter(|k| app.svc.get(k).map(|s| s.up).unwrap_or(false)).count();
    if up == total { format!("{total} of {total} services Up") }
    else if up == 0 && app.svc.is_empty() { "Services not checked yet".to_string() }
    else { format!("{up} of {total} Up \u{b7} {} Down", total - up) }
}

/// The navigation drawer (R6): slides in from the left on a spring
/// (drawn at an interpolated X offset \u{2014} the sheet's Y trick on the
/// other axis), scrim behind, one row per destination carrying its
/// service-colour icon, name, live state line and badge count; the
/// current screen's row is tinted in its accent.
fn draw_drawer(cv: &mut Canvas, f: &Typography, app: &mut App, hits: &mut Vec<Hit>) {
    let g = skin::g();
    let b = skin::b();
    let v = app.drawer_x.value.clamp(0.0, 1.0);
    let pw = 276.0;
    let dx = -pw * (1.0 - v);
    // scrim
    cv.round_rect_alpha(fp::bounds(0.0, 0.0, W, H), 0.0, 0xff00_0000, 0.55 * v);
    // panel shadow + panel
    cv.round_rect_alpha(fp::bounds(dx + pw - 4.0, 0.0, 14.0, H), 0.0, 0xff00_0000, 0.30 * v);
    cv.round_rect_alpha(fp::bounds(dx, 0.0, pw, H), 0.0, 0xff10_1016, 0.98);
    // header: wordmark + date
    f.label(cv, skin::SCREEN_TITLE, "360arr", dx + 20.0, 44.0, g.ink_1);
    f.label(cv, fp::t().caption, &date_words(), dx + 20.0, 78.0, g.ink_3);
    cv.round_rect_alpha(fp::bounds(dx + 20.0, 104.0, pw - 40.0, 1.0), 0.0, 0xffff_ffff, 0.08);
    let cur = app.screen().tab();
    let any_paused = app.dl.sab.as_ref().map(|q| q.paused).unwrap_or(false) || app.dl.nzb_status.as_ref().map(|st| st.download_paused).unwrap_or(false);
    let svc_state = |app: &App, kind: ServiceKind, missing: u32| -> (String, Color) {
        match app.svc.get(&kind) {
            Some(s) if s.up => (format!("{missing} wanted \u{b7} Up"), g.ink_3),
            Some(_) => (format!("{missing} wanted \u{b7} Down"), g.fault),
            None => (format!("{missing} wanted \u{b7} Not checked"), g.ink_3),
        }
    };
    let cal_n = if !app.cal.is_empty() { app.cal.len() } else { app.home_cal.len() };
    let rows: [(Tab, &str, String, Color, u32); 7] = [
        (Tab::Home, "Home", date_words(), g.ink_3, 0),
        (Tab::Downloads, "Downloads", if !app.dl.loaded { "Not loaded yet".to_string() } else if any_paused { format!("{} jobs \u{b7} Paused", app.dl.jobs.len()) } else { format!("{} jobs \u{b7} Downloading", app.dl.jobs.len()) }, g.ink_3, badge_count(app, Tab::Downloads)),
        (Tab::Tv, "TV", svc_state(app, ServiceKind::Sonarr, app.sonarr.missing_total).0, svc_state(app, ServiceKind::Sonarr, app.sonarr.missing_total).1, badge_count(app, Tab::Tv)),
        (Tab::Movies, "Movies", svc_state(app, ServiceKind::Radarr, app.radarr.missing_total).0, svc_state(app, ServiceKind::Radarr, app.radarr.missing_total).1, badge_count(app, Tab::Movies)),
        (Tab::Music, "Music", svc_state(app, ServiceKind::Lidarr, app.lidarr.missing_total).0, svc_state(app, ServiceKind::Lidarr, app.lidarr.missing_total).1, badge_count(app, Tab::Music)),
        (Tab::Calendar, "Calendar", if cal_n == 0 { "Nothing loaded yet".to_string() } else { format!("{cal_n} events coming up") }, g.ink_3, 0),
        (Tab::More, "Health & Settings", services_summary(app), g.ink_3, 0),
    ];
    let mut y = 118.0;
    for (tab, name, state, state_ink, count) in rows {
        let accent = screen_accent(tab);
        let active = tab == cur;
        if active {
            cv.round_rect_alpha(fp::bounds(dx + 10.0, y, pw - 20.0, 50.0), 12.0 * fp::SCALE, accent, 0.16);
            cv.round_rect_alpha(fp::bounds(dx + 10.0, y + 8.0, 3.0, 34.0), 1.5 * fp::SCALE, accent, 1.0);
        }
        draw_tab_icon(cv, tab, dx + 24.0, y + 13.0, 24.0, accent);
        f.label(cv, fp::t().body, name, dx + 60.0, y + 5.0, if active { accent } else { b.ink_1 });
        let state = f.fit(fp::t().caption, &state, pw - 84.0);
        f.label(cv, fp::t().caption, &state, dx + 60.0, y + 29.0, state_ink);
        if count > 0 {
            let bx = dx + pw - 30.0; let by = y + 17.0;
            cv.circle(bx * fp::SCALE, by * fp::SCALE + 8.0 * fp::SCALE, 8.5 * fp::SCALE, 0xffff_453a);
            let txt = if count > 99 { "99".to_string() } else { count.to_string() };
            f.label_mid(cv, fp::t().caption, &txt, bx - 9.0, bx + 9.0, by, 0xffff_ffff);
        }
        // Hit rects use the SETTLED geometry (dx = 0), not the
        // spring's current animated offset: while the drawer is still
        // settling, a tap aimed at a row's resting place must land on
        // that row on the first tap — at the animated offset it fell
        // through to the scrim behind and only closed the drawer.
        hits.push((fp::bounds(0.0, y, pw, 52.0), Action::TabGo(tab)));
        y += 56.0;
    }
    // footer: leave-app row, then global status in words
    cv.round_rect_alpha(fp::bounds(dx + 20.0, H - 96.0, pw - 40.0, 1.0), 0.0, 0xffff_ffff, 0.08);
    f.label(cv, fp::t().body, "\u{2039} Leave to Home screen", dx + 20.0, H - 86.0, b.ink_1);
    hits.push((fp::bounds(10.0, H - 92.0, pw - 20.0, 30.0), Action::LauncherHome));
    cv.round_rect_alpha(fp::bounds(dx + 20.0, H - 56.0, pw - 40.0, 1.0), 0.0, 0xffff_ffff, 0.08);
    f.label(cv, fp::t().caption, &services_summary(app), dx + 20.0, H - 44.0, g.ink_3);
    f.label(cv, fp::t().caption, &format!("{} active downloads", app.dl.jobs.len()), dx + 20.0, H - 24.0, g.ink_3);
    // scrim hit LAST in the drawer list is wrong for find-first:
    // rows were pushed first, so insert the scrim at the FRONT of
    // the row block only after rows \u{2014} no: scrim must lose to rows
    // and win over everything behind the drawer. Rows are already in
    // `hits` ahead of the content hits (caller prepends the whole
    // drawer list), so append the scrim now: it sits after the rows,
    // before all content hits.
    hits.push((fp::bounds(0.0, 0.0, W, H), Action::CloseDrawer));
}

fn draw_home(ctx: &mut Ctx, app: &mut App) {
    let g = skin::g();
    let b = skin::b();
    // R6 hub header strip: the dashboard is home base \u{2014} global
    // status in words before the rails (services, downloads, wanted).
    {
        let top = ctx.y;
        let _r = ctx.card(58.0);
        let wanted = app.sonarr.missing_total + app.radarr.missing_total + app.lidarr.missing_total;
        ctx.f.label(ctx.cv, fp::t().body, &services_summary(app), MARGIN + 12.0, top + 7.0, g.ink_1);
        let sub = format!("{} \u{b7} {} active \u{b7} {} wanted", date_words(), app.dl.jobs.len(), wanted);
        ctx.f.label(ctx.cv, fp::t().caption, &ctx.f.fit(fp::t().caption, &sub, CONTENT_W - 24.0), MARGIN + 12.0, top + 33.0, g.ink_3);
    }
    // --- Hero carousel (NZB360 dashboard reference): full-bleed fanart,
    // display title bottom-left, amber rating badge, dot pagination.
    {
        let items: Vec<LibraryItem> = app.sonarr.library.iter().take(5).cloned().collect();
        if !items.is_empty() {
            // Home art trigger: the hero fetches the fanart/poster it
            // displays as Home is painted, so a settled Home never
            // lingers on initial-letter tiles just because no library
            // grid or detail screen was visited first. load_art is
            // cache/tried-guarded, so repeat paints cost nothing.
            for it in &items {
                app.load_art(ArrKind::Sonarr, it.id, "fanart", 720);
                app.load_art(ArrKind::Sonarr, it.id, "poster", 342);
            }
            let idx = app.hero_idx % items.len();
            let item = &items[idx];
            let top = ctx.y;
            let hero_h = 208.0;
            let r = fp::bounds(0.0, top, W, hero_h);
            if ctx.visible(hero_h) {
                ctx.cv.fill(r, title_color(&item.title));
                let fan = app.art.peek(&art_key(ArrKind::Sonarr, item.id, "fanart")).cloned();
                let img = fan.or_else(|| app.art.peek(&art_key(ArrKind::Sonarr, item.id, "poster")).cloned());
                if let Some(img) = img { let cropped = crop_center(&img, W / hero_h); image::blit(ctx.cv, &cropped, r); }
                for i in 0..26 {
                    let sy = top + hero_h - 104.0 + i as f32 * 4.0;
                    let alpha = 0.15 + 0.80 * (i as f32 / 25.0);
                    ctx.cv.round_rect_alpha(fp::bounds(0.0, sy, W, 4.0), 0.0, 0xff00_0000, alpha);
                }
                let title = item.title.to_uppercase();
                ctx.f.label(ctx.cv, skin::DISPLAY_S, &ctx.f.fit(skin::DISPLAY_S, &title, W - 130.0), MARGIN, top + hero_h - 64.0, 0xffff_ffff);
                // Rating badge only when the payload carried a real
                // rating; with none, the sub-line starts at the margin
                // (no empty badge, no gap).
                let badge = item.rating.map(|r| format!("{:.1} \u{2605}", r));
                let mut sub_x = MARGIN;
                if let Some(badge) = &badge {
                    chip(ctx, MARGIN, top + hero_h - 30.0, badge, g.caution, g.on_caution);
                    sub_x += ctx.f.width(fp::t().caption, badge) + 16.0 + 8.0;
                }
                let sub = format!("{} \u{b7} {} episodes", item.year.map(|y| y.to_string()).unwrap_or_default(), item.extra_count);
                ctx.f.label(ctx.cv, fp::t().caption, &sub, sub_x, top + hero_h - 28.0, 0xffd9_d9e0);
                // dot pagination bottom-right
                for (i, _) in items.iter().enumerate() {
                    let dx = W - MARGIN - (items.len() as f32 - i as f32) * 12.0;
                    if i == idx { ctx.cv.round_rect_alpha(fp::bounds(dx, top + hero_h - 24.0, 14.0, 4.0), 2.0 * fp::SCALE, 0xffff_ffff, 1.0); }
                    else { ctx.cv.circle((dx + 2.0) * fp::SCALE, (top + hero_h - 22.0) * fp::SCALE, 2.0 * fp::SCALE, 0xffa6_a6b1); }
                }
            }
            ctx.push_hit(r, Action::HeroGo(idx));
            ctx.y += hero_h + 12.0;
        }
    }
    // --- From Sonarr — Recently Downloaded rail.
    {
        let items: Vec<LibraryItem> = app.sonarr.library.iter().take(4).cloned().collect();
        if !items.is_empty() {
            // Home art trigger (rail): fetch the posters this rail
            // displays as Home is painted (same guard as the hero).
            for it in &items {
                app.load_art(ArrKind::Sonarr, it.id, "poster", 256);
            }
            let top = ctx.y;
            let r = ctx.card(158.0);
            draw_service_glyph(ctx.cv, "Sonarr", MARGIN + 12.0, top + 10.0, 20.0, g.accent);
            ctx.f.label(ctx.cv, fp::t().caption, "From Sonarr", MARGIN + 38.0, top + 8.0, g.link);
            ctx.f.label(ctx.cv, skin::CARD_HEAD, "Recently Downloaded", MARGIN + 38.0, top + 24.0, b.ink_1);
            for (i, item) in items.iter().enumerate() {
                let x = MARGIN + 12.0 + i as f32 * 76.0;
                let pr = fp::bounds(x, top + 48.0, 68.0, 92.0);
                if ctx.visible(158.0) {
                    match app.art.peek(&art_key(ArrKind::Sonarr, item.id, "poster")).cloned() {
                        Some(img) => image::blit(ctx.cv, &img, pr),
                        None => {
                            ctx.cv.round_rect_alpha(pr, 8.0 * fp::SCALE, title_color(&item.title), 1.0);
                            let initial = item.title.chars().next().unwrap_or('?').to_string();
                            ctx.f.label_mid(ctx.cv, fp::t().title, &initial, x, x + 68.0, top + 78.0, 0xffff_ffff);
                        }
                    }
                }
                let ep = app.home_cal.iter().find(|e| e.source == ServiceKind::Sonarr && e.entry.owner_title == item.title).map(|e| e.entry.detail.clone()).unwrap_or_else(|| "S01E01".to_string());
                ctx.f.label_mid(ctx.cv, fp::t().caption, &ep, x, x + 68.0, top + 142.0, g.link);
                ctx.push_hit(pr, Action::Go(Screen::TvDetail(item.id)));
            }
            let _ = r;
        }
    }
    // No Refresh furniture on Home: the FAB is the refresh action.

    // Downloads slab card: big speed readout, jobs/left, overall bar.
    {
        let totals = combined_totals(&app.dl.jobs);
        let total_size: u64 = app.dl.jobs.iter().map(|j| j.size_bytes).sum();
        let agg_pct = if total_size > 0 { 100.0 * (1.0 - totals.total_left_bytes as f64 / total_size as f64) } else { 0.0 };
        let top = ctx.y;
        let r = ctx.card(172.0);
        ctx.f.label(ctx.cv, skin::CARD_HEAD, "Downloads", MARGIN + 12.0, top + 10.0, b.ink_2);
        ctx.f.label(ctx.cv, skin::READOUT, &model::fmt_speed(totals.total_speed_bps), MARGIN + 12.0, top + 34.0, b.ink_1);
        // Progress ring beside the readout (aggregate %).
        if ctx.visible(172.0) {
            let (cx, cy, rr) = ((MARGIN + CONTENT_W - 52.0) * fp::SCALE, (top + 56.0) * fp::SCALE, 24.0 * fp::SCALE);
            ctx.cv.ring(cx, cy, rr, 5.0 * fp::SCALE, b.key_well);
            let frac = (agg_pct / 100.0).clamp(0.0, 1.0) as f32;
            if frac > 0.01 { ctx.cv.arc(cx, cy, rr, 5.0 * fp::SCALE, std::f32::consts::FRAC_PI_2 - frac * std::f32::consts::TAU, std::f32::consts::FRAC_PI_2, g.accent); }
            let pct_s = format!("{:.0}%", agg_pct);
            ctx.f.label_mid(ctx.cv, fp::t().caption, &pct_s, MARGIN + CONTENT_W - 76.0, MARGIN + CONTENT_W - 28.0, top + 47.0, b.ink_1);
        }
        // Bar-chart sparkline (NZB360 reference): violet bars of total speed.
        if ctx.visible(172.0) && app.speed_hist.len() > 1 {
            let (sx, sy, sw, sh) = (MARGIN + 12.0, top + 88.0, CONTENT_W - 24.0, 34.0);
            let maxv = app.speed_hist.iter().max().copied().unwrap_or(1).max(1) as f32;
            let n = app.speed_hist.len();
            let bw = (sw / n as f32).max(1.0);
            for (i, v) in app.speed_hist.iter().enumerate() {
                let bh = ((*v as f32 / maxv) * (sh - 2.0)).max(1.0);
                ctx.cv.round_rect_alpha(fp::bounds(sx + i as f32 * bw, sy + sh - bh, bw - 1.0, bh), 1.0 * fp::SCALE, g.accent, 0.9);
            }
        }
        let line = format!("{} jobs · {} left · {:.0}% done", totals.job_count, model::fmt_bytes(totals.total_left_bytes), agg_pct);
        ctx.f.label(ctx.cv, fp::t().body, &line, MARGIN + 12.0, top + 128.0, b.ink_2);
        if ctx.visible(172.0) {
            progress_bar(ctx, MARGIN + 12.0, top + 154.0, CONTENT_W - 24.0, agg_pct);
        }
        ctx.push_hit(r, Action::TabGo(Tab::Downloads));
    }

    // Health slab card: five service chips (dot + name + Up/Down word).
    {
        let top = ctx.y;
        let r = ctx.card(104.0);
        ctx.f.label(ctx.cv, skin::CARD_HEAD, "Health", MARGIN + 12.0, top + 10.0, b.ink_2);
        let mut cx = MARGIN + 12.0;
        let mut cy = top + 44.0;
        for kind in ServiceKind::all() {
            let up = app.svc.get(&kind).map(|st| st.up).unwrap_or(false);
            let word = format!("{} {}", kind.name(), model::up_word(up));
            let w = ctx.f.width(fp::t().caption, &word) + 26.0;
            if cx + w > MARGIN + CONTENT_W - 12.0 {
                cx = MARGIN + 12.0;
                cy += 26.0;
            }
            status_chip(ctx, cx, cy, &word, up);
            ctx.push_hit(fp::bounds(cx, cy, w, 20.0), Action::HealthGo);
            cx += w + 6.0;
        }
        ctx.push_hit(r, Action::TabGo(Tab::More));
    }

    // Next up slab card.
    {
        let top = ctx.y;
        let r = ctx.card(118.0);
        ctx.f.label(ctx.cv, skin::CARD_HEAD, "Next up", MARGIN + 12.0, top + 10.0, b.ink_2);
        if let Some(e) = &app.home_cal_err {
            ctx.f.label(ctx.cv, fp::t().caption, &ctx.f.fit(fp::t().caption, e, CONTENT_W - 24.0), MARGIN + 12.0, top + 40.0, g.fault);
        } else if app.home_cal.is_empty() {
            ctx.f.label(ctx.cv, fp::t().caption, "Nothing in the next 7 days.", MARGIN + 12.0, top + 40.0, b.ink_2);
        } else {
            let today = violet::time::now_utc();
            for (i, e) in app.home_cal.iter().enumerate() {
                let y = top + 38.0 + i as f32 * 24.0;
                let day = ctx.f.fit(fp::t().caption, &model::day_label(&e.entry.date, today), 104.0);
                ctx.f.label(ctx.cv, fp::t().caption, &day, MARGIN + 12.0, y + 2.0, b.ink_2);
                let svc = e.source.name();
                let sx = MARGIN + 122.0;
                let cw = chip(ctx, sx, y, svc, g.recess, b.ink_1);
                let t = if e.entry.owner_title.is_empty() || e.entry.owner_title == e.entry.title { e.entry.title.clone() } else { format!("{} {}", e.entry.owner_title, e.entry.detail).trim().to_string() };
                let title = ctx.f.fit(fp::t().caption, &t, MARGIN + CONTENT_W - (sx + cw + 8.0));
                ctx.f.label(ctx.cv, fp::t().caption, &title, sx + cw + 6.0, y + 2.0, b.ink_1);
                ctx.push_hit(fp::bounds(MARGIN + 6.0, y, CONTENT_W - 12.0, 22.0), Action::NextUp(i));
            }
        }
        ctx.push_hit(r, Action::TabGo(Tab::Calendar));
    }
    let _ = g;
}

// -------------------------------------------------------------- downloads

fn draw_downloads(ctx: &mut Ctx, app: &mut App) {
    let g = skin::g();
    let b = skin::b();
    refresh_hint(ctx, true);
    let totals = combined_totals(&app.dl.jobs);
    // --- NZB360-style speed bar: big readout + violet BAR sparkline + ETA/total.
    {
        let top = ctx.y;
        let r = ctx.card(66.0);
        ctx.f.label(ctx.cv, skin::DISPLAY_S, &model::fmt_speed(totals.total_speed_bps), MARGIN + 12.0, top + 16.0, b.ink_1);
        if ctx.visible(66.0) && app.speed_hist.len() > 1 {
            let (sx, sy, sw, sh) = (MARGIN + 128.0, top + 12.0, 108.0, 42.0);
            let maxv = app.speed_hist.iter().max().copied().unwrap_or(1).max(1) as f32;
            let n = app.speed_hist.len();
            let bw = (sw / n as f32).max(1.0);
            for (i, v) in app.speed_hist.iter().enumerate() {
                let bh = ((*v as f32 / maxv) * (sh - 2.0)).max(1.0);
                ctx.cv.round_rect_alpha(fp::bounds(sx + i as f32 * bw, sy + sh - bh, bw - 1.0, bh), 1.0 * fp::SCALE, g.accent, 0.9);
            }
        }
        let eta = app.dl.jobs.iter().filter_map(|j| j.eta_seconds).max().unwrap_or(0);
        ctx.f.label_end(ctx.cv, fp::t().body, &model::fmt_eta(Some(eta)), MARGIN + CONTENT_W - 12.0, top + 12.0, b.ink_1);
        ctx.f.label_end(ctx.cv, fp::t().caption, &model::fmt_bytes(totals.total_left_bytes), MARGIN + CONTENT_W - 12.0, top + 34.0, b.ink_2);
        let _ = r;
    }
    // --- Filter tab row (All with count / Active / Downloading / Finished=History).
    {
        let labels = [format!("All {}", totals.job_count), "Active".to_string(), "Downloading".to_string(), "Finished".to_string()];
        let mut cx = MARGIN;
        let cy = ctx.y;
        for (fi, lab) in labels.iter().enumerate() {
            let w = ctx.f.width(fp::t().caption, lab) + 18.0;
            let active = app.dl_filter == fi as u8;
            chip(ctx, cx, cy, lab, if active { g.accent } else { g.recess }, if active { g.on_accent } else { b.ink_1 });
            ctx.push_hit(fp::bounds(cx, cy, w, 20.0), Action::DlFilter(fi as u8));
            cx += w + 6.0;
        }
        ctx.y += 28.0;
    }
    // --- Sort + labels row.
    {
        let cy = ctx.y;
        let sort_lab = if app.dl_sort_prog { "Progress \u{2193}" } else { "Progress \u{2191}" };
        let w = ctx.f.width(fp::t().caption, sort_lab) + 18.0;
        chip(ctx, MARGIN, cy, sort_lab, g.recess, b.ink_1);
        ctx.push_hit(fp::bounds(MARGIN, cy, w, 20.0), Action::DlSortToggle);
        let cats = dl_categories(app);
        let cat_lab = if app.dl_cat_idx % (cats.len() + 1) == 0 { "All Labels".to_string() } else { cats[app.dl_cat_idx % (cats.len() + 1) - 1].clone() };
        let w2 = ctx.f.width(fp::t().caption, &cat_lab) + 18.0;
        chip(ctx, MARGIN + w + 8.0, cy, &cat_lab, g.accent_soft, b.ink_1);
        ctx.push_hit(fp::bounds(MARGIN + w + 8.0, cy, w2, 20.0), Action::DlCatCycle);
        ctx.f.label_end(ctx.cv, fp::t().caption, &format!("{} jobs", totals.job_count), MARGIN + CONTENT_W, cy + 2.0, b.ink_2);
        ctx.y += 28.0;
    }
    if app.dl_filter == 3 {
        draw_history(ctx, app, false);
        return;
    }
    // Speed limits per client + Add NZB (global pause lives on the centre pill).
    let sab_limit_label = match &app.dl.sab {
        Some(q) if q.speed_limit.is_some() => model::sab_readback_limit_words(q.speed_limit.as_deref()),
        _ => model::sab_limit_words(app.sab_limit_pct),
    };
    ctx.btn_pair(
        (&format!("SAB limit: {sab_limit_label}"), Action::SabLimitCycle),
        (&format!("NZBGet limit: {}", model::nzbget_rate_words(app.nzb_rate_kbps)), Action::NzbLimitCycle),
    );
    ctx.wide_btn("Add NZB by URL", false, Action::Go(Screen::AddNzb));
    if let Some(e) = &app.dl.sab_err { ctx.fit_line(fp::t().caption, e, g.fault); }
    if let Some(e) = &app.dl.nzb_err { ctx.fit_line(fp::t().caption, e, g.fault); }
    // Filtered + sorted job list.
    let cats = dl_categories(app);
    let cat_filter: Option<String> = if app.dl_cat_idx % (cats.len() + 1) == 0 { None } else { Some(cats[app.dl_cat_idx % (cats.len() + 1) - 1].clone()) };
    let mut jobs: Vec<CombinedJob> = app.dl.jobs.iter().filter(|j| {
        let state_ok = match app.dl_filter { 1 => j.speed_bps > 0, 2 => j.status.to_lowercase().contains("download"), _ => true };
        let cat_ok = cat_filter.as_ref().map(|c| &j.category == c).unwrap_or(true);
        state_ok && cat_ok
    }).cloned().collect();
    if app.dl_sort_prog { jobs.sort_by(|a, b| b.progress_pct.partial_cmp(&a.progress_pct).unwrap_or(std::cmp::Ordering::Equal)); }
    else { jobs.sort_by(|a, b| a.progress_pct.partial_cmp(&b.progress_pct).unwrap_or(std::cmp::Ordering::Equal)); }
    if jobs.is_empty() { ctx.line(fp::t().body, "Nothing matches this filter.", g.ink_2); }
    for job in &jobs {
        let top = ctx.y;
        ctx.card(88.0);
        let paused = job.status.eq_ignore_ascii_case("Paused") || job.status.eq_ignore_ascii_case("PAUSED");
        let (state_word, state_ink) = if paused { ("Paused", g.caution) } else if job.status.to_lowercase().contains("download") { ("Downloading", g.active) } else if job.progress_pct >= 99.9 { ("Finished", g.active) } else { ("Queued", g.ink_3) };
        ctx.f.label(ctx.cv, fp::t().body, &ctx.f.fit(fp::t().body, &job.name, CONTENT_W - 110.0), MARGIN + 12.0, top + 6.0, b.ink_1);
        ctx.f.label_end(ctx.cv, fp::t().body, state_word, MARGIN + CONTENT_W - 12.0, top + 6.0, state_ink);
        // thin progress line
        if ctx.visible(88.0) {
            let bar = fp::bounds(MARGIN + 12.0, top + 32.0, CONTENT_W - 24.0, 4.0);
            ctx.cv.round_rect(bar, 2.0, b.key_well);
            let fw = ((CONTENT_W - 24.0) * (job.progress_pct.clamp(0.0, 100.0) as f32) / 100.0).max(0.0);
            if fw > 1.0 { ctx.cv.round_rect(fp::bounds(MARGIN + 12.0, top + 32.0, fw, 4.0), 2.0, g.accent); }
        }
        let done = job.size_bytes.saturating_sub(job.size_left_bytes);
        let meta = format!("{} \u{b7} {} / {}", if job.category.is_empty() { "no category" } else { &job.category }, model::fmt_bytes(done), model::fmt_bytes(job.size_bytes));
        ctx.f.label(ctx.cv, fp::t().caption, &meta, MARGIN + 12.0, top + 42.0, b.ink_2);
        // speed pill (green-tinted) + owner chip + Actions (opens the sheet)
        let spd = format!("\u{2193} {}", model::fmt_speed(job.speed_bps));
        let pw = ctx.f.width(fp::t().caption, &spd) + 16.0;
        chip(ctx, MARGIN + 12.0, top + 60.0, &spd, g.active_soft, g.active);
        let ow = ctx.f.width(fp::t().caption, job.owner.name()) + 16.0;
        chip(ctx, MARGIN + 20.0 + pw, top + 60.0, job.owner.name(), g.recess, b.ink_1);
        ctx.btn(MARGIN + CONTENT_W - 76.0, top + 56.0, 64.0, 28.0, "Actions", false, false, Action::OpenJobSheet(job.owner, job.owner_id.clone()));
    }
    ctx.fit_line(fp::t().caption, "Tap a job's Actions for Pause, Priority, Category and Delete.", g.ink_3);
    let _ = b;
}

fn dl_categories(app: &App) -> Vec<String> {
    let mut cats: Vec<String> = Vec::new();
    for j in &app.dl.jobs { if !j.category.is_empty() && !cats.contains(&j.category) { cats.push(j.category.clone()); } }
    cats
}

fn draw_history(ctx: &mut Ctx, app: &mut App, standalone: bool) {
    let g = skin::g();
    let b = skin::b();
    if standalone { refresh_hint(ctx, false); }
    ctx.line(skin::CARD_HEAD, "SABnzbd history", g.ink_1);
    if app.dl.sab_hist.is_empty() {
        ctx.line(fp::t().caption, "No SABnzbd history.", g.ink_3);
    }
    for h in &app.dl.sab_hist {
        let top = ctx.y;
        ctx.card(56.0);
        ctx.f.label(ctx.cv, fp::t().body, &ctx.f.fit(fp::t().body, &h.name, CONTENT_W - 24.0), MARGIN + 12.0, top + 6.0, b.ink_1);
        let mut line = format!("{} · {} · {}", h.status, h.category, model::fmt_bytes(h.size_bytes));
        if !h.fail_message.is_empty() {
            line.push_str(&format!(" · Failed: {}", h.fail_message));
        }
        ctx.f.label(ctx.cv, fp::t().caption, &ctx.f.fit(fp::t().caption, &line, CONTENT_W - 24.0), MARGIN + 12.0, top + 30.0, if h.fail_message.is_empty() { b.ink_2 } else { g.fault });
    }
    ctx.gap(6.0);
    ctx.line(skin::CARD_HEAD, "NZBGet history", g.ink_1);
    if app.dl.nzb_hist.is_empty() {
        ctx.line(fp::t().caption, "No NZBGet history.", g.ink_3);
    }
    for h in &app.dl.nzb_hist {
        let top = ctx.y;
        ctx.card(56.0);
        ctx.f.label(ctx.cv, fp::t().body, &ctx.f.fit(fp::t().body, &h.name, CONTENT_W - 24.0), MARGIN + 12.0, top + 6.0, b.ink_1);
        let failed = h.status.to_ascii_uppercase().starts_with("FAILURE");
        let line = format!("{} · {} · {}", h.detail, h.category, model::fmt_bytes(h.file_size_bytes));
        ctx.f.label(ctx.cv, fp::t().caption, &ctx.f.fit(fp::t().caption, &line, CONTENT_W - 24.0), MARGIN + 12.0, top + 30.0, if failed { g.fault } else { b.ink_2 });
    }
}

fn draw_add_nzb(ctx: &mut Ctx, app: &mut App) {
    let g = skin::g();
    ctx.fit_line(fp::t().caption, "Add an NZB by its URL to one download client.", g.ink_2);
    let url = if app.editing == Some(Field::AddUrl) { app.edit_buf.clone() } else { app.add_url.clone() };
    ctx.field("NZB URL", &url, false, Action::FieldTap(Field::AddUrl));
    if app.editing.is_some() {
        ctx.wide_btn("Done typing", true, Action::DoneTyping);
    }
    ctx.wide_btn(&format!("Send to: {} (tap to change)", app.add_client.name()), false, Action::AddClientCycle);
    if app.add_cats.is_empty() {
        let cat = if app.editing == Some(Field::AddCategory) { app.edit_buf.clone() } else { app.add_category.clone() };
        ctx.field("Category (optional)", &cat, false, Action::FieldTap(Field::AddCategory));
    } else {
        ctx.wide_btn(&format!("Category: {} (tap to change)", if app.add_category.is_empty() { "none" } else { &app.add_category }), false, Action::AddCategoryCycle);
    }
    ctx.wide_btn("Add NZB", true, Action::AddNzbSubmit);
}

// ------------------------------------------------------------------ *arr

#[allow(dead_code)] // the pre-R5 library nav row, retired by the chrome diet
fn arr_nav(ctx: &mut Ctx, kind: ArrKind) {
    let (lib, wanted, queue, add) = match kind {
        ArrKind::Sonarr => (Screen::Tv, Screen::TvWanted, Screen::TvQueue, Some(Screen::TvAdd)),
        ArrKind::Radarr => (Screen::Movies, Screen::MovieWanted, Screen::MovieQueue, Some(Screen::MovieAdd)),
        ArrKind::Lidarr => (Screen::Music, Screen::MusicWanted, Screen::MusicQueue, Some(Screen::MusicAdd)),
    };
    let _ = lib;
    match add {
        Some(a) => {
            ctx.btn_pair(("Wanted / Missing", Action::Go(wanted)), ("Queue", Action::Go(queue)));
            ctx.wide_btn(match kind { ArrKind::Sonarr => "Add series", ArrKind::Radarr => "Add movie", ArrKind::Lidarr => "Add artist" }, false, Action::Go(a));
        }
        None => {
            ctx.btn_pair(("Wanted / Missing", Action::Go(wanted)), ("Queue", Action::Go(queue)));
        }
    }
}

fn draw_arr_library(ctx: &mut Ctx, app: &mut App, kind: ArrKind) {
    let g = skin::g();
    let b = skin::b();
    // R5 chrome diet (NZB360 reference flow): no Refresh strip, no
    // Wanted/Queue/Add button stack. The screen opens on the search
    // pill; refresh is the round button in the search row (and data
    // reloads on every entry anyway); Add is the bar's centre button;
    // Missing is the filter tab itself; Queue is one compact pill on
    // the filter row, count named on it.
    let d = app.arr_data(kind);
    if let Some(e) = &d.status_err {
        ctx.fit_line(fp::t().body, &format!("{} is Down — {e}", kind.name()), g.fault);
        return;
    }
    if let Some(e) = &d.lib_err {
        ctx.fit_line(fp::t().body, &format!("{} library could not be read: {e}", kind.name()), g.fault);
        return;
    }
    // Search pill (NZB360 reference) — opens this service's Add/lookup flow.
    {
        let y = ctx.y;
        let r = fp::bounds(MARGIN, y, CONTENT_W - 46.0, 36.0);
        if ctx.visible(36.0) {
            ctx.cv.round_rect_alpha(r, 18.0 * fp::SCALE, b.key_well, 1.0);
            draw_icon(ctx.cv, "search", MARGIN + 10.0, y + 6.0, 24.0, b.ink_3);
            ctx.f.label(ctx.cv, fp::t().body, "Search library\u{2026}", MARGIN + 42.0, y + 7.0, b.ink_3);
        }
        let dest = match kind { ArrKind::Sonarr => Screen::TvAdd, ArrKind::Radarr => Screen::MovieAdd, ArrKind::Lidarr => Screen::MusicWanted };
        ctx.push_hit(r, Action::Go(dest));
        // Round Refresh button closing the search row — the in-place
        // refresh the removed strip used to carry.
        let rr = fp::bounds(MARGIN + CONTENT_W - 36.0, y, 36.0, 36.0);
        if ctx.visible(36.0) {
            ctx.cv.round_rect_alpha(rr, 18.0 * fp::SCALE, b.key_well, 1.0);
            draw_icon(ctx.cv, "refresh", MARGIN + CONTENT_W - 30.0, y + 6.0, 24.0, b.ink_2);
        }
        ctx.push_hit(rr, Action::Refresh);
        ctx.y += 46.0;
    }
    if d.library.is_empty() {
        ctx.line(fp::t().body, "The library is empty.", g.ink_2);
        return;
    }
    // Filter tabs + sort chip + Filters chip + grid/list toggle.
    {
        let ki = kind_idx(kind);
        let filt = app.lib_filter[ki]; let recent = app.lib_recent[ki];
        let miss_lab = if d.missing_total > 0 { format!("Missing \u{b7} {}", d.missing_total) } else { "Missing".to_string() };
        let labels = ["All".to_string(), "Monitored".to_string(), miss_lab];
        let mut cx = MARGIN;
        let cy = ctx.y;
        for (fi, lab) in labels.iter().enumerate() {
            let w = ctx.f.width(fp::t().caption, lab) + 16.0;
            let active = filt == fi as u8;
            chip(ctx, cx, cy, lab, if active { g.accent } else { g.recess }, if active { g.on_accent } else { b.ink_1 });
            ctx.push_hit(fp::bounds(cx, cy, w, 20.0), Action::LibFilter(kind, fi as u8));
            cx += w + 6.0;
        }
        // Queue for this service: one compact pill closing the filter
        // row, count named on it — the service Queue screen stays one
        // tap away; the combined queue lives on Downloads.
        let qlab = if d.queue_total > 0 { format!("Queue \u{b7} {}", d.queue_total) } else { "Queue".to_string() };
        let qw = ctx.f.width(fp::t().caption, &qlab) + 16.0;
        let qx = MARGIN + CONTENT_W - qw;
        chip(ctx, qx, cy, &qlab, g.recess, b.ink_1);
        ctx.push_hit(fp::bounds(qx, cy, qw, 20.0), Action::Go(match kind { ArrKind::Sonarr => Screen::TvQueue, ArrKind::Radarr => Screen::MovieQueue, ArrKind::Lidarr => Screen::MusicQueue }));
        ctx.y += 28.0;
        let cy = ctx.y;
        let sort_lab = if recent { "Newest \u{2193}" } else { "Title \u{2191}" };
        let w = ctx.f.width(fp::t().caption, sort_lab) + 16.0;
        chip(ctx, MARGIN, cy, sort_lab, g.recess, b.ink_1);
        ctx.push_hit(fp::bounds(MARGIN, cy, w, 20.0), Action::LibSort(kind));
        let fw = ctx.f.width(fp::t().caption, "Filters") + 16.0;
        chip(ctx, MARGIN + w + 6.0, cy, "Filters", g.accent_soft, b.ink_1);
        ctx.push_hit(fp::bounds(MARGIN + w + 6.0, cy, fw, 20.0), Action::LibFilter(kind, (filt + 1) % 3));
        let view_lab = if app.lib_list[ki] { "Grid" } else { "List" };
        let vw = ctx.f.width(fp::t().caption, view_lab) + 16.0;
        chip(ctx, MARGIN + CONTENT_W - vw, cy, view_lab, g.recess, b.ink_1);
        ctx.push_hit(fp::bounds(MARGIN + CONTENT_W - vw, cy, vw, 20.0), Action::LibViewToggle(kind));
        ctx.y += 28.0;
        ctx.line(fp::t().caption, &format!("Showing: {} \u{b7} Sorted by {}", labels[filt as usize], if recent { "Recently added" } else { "Title" }), g.ink_3);
    }
    let filt = app.lib_filter[kind_idx(kind)];
    if filt == 2 {
        // The Missing tab IS the Wanted/Missing list (NZB360
        // pattern): the actionable records with their Search +
        // Releases buttons, not a filtered poster grid.
        if let Some(e) = &d.missing_err {
            ctx.fit_line(fp::t().body, &format!("{} wanted list could not be read: {e}", kind.name()), g.fault);
            return;
        }
        if d.missing.is_empty() {
            empty_state(ctx, app, match kind { ArrKind::Sonarr => Tab::Tv, ArrKind::Radarr => Tab::Movies, ArrKind::Lidarr => Tab::Music }, "Nothing missing", "Everything wanted is already on disk.");
            return;
        }
        if kind == ArrKind::Sonarr {
            ctx.wide_btn("Search all missing episodes", false, Action::MissingSearch);
        }
        wanted_cards(ctx, app, kind);
        return;
    }
    let mut items: Vec<LibraryItem> = d.library.clone();
    {
        let ki = kind_idx(kind);
        match app.lib_filter[ki] { 1 => items.retain(|i| i.monitored), 2 => items.retain(|i| i.file_count == 0), _ => {} }
        if app.lib_recent[ki] { items.sort_by(|a, b| b.id.cmp(&a.id)); } else { items.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase())); }
        if items.is_empty() { empty_state(ctx, app, match kind { ArrKind::Sonarr => Tab::Tv, ArrKind::Radarr => Tab::Movies, ArrKind::Lidarr => Tab::Music }, "Nothing matches this filter", "Try All above — or add something new with the centre button."); return; }
    }
    let dest_of = |kind: ArrKind, id: i64| match kind { ArrKind::Sonarr => Screen::TvDetail(id), ArrKind::Radarr => Screen::MovieDetail(id), ArrKind::Lidarr => Screen::MusicDetail(id) };
    if app.lib_list[kind_idx(kind)] {
        // List view: thumb + title + year/rating + badge.
        for item in &items {
            let top = ctx.y;
            let r = ctx.card(66.0);
            if ctx.visible(66.0) {
                let thumb = fp::bounds(MARGIN + 8.0, top + 3.0, 40.0, 60.0);
                match app.art.peek(&art_key(kind, item.id, "poster")).cloned() {
                    Some(img) => image::blit(ctx.cv, &img, thumb),
                    None => {
                        ctx.cv.round_rect_alpha(thumb, 8.0 * fp::SCALE, title_color(&item.title), 1.0);
                        let initial = item.title.chars().next().unwrap_or('?').to_string();
                        ctx.f.label_mid(ctx.cv, fp::t().title, &initial, MARGIN + 8.0, MARGIN + 48.0, top + 18.0, 0xffff_ffff);
                    }
                }
                ctx.f.label(ctx.cv, fp::t().body, &ctx.f.fit(fp::t().body, &item.title, CONTENT_W - 150.0), MARGIN + 58.0, top + 8.0, b.ink_1);
                let year = item.year.map(|y| y.to_string()).unwrap_or_else(|| item.status.clone());
                ctx.f.label(ctx.cv, fp::t().caption, &year, MARGIN + 58.0, top + 32.0, b.ink_2);
                let yw = ctx.f.width(fp::t().caption, &year);
                if let Some(r) = item.rating {
                    ctx.f.label(ctx.cv, fp::t().caption, &format!("\u{b7} \u{2605} {:.1}", r), MARGIN + 62.0 + yw, top + 32.0, g.caution);
                }
                if item.file_count > 0 { chip(ctx, MARGIN + CONTENT_W - 92.0, top + 8.0, &format!("\u{2193} {}", model::fmt_bytes(item.size_bytes)), g.active, g.on_active); }
                else { chip(ctx, MARGIN + CONTENT_W - 76.0, top + 8.0, "Missing", g.fault, g.on_fault); }
            }
            ctx.push_hit(r, Action::Go(dest_of(kind, item.id)));
        }
        return;
    }
    // 3-column poster grid (NZB360 reference).
    let tile_w = (CONTENT_W - 16.0) / 3.0;
    let poster_h = tile_w * 1.42;
    let row_h = poster_h + 40.0;
    for triple in items.chunks(3) {
        let top = ctx.y;
        for (col, item) in triple.iter().enumerate() {
            let x = MARGIN + col as f32 * (tile_w + 8.0);
            let r = fp::bounds(x, top, tile_w, row_h);
            if ctx.visible(row_h) {
                let poster_rect = fp::bounds(x, top, tile_w, poster_h);
                let pressed = ctx.pressed == Some(r);
                if !pressed { card_shadow(ctx.cv, x, top, tile_w, poster_h); }
                match app.art.peek(&art_key(kind, item.id, "poster")).cloned() {
                    Some(img) => image::blit(ctx.cv, &img, poster_rect),
                    None => {
                        ctx.cv.round_rect_alpha(poster_rect, 10.0 * fp::SCALE, title_color(&item.title), 1.0);
                        // Placeholder pulse: a slow, subtle sheen while
                        // the real poster is still in flight.
                        let ph = (app.boot.elapsed().as_secs_f32() * 1.4).sin() * 0.5 + 0.5;
                        ctx.cv.round_rect_alpha(poster_rect, 10.0 * fp::SCALE, 0xffff_ffff, 0.03 + 0.04 * ph);
                        let initial = item.title.chars().next().unwrap_or('?').to_string();
                        ctx.f.label_mid(ctx.cv, skin::DISPLAY_S, &initial, x, x + tile_w, top + poster_h / 2.0 - 16.0, 0xffff_ffff);
                    }
                }
                if pressed { ctx.cv.round_rect_alpha(poster_rect, 10.0 * fp::SCALE, 0xff00_0000, 0.30); }
                // Top-left badge: green size (with download glyph) or red Missing.
                if item.file_count > 0 { chip(ctx, x + 5.0, top + 5.0, &format!("\u{2193} {}", model::fmt_bytes(item.size_bytes)), g.active, g.on_active); }
                else { chip(ctx, x + 5.0, top + 5.0, "Missing", g.fault, g.on_fault); }
                // Title, then year + amber star rating.
                let title = ctx.f.fit(fp::t().caption, &item.title, tile_w - 4.0);
                ctx.f.label(ctx.cv, fp::t().caption, &title, x + 2.0, top + poster_h + 5.0, b.ink_1);
                let year = item.year.map(|y| y.to_string()).unwrap_or_else(|| item.status.clone());
                ctx.f.label(ctx.cv, fp::t().caption, &year, x + 2.0, top + poster_h + 23.0, b.ink_2);
                let yw = ctx.f.width(fp::t().caption, &year);
                if let Some(r) = item.rating {
                    ctx.f.label(ctx.cv, fp::t().caption, &format!("\u{b7} \u{2605} {:.1}", r), x + 6.0 + yw, top + poster_h + 23.0, g.caution);
                }
            }
            // Overflow (top-right) opens the item sheet; registered first.
            if ctx.visible(row_h) {
                let or_ = fp::bounds(x + tile_w - 30.0, top + 26.0, 26.0, 26.0);
                ctx.cv.round_rect_alpha(or_, 13.0 * fp::SCALE, g.recess, 0.92);
                draw_icon(ctx.cv, "dots", x + tile_w - 29.0, top + 27.0, 24.0, b.ink_1);
                ctx.push_hit(or_, Action::OpenItemSheet(kind, item.id));
            }
            ctx.push_hit(r, Action::Go(dest_of(kind, item.id)));
        }
        ctx.y += row_h + 10.0;
    }
    let _ = g;
}

fn draw_arr_wanted(ctx: &mut Ctx, app: &mut App, kind: ArrKind) {
    let g = skin::g();
    let b = skin::b();
    if kind == ArrKind::Sonarr {
        ctx.wide_btn("Search all missing episodes", false, Action::MissingSearch);
    }
    let d = app.arr_data(kind);
    if let Some(e) = &d.missing_err {
        ctx.fit_line(fp::t().body, &format!("{} wanted list could not be read: {e}", kind.name()), g.fault);
        return;
    }
    if d.missing.is_empty() {
        empty_state(ctx, app, match kind { ArrKind::Sonarr => Tab::Tv, ArrKind::Radarr => Tab::Movies, ArrKind::Lidarr => Tab::Music }, "Nothing missing", "Everything wanted is already on disk.");
        return;
    }
    ctx.line(fp::t().caption, &format!("Showing {} of {} missing", d.missing.len(), d.missing_total), g.ink_3);
    wanted_cards(ctx, app, kind);
}

/// The Wanted/Missing record cards — head line, date line, and the
/// per-item Search + Releases (or Artist) buttons. Shared by the
/// Wanted screen and the library's Missing filter tab, which render
/// the same list in the same style.
fn wanted_cards(ctx: &mut Ctx, app: &mut App, kind: ArrKind) {
    let b = skin::b();
    let d = app.arr_data(kind);
    let items: Vec<MissingItem> = d.missing.clone();
    for m in &items {
        let top = ctx.y;
        let h = match kind {
            ArrKind::Sonarr | ArrKind::Radarr => 84.0,
            ArrKind::Lidarr => 84.0,
        };
        ctx.card(h);
        let head = if m.owner_title.is_empty() { m.title.clone() } else { format!("{} — {}", m.owner_title, m.detail) };
        ctx.f.label(ctx.cv, fp::t().body, &ctx.f.fit(fp::t().body, &head, CONTENT_W - 24.0), MARGIN + 12.0, top + 6.0, b.ink_1);
        let sub = format!("{} · {}", m.title, if m.air_date.is_empty() { "no date".to_string() } else { model::day_key(&m.air_date) });
        ctx.f.label(ctx.cv, fp::t().caption, &ctx.f.fit(fp::t().caption, &sub, CONTENT_W - 24.0), MARGIN + 12.0, top + 30.0, b.ink_2);
        let by = top + 50.0;
        let bw = (CONTENT_W - 24.0 - 4.0) / 2.0;
        match kind {
            ArrKind::Sonarr => {
                ctx.btn(MARGIN + 12.0, by, bw, 30.0, "Search", false, false, Action::EpisodeSearch(m.id));
                ctx.btn(MARGIN + 12.0 + bw + 4.0, by, bw, 30.0, "Releases", false, false, Action::Go(Screen::TvReleases(m.id, format!("{} {}", m.owner_title, m.detail))));
            }
            ArrKind::Radarr => {
                ctx.btn(MARGIN + 12.0, by, bw, 30.0, "Search", false, false, Action::MovieSearch(m.owner_id));
                ctx.btn(MARGIN + 12.0 + bw + 4.0, by, bw, 30.0, "Releases", false, false, Action::Go(Screen::MovieReleases(m.owner_id, m.title.clone())));
            }
            ArrKind::Lidarr => {
                // For Lidarr a wanted/missing record IS an album.
                ctx.btn(MARGIN + 12.0, by, bw, 30.0, "Search album", false, false, Action::AlbumSearch(m.id));
                ctx.btn(MARGIN + 12.0 + bw + 4.0, by, bw, 30.0, "Artist", false, false, Action::Go(Screen::MusicDetail(m.owner_id)));
            }
        }
    }
}

fn draw_arr_queue(ctx: &mut Ctx, app: &mut App, kind: ArrKind) {
    let g = skin::g();
    let b = skin::b();
    let d = app.arr_data(kind);
    if let Some(e) = &d.queue_err {
        ctx.fit_line(fp::t().body, &format!("{} queue could not be read: {e}", kind.name()), g.fault);
        return;
    }
    if d.queue.is_empty() {
        ctx.line(fp::t().body, &format!("The {} queue is empty.", kind.name()), g.ink_2);
        return;
    }
    ctx.line(fp::t().caption, &format!("Showing {} of {} in queue", d.queue.len(), d.queue_total), g.ink_3);
    let items: Vec<ArrQueueItem> = d.queue.clone();
    for q in &items {
        let top = ctx.y;
        ctx.card(64.0);
        ctx.f.label(ctx.cv, fp::t().body, &ctx.f.fit(fp::t().body, &q.title, CONTENT_W - 24.0), MARGIN + 12.0, top + 6.0, b.ink_1);
        let line = format!("{} · {} · {} left · via {}", q.status, model::fmt_pct(q.progress_pct), model::fmt_bytes(q.size_left_bytes), if q.download_client.is_empty() { "unknown client" } else { &q.download_client });
        ctx.f.label(ctx.cv, fp::t().caption, &ctx.f.fit(fp::t().caption, &line, CONTENT_W - 24.0), MARGIN + 12.0, top + 32.0, b.ink_2);
    }
}

fn draw_series_detail(ctx: &mut Ctx, app: &mut App, id: i64) {
    let g = skin::g();
    let b = skin::b();
    let item = app.sonarr.library.iter().find(|i| i.id == id).cloned();
    let Some(item) = item else {
        ctx.line(fp::t().body, "This series is no longer in the library.", g.fault);
        return;
    };
    draw_hero(ctx, app, ArrKind::Sonarr, &item);
    segmented(ctx, app.series_seg_x.value, ("Overview", Action::SegSeries(false)), ("Episodes", Action::SegSeries(true)), app.series_episodes_seg);
    if !app.series_episodes_seg {
    ctx.line(fp::t().body, &format!("{} of {} episodes have files", item.file_count, item.extra_count), g.ink_2);
    ctx.line(fp::t().caption, &format!("{} on disk · {}", model::fmt_bytes(item.size_bytes), item.path), g.ink_3);
    ctx.btn_pair(
        (if item.monitored { "Stop monitoring" } else { "Monitor" }, Action::ToggleMonitored(ArrKind::Sonarr, id, !item.monitored)),
        ("Search series", Action::SeriesSearch(id)),
    );
    ctx.line(fp::t().caption, "Switch to Episodes for the season list.", g.ink_3);
    return;
    }
    if let Some(e) = &app.episodes_err {
        ctx.fit_line(fp::t().body, &format!("Episodes could not be read: {e}"), g.fault);
        return;
    }
    let groups = model::episode_groups(&app.episodes);
    if groups.is_empty() {
        ctx.line(fp::t().body, "Sonarr lists no episodes for this series.", g.ink_2);
    }
    for (season, eps) in &groups {
        let have = eps.iter().filter(|e| e.has_file).count();
        ctx.gap(4.0);
        let top = ctx.y;
        ctx.line(skin::CARD_HEAD, &format!("Season {season} — {have}/{} files", eps.len()), g.ink_1);
        ctx.btn(MARGIN + CONTENT_W - 110.0, top - 2.0, 110.0, 30.0, "Search season", false, false, Action::SeasonSearch(id, *season));
        for ep in eps {
            let top = ctx.y;
            ctx.card(74.0);
            ctx.f.label(ctx.cv, fp::t().body, &ctx.f.fit(fp::t().body, &model::episode_line(ep), CONTENT_W - 24.0), MARGIN + 12.0, top + 6.0, b.ink_1);
            let by = top + 40.0;
            let bw = (CONTENT_W - 24.0 - 4.0) / 2.0;
            ctx.btn(MARGIN + 12.0, by, bw, 30.0, "Search", false, false, Action::EpisodeSearch(ep.id));
            ctx.btn(MARGIN + 12.0 + bw + 4.0, by, bw, 30.0, "Releases", false, false, Action::Go(Screen::TvReleases(ep.id, model::episode_line(ep))));
        }
    }
}

fn draw_movie_detail(ctx: &mut Ctx, app: &mut App, id: i64) {
    let g = skin::g();
    let item = app.radarr.library.iter().find(|i| i.id == id).cloned();
    let Some(item) = item else {
        ctx.line(fp::t().body, "This movie is no longer in the library.", g.fault);
        return;
    };
    draw_hero(ctx, app, ArrKind::Radarr, &item);
    ctx.line(fp::t().body, if item.file_count > 0 { "Has file" } else { "No file yet" }, g.ink_2);
    if let Some(name) = &item.file_quality_name {
        ctx.line(fp::t().body, &format!("File quality: {name}"), g.ink_2);
    }
    if let Some(score) = item.custom_format_score {
        ctx.line(fp::t().body, &format!("Custom format score {score}"), g.ink_2);
    }
    ctx.line(fp::t().body, &format!("File size: {}", model::fmt_bytes(item.size_bytes)), g.ink_2);
    ctx.line(fp::t().caption, &format!("Status: {} · Quality profile {}", item.status, item.quality_profile_id), g.ink_3);
    ctx.line(fp::t().caption, &item.path, g.ink_3);
    ctx.btn_pair(
        (if item.monitored { "Stop monitoring" } else { "Monitor" }, Action::ToggleMonitored(ArrKind::Radarr, id, !item.monitored)),
        ("Search movie", Action::MovieSearch(id)),
    );
    ctx.wide_btn("Interactive search — releases", false, Action::Go(Screen::MovieReleases(id, item.title.clone())));
}

fn draw_artist_detail(ctx: &mut Ctx, app: &mut App, id: i64) {
    let g = skin::g();
    let b = skin::b();
    let item = app.lidarr.library.iter().find(|i| i.id == id).cloned();
    let Some(item) = item else {
        ctx.line(fp::t().body, "This artist is no longer in the library.", g.fault);
        return;
    };
    draw_hero(ctx, app, ArrKind::Lidarr, &item);
    ctx.line(fp::t().body, &format!("{} albums · {} tracks", item.extra_count, item.file_count), g.ink_2);
    ctx.line(fp::t().caption, &format!("{} on disk · {}", model::fmt_bytes(item.size_bytes), item.path), g.ink_3);
    ctx.wide_btn("Search artist (all albums)", false, Action::ArtistSearch(id));
    // The FULL album catalogue for this artist (Lidarr /album?artistId=),
    // each album with its file state in words and its own AlbumSearch.
    ctx.gap(4.0);
    ctx.line(skin::CARD_HEAD, "All albums", g.ink_1);
    if let Some(e) = &app.lidarr.albums_err {
        ctx.fit_line(fp::t().body, &format!("Albums could not be read: {e}"), g.fault);
    } else if app.lidarr.albums.is_empty() {
        ctx.line(fp::t().body, "Lidarr lists no albums for this artist.", g.ink_2);
    }
    let all_albums: Vec<Album> = app.lidarr.albums.clone();
    for a in &all_albums {
        let top = ctx.y;
        ctx.card(74.0);
        ctx.f.label(ctx.cv, fp::t().body, &ctx.f.fit(fp::t().body, &model::album_line(a), CONTENT_W - 24.0), MARGIN + 12.0, top + 6.0, b.ink_1);
        ctx.btn(MARGIN + 12.0, top + 44.0, 110.0, 26.0, "Search album", false, false, Action::AlbumSearch(a.id));
    }
    // This artist's wanted/missing albums, each with its own search.
    let albums: Vec<MissingItem> = app.lidarr.missing.iter().filter(|m| m.owner_id == id).cloned().collect();
    ctx.gap(4.0);
    ctx.line(skin::CARD_HEAD, "Missing albums", g.ink_1);
    if albums.is_empty() {
        ctx.line(fp::t().body, "No missing albums for this artist in the first page of Wanted.", g.ink_2);
    }
    for m in &albums {
        let top = ctx.y;
        ctx.card(74.0);
        ctx.f.label(ctx.cv, fp::t().body, &ctx.f.fit(fp::t().body, &m.title, CONTENT_W - 24.0), MARGIN + 12.0, top + 6.0, b.ink_1);
        ctx.f.label(ctx.cv, fp::t().caption, &format!("Released {}", model::day_key(&m.air_date)), MARGIN + 12.0, top + 28.0, b.ink_2);
        ctx.btn(MARGIN + 12.0, top + 44.0, 110.0, 26.0, "Search album", false, false, Action::AlbumSearch(m.id));
    }
}

fn draw_releases(ctx: &mut Ctx, app: &mut App) {
    let g = skin::g();
    let b = skin::b();
    // Sheet over a dimmed backdrop (the detail screen's art colours show as palette).
    if ctx.visible(600.0) {
        ctx.cv.round_rect_alpha(fp::bounds(0.0, ctx.y - 6.0, W, 700.0), 0.0, 0xff00_0000, 0.45);
        ctx.cv.round_rect_alpha(fp::bounds(0.0, ctx.y + 8.0, W, 700.0), 22.0 * fp::SCALE, b.key, 1.0);
    }
    ctx.y += 18.0;
    // Header: X + Releases (N) + Best Match pill.
    {
        let y = ctx.y;
        let xr = fp::bounds(MARGIN, y, 30.0, 30.0);
        ctx.cv.round_rect_alpha(xr, 15.0 * fp::SCALE, b.key_well, 1.0);
        draw_icon(ctx.cv, "x", MARGIN + 4.0, y + 4.0, 22.0, b.ink_1);
        ctx.push_hit(xr, Action::Back);
        ctx.f.label(ctx.cv, skin::CARD_HEAD, &format!("Releases ({})", app.releases.len()), MARGIN + 40.0, y + 4.0, b.ink_1);
        let lab = "Best Match \u{2193}";
        let w = ctx.f.width(fp::t().caption, lab) + 18.0;
        chip(ctx, MARGIN + CONTENT_W - w, y + 3.0, lab, g.accent_soft, b.ink_1);
        ctx.y += 40.0;
    }
    // Search field inside the sheet (visual; the search already ran on open).
    {
        let y = ctx.y;
        let r = fp::bounds(MARGIN, y, CONTENT_W, 34.0);
        if ctx.visible(34.0) {
            ctx.cv.round_rect_alpha(r, 17.0 * fp::SCALE, b.key_well, 1.0);
            draw_icon(ctx.cv, "search", MARGIN + 9.0, y + 5.0, 24.0, b.ink_3);
            ctx.f.label(ctx.cv, fp::t().body, "Search releases", MARGIN + 40.0, y + 6.0, b.ink_3);
        }
        ctx.y += 44.0;
    }
    ctx.fit_line(fp::t().body, &app.releases_label.clone(), g.ink_1);
    if let Some(e) = &app.releases_err {
        ctx.fit_line(fp::t().body, &format!("Release search failed: {e}"), g.fault);
        return;
    }
    if app.releases.is_empty() {
        ctx.line(fp::t().body, "No releases found.", g.ink_2);
        return;
    }
    let releases: Vec<Release> = app.releases.clone();
    for (i, r) in releases.iter().enumerate() {
        let expanded = app.rel_expanded == Some(i) || (i == 0 && app.rel_expanded.is_none());
        let grabbed = app.grabbed_idx == Some(i);
        let extra = if r.rejected { 26.0 + 18.0 * r.rejections.len() as f32 } else if expanded { 62.0 } else { 0.0 };
        let top = ctx.y;
        ctx.card(76.0 + extra);
        let name_ink = if i == 0 && !r.rejected { g.active } else { b.ink_1 };
        ctx.f.label(ctx.cv, fp::t().body, &ctx.f.fit(fp::t().body, &r.title, CONTENT_W - 24.0), MARGIN + 12.0, top + 6.0, name_ink);
        // amber quality badge + size · age · indexer (amber)
        let q = if r.quality.is_empty() { "Unknown" } else { r.quality.as_str() };
        let qw = chip(ctx, MARGIN + 12.0, top + 32.0, q, g.caution, g.on_caution);
        let meta = format!("{} \u{b7} {}", model::fmt_bytes(r.size_bytes), model::age_words(r.age_hours));
        ctx.f.label(ctx.cv, fp::t().caption, &meta, MARGIN + 12.0 + qw + 6.0, top + 34.0, b.ink_2);
        let iw = ctx.f.width(fp::t().caption, &r.indexer);
        ctx.f.label(ctx.cv, fp::t().caption, &r.indexer, MARGIN + CONTENT_W - 12.0 - iw, top + 34.0, g.caution);
        ctx.f.label(ctx.cv, fp::t().caption, if expanded { "\u{2303}" } else { "\u{2304}" }, MARGIN + CONTENT_W - 30.0, top + 6.0, b.ink_3);
        if r.rejected {
            ctx.f.label(ctx.cv, fp::t().caption, "Rejected by the service:", MARGIN + 12.0, top + 56.0, g.fault);
            for (j, reason) in r.rejections.iter().enumerate() {
                ctx.f.label(ctx.cv, fp::t().caption, &ctx.f.fit(fp::t().caption, &format!("\u{b7} {reason}"), CONTENT_W - 36.0), MARGIN + 12.0, top + 74.0 + j as f32 * 18.0, g.fault);
            }
        } else if expanded {
            // Custom Formats chips parsed from the release title + Grab.
            let tokens = ["DDP5.1", "DDP", "EAC3", "HEVC", "H.265", "x265", "WEB-DL", "WEBDL", "BluRay", "HDR", "DV", "AAC"];
            let mut cx = MARGIN + 12.0;
            let cy = top + 76.0;
            ctx.f.label(ctx.cv, fp::t().caption, "Custom Formats", MARGIN + 12.0, top + 58.0, b.ink_3);
            let mut shown = 0;
            for t in tokens { if r.title.contains(t) && shown < 3 { let w = chip(ctx, cx, cy, t, g.recess, g.caution); cx += w + 6.0; shown += 1; } }
            if shown == 0 { chip(ctx, cx, cy, "None named", g.recess, b.ink_2); }
            let gy = top + 104.0;
            let gr = fp::bounds(MARGIN + 12.0, gy, CONTENT_W - 24.0, 30.0);
            if ctx.visible(76.0 + extra) {
                ctx.cv.round_rect_alpha(gr, 10.0 * fp::SCALE, if grabbed { g.active_pressed } else { g.active }, 1.0);
                ctx.f.label_mid(ctx.cv, fp::t().label, if grabbed { "Grabbed \u{2713}" } else { "Grab" }, MARGIN + 12.0, MARGIN + CONTENT_W - 12.0, gy + 5.0, g.on_active);
            }
            ctx.push_hit(gr, Action::ReleaseGrab(i));
        }
        // Row tap toggles expansion (registered after Grab so Grab wins on its rect).
        let rr = fp::bounds(MARGIN, top, CONTENT_W, 52.0);
        ctx.push_hit(rr, Action::RelExpand(i));
    }
}

fn draw_add_item(ctx: &mut Ctx, app: &mut App, kind: ArrKind) {
    let g = skin::g();
    let b = skin::b();
    let noun = match kind { ArrKind::Sonarr => "series", ArrKind::Radarr => "movie", ArrKind::Lidarr => "artist" };
    let term = if app.editing == Some(Field::LookupTerm) { app.edit_buf.clone() } else { app.add.term.clone() };
    ctx.field(&format!("Title to look up"), &term, false, Action::FieldTap(Field::LookupTerm));
    if app.editing.is_some() {
        ctx.wide_btn("Look up", true, Action::DoneTyping);
    } else {
        ctx.wide_btn("Look up", true, Action::LookupSubmit(kind));
    }
    if let Some(e) = &app.add.err {
        ctx.fit_line(fp::t().body, e, g.fault);
    }
    if app.add.picked.is_none() {
        let results: Vec<LookupItem> = app.add.results.clone();
        for (i, item) in results.iter().enumerate() {
            let top = ctx.y;
            let r = ctx.card(52.0);
            let label = match item.year {
                Some(y) => format!("{} ({y})", item.title),
                None => item.title.clone(),
            };
            ctx.f.label(ctx.cv, fp::t().body, &ctx.f.fit(fp::t().body, &label, CONTENT_W - 24.0), MARGIN + 12.0, top + 14.0, b.ink_1);
            ctx.push_hit(r, Action::LookupPick(i));
        }
        if app.add.searched && app.add.results.is_empty() && app.add.err.is_none() {
            ctx.line(fp::t().body, &format!("No matches. Try another title."), g.ink_2);
        }
        return;
    }
    let idx = app.add.picked.unwrap();
    let item = app.add.results.get(idx).cloned();
    if let Some(item) = item {
        ctx.line(skin::CARD_HEAD, &item.title, g.ink_1);
    }
    if app.add.roots.is_empty() {
        ctx.line(fp::t().body, &format!("{} reported no root folders — cannot add.", kind.name()), g.fault);
        return;
    }
    if app.add.profiles.is_empty() {
        ctx.line(fp::t().body, &format!("{} reported no quality profiles — cannot add.", kind.name()), g.fault);
        return;
    }
    let root = app.add.roots[app.add.root_idx.min(app.add.roots.len() - 1)].path.clone();
    let prof = app.add.profiles[app.add.prof_idx.min(app.add.profiles.len() - 1)].name.clone();
    ctx.wide_btn(&format!("Root folder: {root}"), false, Action::RootCycle);
    ctx.wide_btn(&format!("Quality profile: {prof}"), false, Action::ProfileCycle);
    ctx.wide_btn(if app.add.monitored { "Monitored: Yes (tap to change)" } else { "Monitored: No (tap to change)" }, false, Action::AddMonitoredToggle);
    ctx.wide_btn(&format!("Add this {noun}"), true, Action::AddSubmit(kind));
}

// --------------------------------------------------------------- calendar

fn days_from_civil_local(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + d as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe as i64 - 719468
}

/// "3:00 PM" from an ISO datetime's time part; None for date-only or
/// midnight values (a midnight stamp is a date, not a time of day).
fn time_of_day(iso: &str) -> Option<String> {
    let t = iso.get(11..16)?;
    if t == "00:00" { return None; }
    let (h, m) = t.split_once(':')?;
    let h: u32 = h.parse().ok()?;
    let (h12, ap) = match h { 0 => (12, "AM"), 1..=11 => (h, "AM"), 12 => (12, "PM"), _ => (h - 12, "PM") };
    Some(format!("{h12}:{m} {ap}"))
}

fn draw_calendar(ctx: &mut Ctx, app: &mut App) {
    let g = skin::g();
    let b = skin::b();
    ctx.y += 8.0; // air under the top slab before the month header
    // No refresh furniture: data reloads on entry + Home centre Refresh.
    for e in &app.cal_errs { ctx.fit_line(fp::t().caption, e, g.fault); }
    let today_unix = violet::time::now_utc();
    let today_days = today_unix.div_euclid(86_400);
    let (ty, tm, td) = civil_from_days(today_days);
    let today_key = format!("{:04}-{:02}-{:02}", ty, tm, td);
    let sel_key = if app.cal_sel.is_empty() { today_key.clone() } else { app.cal_sel.clone() };
    // Header: month + Today pill.
    const MONTH_NAMES: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
    {
        let y = ctx.y;
        ctx.f.label(ctx.cv, skin::CARD_HEAD, &format!("{} {}", MONTH_NAMES[(tm - 1) as usize], ty), MARGIN, y, b.ink_1);
        let tw = ctx.f.width(fp::t().caption, "Today") + 20.0;
        let tr = fp::bounds(MARGIN + CONTENT_W - tw, y - 2.0, tw, 24.0);
        ctx.cv.round_rect_alpha(tr, 12.0 * fp::SCALE, g.active, 1.0);
        ctx.f.label_mid(ctx.cv, fp::t().caption, "Today", MARGIN + CONTENT_W - tw, MARGIN + CONTENT_W, y + 2.0, g.on_active);
        ctx.push_hit(tr, Action::CalToday);
        ctx.y += 30.0;
    }
    // Weekday header.
    {
        let cw = CONTENT_W / 7.0;
        for (i, wd) in ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"].iter().enumerate() {
            ctx.f.label_mid(ctx.cv, fp::t().caption, wd, MARGIN + i as f32 * cw, MARGIN + (i + 1) as f32 * cw, ctx.y, b.ink_3);
        }
        ctx.y += 20.0;
    }
    // Month grid with service dots.
    {
        let cw = CONTENT_W / 7.0;
        let ch = 40.0;
        let first = days_from_civil_local(ty, tm, 1);
        let col0 = ((first + 3).rem_euclid(7)) as usize; // Monday = 0
        let dim = days_in_month(ty, tm);
        let grid_y = ctx.y;
        let rows = (col0 + dim as usize + 6) / 7;
        for day in 1..=dim {
            let idx = col0 + (day - 1) as usize;
            let (row, col) = (idx / 7, idx % 7);
            let x = MARGIN + col as f32 * cw;
            let y = grid_y + row as f32 * ch;
            let key = format!("{:04}-{:02}-{:02}", ty, tm, day);
            let is_today = key == today_key;
            let is_sel = key == sel_key;
            let cell = fp::bounds(x + 2.0, y + 2.0, cw - 4.0, ch - 4.0);
            if is_today {
                ctx.cv.round_rect_alpha(cell, 8.0 * fp::SCALE, g.active, 1.0);
            } else if is_sel {
                ctx.cv.round_rect_alpha(cell, 8.0 * fp::SCALE, g.accent, 1.0);
                ctx.cv.round_rect_alpha(fp::bounds(x + 3.5, y + 3.5, cw - 7.0, ch - 7.0), 7.0 * fp::SCALE, b.key, 1.0);
            } else {
                ctx.cv.round_rect_alpha(cell, 8.0 * fp::SCALE, b.key_well, 0.65);
            }
            ctx.f.label_mid(ctx.cv, fp::t().caption, &day.to_string(), x, x + cw, y + 4.0, if is_today { g.on_active } else { b.ink_1 });
            // service dots for this date
            let mut srcs: Vec<ServiceKind> = Vec::new();
            for e in &app.cal { if model::day_key(&e.entry.date) == key && !srcs.contains(&e.source) { srcs.push(e.source); } }
            for (i, src) in srcs.iter().enumerate() {
                let colr = match src { ServiceKind::Sonarr => 0xff3b82f6, ServiceKind::Radarr => 0xffffb340, ServiceKind::Lidarr => 0xff35c759, _ => g.accent };
                ctx.cv.circle((x + cw / 2.0 + (i as f32 - (srcs.len() as f32 - 1.0) / 2.0) * 8.0) * fp::SCALE, (y + ch - 8.0) * fp::SCALE, 2.2 * fp::SCALE, colr as Color);
            }
            ctx.push_hit(cell, Action::CalSelect(key));
        }
        ctx.y = grid_y + rows as f32 * ch + 10.0;
    }
    // Selected day's event cards.
    let day_entries: Vec<CombinedCalendarEntry> = app.cal.iter().filter(|e| model::day_key(&e.entry.date) == sel_key).cloned().collect();
    ctx.line(skin::CARD_HEAD, &model::day_label(&sel_key, today_unix), g.ink_1);
    if day_entries.is_empty() {
        ctx.line(fp::t().body, "Nothing on this day in the next 7 days of data.", g.ink_2);
    }
    let count = day_entries.len();
    for e in &day_entries {
        let top = ctx.y;
        let card_r = ctx.card(64.0);
        let bar_col = match e.source { ServiceKind::Sonarr => 0xff3b82f6, ServiceKind::Radarr => 0xffffb340, ServiceKind::Lidarr => 0xff35c759, _ => g.accent };
        if ctx.visible(64.0) {
            // Reference wash: the whole card carries a tint of the
            // service colour (the NZB360 calendar's tinted day cards),
            // with the solid colour bar at its left edge.
            ctx.cv.round_rect_alpha(card_r, 14.0 * fp::SCALE, bar_col as Color, 0.13);
            ctx.cv.round_rect_alpha(fp::bounds(MARGIN + 6.0, top + 8.0, 4.0, 48.0), 2.0 * fp::SCALE, bar_col as Color, 1.0);
            // mini poster thumb: matched library item's poster, else palette tile
            let (kind_of, owner) = match e.source { ServiceKind::Sonarr => (ArrKind::Sonarr, e.entry.owner_title.clone()), ServiceKind::Radarr => (ArrKind::Radarr, e.entry.title.clone()), _ => (ArrKind::Lidarr, e.entry.owner_title.clone()) };
            let item = app.arr_data(kind_of).library.iter().find(|i| i.title == owner || i.title == e.entry.title).cloned();
            let thumb = fp::bounds(MARGIN + 16.0, top + 7.0, 34.0, 50.0);
            match item.as_ref().and_then(|it| app.art.peek(&art_key(kind_of, it.id, "poster")).cloned()) {
                Some(img) => image::blit(ctx.cv, &img, thumb),
                None => {
                    let t = item.as_ref().map(|i| i.title.clone()).unwrap_or_else(|| e.entry.title.clone());
                    ctx.cv.round_rect_alpha(thumb, 6.0 * fp::SCALE, title_color(&t), 1.0);
                    let initial = t.chars().next().unwrap_or('?').to_string();
                    ctx.f.label_mid(ctx.cv, fp::t().body, &initial, MARGIN + 16.0, MARGIN + 50.0, top + 20.0, 0xffff_ffff);
                }
            }
            let title = if e.entry.owner_title.is_empty() || e.entry.owner_title == e.entry.title { e.entry.title.clone() } else { e.entry.owner_title.clone() };
            ctx.f.label(ctx.cv, fp::t().body, &ctx.f.fit(fp::t().body, &title, CONTENT_W - 120.0), MARGIN + 58.0, top + 6.0, b.ink_1);
            let (ev_line, ev_col) = match e.source {
                ServiceKind::Sonarr => (format!("New Episode \u{b7} {}", e.entry.detail), 0xff6ea8ff),
                ServiceKind::Radarr => ("Digital Release".to_string(), g.caution),
                _ => (format!("New Album {}", e.entry.title), g.active),
            };
            ctx.f.label(ctx.cv, fp::t().caption, &ctx.f.fit(fp::t().caption, &ev_line, CONTENT_W - 120.0), MARGIN + 58.0, top + 28.0, ev_col as Color);
            let mut when = model::day_label(&e.entry.date, today_unix);
            if let Some(t) = time_of_day(&e.entry.date) { when = format!("{when} \u{b7} {t}"); }
            ctx.f.label(ctx.cv, fp::t().caption, &when, MARGIN + 58.0, top + 44.0, b.ink_2);
            // circular count badge
            let (bcx, bcy) = ((MARGIN + CONTENT_W - 26.0) * fp::SCALE, (top + 32.0) * fp::SCALE);
            ctx.cv.ring(bcx, bcy, 11.0 * fp::SCALE, 1.6 * fp::SCALE, bar_col as Color);
            ctx.f.label_mid(ctx.cv, fp::t().caption, &count.to_string(), MARGIN + CONTENT_W - 37.0, MARGIN + CONTENT_W - 15.0, top + 23.0, bar_col as Color);
        }
    }
    let _ = b;
}

// ------------------------------------------------------------ health/more

fn draw_more(ctx: &mut Ctx, app: &mut App) {
    let g = skin::g();
    let b = skin::b();
    // No Refresh furniture here either: the FAB re-tests all services.
    ctx.line(skin::CARD_HEAD, "Services — tap a row to expand it", g.ink_1);
    for kind in ServiceKind::all() {
        let (words, ink) = svc_word(app, kind);
        let up = app.svc.get(&kind).map(|st| st.up).unwrap_or(false);
        let expanded = app.health_sel == Some(kind);
        let top = ctx.y;
        let card_h = if expanded { 168.0 } else { 62.0 };
        let r = ctx.card(card_h);
        if ctx.visible(card_h) {
            // round service icon
            let (icx, icy) = ((MARGIN + 30.0) * fp::SCALE, (top + 31.0) * fp::SCALE);
            ctx.cv.circle(icx, icy, 15.0 * fp::SCALE, title_color(kind.name()));
            draw_service_glyph(ctx.cv, kind.name(), MARGIN + 19.0, top + 20.0, 22.0, 0xffff_ffff);
            ctx.f.label(ctx.cv, fp::t().body, kind.name(), MARGIN + 54.0, top + 8.0, b.ink_1);
            ctx.f.label(ctx.cv, fp::t().caption, &ctx.f.fit(fp::t().caption, &words, CONTENT_W - 130.0), MARGIN + 54.0, top + 32.0, ink);
            let word = model::up_word(up);
            let w = ctx.f.width(fp::t().caption, word) + 26.0;
            status_chip(ctx, MARGIN + CONTENT_W - 12.0 - w, top + 10.0, word, up);
            draw_icon(ctx.cv, if up { "play" } else { "x" }, MARGIN + CONTENT_W - 34.0, top + 34.0, 18.0, if up { g.active } else { g.fault });
        }
        ctx.push_hit(fp::bounds(MARGIN, top, CONTENT_W, 62.0), Action::HealthToggle(kind));
        let _ = r;
        if expanded {
            // chips row: Auto start / version / host:port (small accent label above value in the row below)
            let c = app.draft_of(kind);
            let ver = app.svc.get(&kind).map(|st| if st.version.is_empty() { "—".to_string() } else { st.version.clone() }).unwrap_or_else(|| "—".into());
            let cy = top + 66.0;
            let mut cx = MARGIN + 12.0;
            for lab in ["Auto start", &format!("v{ver}"), &format!("{}:{}", c.host, c.port)] {
                let w = ctx.f.width(fp::t().caption, lab) + 16.0;
                chip(ctx, cx, cy, lab, g.recess, b.ink_1);
                cx += w + 6.0;
            }
            // health warnings line
            let health: Vec<String> = match kind {
                ServiceKind::Sonarr => app.sonarr.health.iter().map(model::health_line).collect(),
                ServiceKind::Radarr => app.radarr.health.iter().map(model::health_line).collect(),
                ServiceKind::Lidarr => app.lidarr.health.iter().map(model::health_line).collect(),
                _ => Vec::new(),
            };
            let htxt = if health.is_empty() { "No health warnings".to_string() } else { health.join(" · ") };
            ctx.f.label(ctx.cv, fp::t().caption, &ctx.f.fit(fp::t().caption, &htxt, CONTENT_W - 24.0), MARGIN + 12.0, top + 92.0, if health.is_empty() { b.ink_2 } else { g.caution });
            // buttons: Logs (re-test probe reads the service log state) / Restart (re-test) / Stop
            let by = top + 118.0;
            let bw = (CONTENT_W - 24.0 - 12.0) / 4.0;
            ctx.btn(MARGIN + 12.0, by, bw, 34.0, "Logs", false, false, Action::Retest(kind));
            ctx.btn(MARGIN + 12.0 + bw + 4.0, by, bw, 34.0, "Restart", false, false, Action::Retest(kind));
            ctx.btn(MARGIN + 12.0 + 2.0 * (bw + 4.0), by, bw, 34.0, "Edit", false, false, Action::Go(Screen::SetupEdit(kind)));
            ctx.btn(MARGIN + 12.0 + 3.0 * (bw + 4.0), by, bw, 34.0, "Stop", false, true, Action::SvcStop(kind));
        }
    }
    ctx.gap(6.0);
    ctx.line(skin::CARD_HEAD, "Set up", g.ink_1);
    ctx.wide_btn("Open the setup wizard", false, Action::Go(Screen::Setup));
    ctx.line(fp::t().caption, "Downloads updates itself every 5 seconds while open.", g.ink_3);
    ctx.line(fp::t().caption, "Every other screen updates when opened,", g.ink_3);
    ctx.line(fp::t().caption, "or with its Refresh button.", g.ink_3);
    ctx.line(fp::t().caption, "360arr 1.1.0", g.ink_3);
}
