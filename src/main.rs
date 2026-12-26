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

use std::collections::HashMap;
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
const MARGIN: f32 = 16.0;
const CONTENT_W: f32 = W - 2.0 * MARGIN;
const HEAD_H: f32 = 88.0; // header (Home/Back + title) bottom edge
const TAB_H: f32 = 52.0; // bottom tab bar height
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
            Screen::Music | Screen::MusicDetail(_) | Screen::MusicWanted | Screen::MusicQueue => Tab::Music,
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

// ---------------------------------------------------------------- actions

#[derive(Clone, Debug)]
enum Action {
    Go(Screen),
    TabGo(Tab),
    Back,
    LauncherHome,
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
    editing: Option<Field>,
    edit_buf: String,
    touch: TouchState,
}

#[derive(Default)]
struct TouchState {
    down: Option<(i32, i32)>,
    last_y: i32,
    scrolled: bool,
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
        match kind {
            ArrKind::Sonarr => self.sonarr = d,
            ArrKind::Radarr => self.radarr = d,
            ArrKind::Lidarr => self.lidarr = d,
        }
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
                if self.episodes_for != Some(*id) {
                    self.load_episodes(*id);
                }
            }
            Screen::TvReleases(..) | Screen::MovieReleases(..) => self.load_releases(&screen),
            Screen::Movies | Screen::MovieWanted | Screen::MovieQueue | Screen::MovieDetail(_) => self.load_arr(ArrKind::Radarr),
            Screen::Music | Screen::MusicWanted | Screen::MusicQueue => self.load_arr(ArrKind::Lidarr),
            Screen::MusicDetail(id) => {
                if !self.lidarr.loaded {
                    self.load_arr(ArrKind::Lidarr);
                }
                if self.lidarr.albums_for != Some(*id) {
                    self.load_albums(*id);
                }
            }
            Screen::Calendar => self.load_calendar(false),
            Screen::Setup | Screen::SetupEdit(_) | Screen::TvAdd | Screen::MovieAdd | Screen::More => {}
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
        if matches!(screen, Screen::TvAdd | Screen::MovieAdd) {
            self.add = AddState::default();
        }
        self.stack.push(screen);
        self.scroll = 0.0;
        self.confirm_delete = None;
        self.stop_editing();
        self.refresh();
    }

    fn go_tab(&mut self, tab: Tab) {
        self.stack = vec![Screen::root(tab)];
        self.scroll = 0.0;
        self.confirm_delete = None;
        self.stop_editing();
        self.refresh();
    }

    fn back(&mut self) {
        if self.stack.len() > 1 {
            self.stack.pop();
            self.scroll = 0.0;
            self.confirm_delete = None;
            self.stop_editing();
            self.refresh();
        }
    }

    fn act(&mut self, a: Action) {
        match a {
            Action::Go(s) => self.go(s),
            Action::TabGo(t) => self.go_tab(t),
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
            Action::JobPause(owner, id) => self.job_pause_resume(owner, &id, true),
            Action::JobResume(owner, id) => self.job_pause_resume(owner, &id, false),
            Action::JobPriority(owner, id) => self.job_priority(owner, &id),
            Action::JobCategory(owner, id) => self.job_category(owner, &id),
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
            Action::ToggleMonitored(kind, id, to) => {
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
            Action::SeriesSearch(id) => {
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
            Action::MovieSearch(id) => {
                let r = self.arr(ArrKind::Radarr).map(|c| c.movies_search(&[id]).map(|_| ()));
                self.after_cmd(r, "Radarr");
            }
            Action::ArtistSearch(id) => {
                let r = self.arr(ArrKind::Lidarr).map(|c| c.artist_search(id).map(|_| ()));
                self.after_cmd(r, "Lidarr");
            }
            Action::AlbumSearch(id) => {
                let r = self.arr(ArrKind::Lidarr).map(|c| c.album_search(&[id]).map(|_| ()));
                self.after_cmd(r, "Lidarr");
            }
            Action::ReleaseGrab(idx) => {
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
        editing: None,
        edit_buf: String::new(),
        touch: TouchState::default(),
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
        // Foreground-only polling: Downloads refreshes every 5 s while it
        // is the visible screen (the interval is named on that screen).
        // The keyboard animates on a short tick while it is moving.
        let timeout = if app.kb.moving() {
            Duration::from_millis(16)
        } else if matches!(app.screen(), Screen::Downloads) && app.dl.loaded {
            let elapsed = app.dl_at.map(|t| t.elapsed()).unwrap_or(Duration::from_secs(5));
            Duration::from_secs(5).saturating_sub(elapsed)
        } else {
            Duration::from_secs(3600)
        };
        match events.recv_timeout(timeout) {
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if app.kb.moving() {
                    let (keys, _) = app.kb.tick();
                    for key in keys {
                        if key == Key::Go {
                            app.commit_edit();
                        } else {
                            app.kb.press(key, &mut app.edit_buf, 512);
                        }
                    }
                } else if matches!(app.screen(), Screen::Downloads) {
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
                    }
                    violet::device::TOUCH_MOVE => {
                        if app.touch.down.is_some() {
                            let dy = app.touch.last_y - e.y;
                            if dy.abs() > 2 {
                                app.touch.scrolled = true;
                            }
                            app.scroll = (app.scroll + dy as f32 / fp::SCALE).clamp(0.0, (app.content_h - (H - HEAD_H - TAB_H)).max(0.0));
                            app.touch.last_y = e.y;
                            draw(&mut cv, &f, &mut app);
                            scr.show_all(&cv);
                        }
                    }
                    violet::device::TOUCH_UP => {
                        let was_scroll = app.touch.scrolled;
                        app.touch.down = None;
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
            fp::tile(self.cv, r, fp::b().key);
        }
        self.y += h + 10.0;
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
        let bottom = fp::px(self.bottom);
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
        let g = fp::g();
        let b = fp::b();
        let (fill, ink) = if danger {
            (g.fault, g.on_fault)
        } else if primary {
            (g.accent, g.on_accent)
        } else {
            (b.key_well, b.ink_1)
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
        let g = fp::g();
        let b = fp::b();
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
    let g = fp::g();
    cv.fill(cv.bounds(), g.chassis);
    let screen = app.screen().clone();

    // Header: ‹ Home (to the launcher), Back when there is somewhere to
    // go back to, and the screen title.
    let mut hits: Vec<Hit> = Vec::new();
    {
        let r = fp::bounds(12.0, 46.0, 84.0, 34.0);
        fp::plate(cv, r, fp::b().key);
        f.label_mid(cv, fp::t().label, "‹ Home", 12.0, 96.0, 52.0, fp::b().ink_1);
        hits.push((r, Action::LauncherHome));
    }
    if app.stack.len() > 1 {
        let r = fp::bounds(104.0, 46.0, 84.0, 34.0);
        fp::plate(cv, r, fp::b().key);
        f.label_mid(cv, fp::t().label, "‹ Back", 104.0, 188.0, 52.0, fp::b().ink_1);
        hits.push((r, Action::Back));
    }
    let title = screen_title(&screen);
    f.label(cv, fp::t().title, &title, 196.0, 50.0, g.ink_1);

    let editing = app.editing.is_some();
    let bottom = if editing { H - violet::keyboard::HEIGHT - 6.0 } else { H - TAB_H };
    let mut ctx = Ctx { cv, f, hits, y: HEAD_H - app.scroll, bottom };
    // Content clips to its window so rows never bleed into header or tabs.
    let win = fp::bounds(0.0, HEAD_H, W, bottom - HEAD_H);
    ctx.cv.set_clip(win);

    match &screen {
        Screen::Setup => draw_setup(&mut ctx, app, false),
        Screen::SetupEdit(kind) => draw_service_edit(&mut ctx, app, *kind),
        Screen::Home => draw_home(&mut ctx, app),
        Screen::Downloads => draw_downloads(&mut ctx, app),
        Screen::DlHistory => draw_history(&mut ctx, app),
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
        Screen::MusicDetail(id) => draw_artist_detail(&mut ctx, app, *id),
        Screen::MusicWanted => draw_arr_wanted(&mut ctx, app, ArrKind::Lidarr),
        Screen::MusicQueue => draw_arr_queue(&mut ctx, app, ArrKind::Lidarr),
        Screen::Calendar => draw_calendar(&mut ctx, app),
        Screen::More => draw_more(&mut ctx, app),
    }
    ctx.cv.reset_clip();
    app.content_h = ctx.y + app.scroll - HEAD_H + if app.notice.is_some() && !editing { 36.0 } else { 0.0 };
    let mut hits = ctx.hits;

    // Notice bar: the last action's result, in words, above the tab bar.
    if let Some(n) = &app.notice {
        if !editing {
            let y = H - TAB_H - 30.0;
            let r = fp::bounds(MARGIN, y, CONTENT_W, 26.0);
            fp::plate(cv, r, fp::g().accent_soft);
            let s = f.fit(fp::t().caption, n, CONTENT_W - 16.0);
            f.label(cv, fp::t().caption, &s, MARGIN + 8.0, y + 3.0, fp::g().ink_1);
        }
    }

    // Tab bar (hidden while typing).
    if !editing {
        let y = H - TAB_H;
        let r = fp::bounds(0.0, y, W, TAB_H);
        cv.fill(r, fp::g().recess);
        let cur = screen.tab();
        let tw = W / TABS.len() as f32;
        for (i, (tab, label)) in TABS.iter().enumerate() {
            let x = i as f32 * tw;
            let ink = if *tab == cur { fp::g().accent } else { fp::g().ink_3 };
            f.label_mid(cv, fp::t().label, label, x, x + tw, y + 14.0, ink);
            let r = fp::bounds(x, y, tw, TAB_H);
            hits.push((r, Action::TabGo(*tab)));
        }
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
        Screen::Calendar => "Calendar".into(),
        Screen::More => "Health & Settings".into(),
    }
}

/// Refresh hint in words — every tab names how it updates.
fn refresh_hint(ctx: &mut Ctx, auto: bool) {
    if auto {
        ctx.line(fp::t().caption, "Updates every 5 seconds while open", fp::g().ink_3);
    } else {
        ctx.line(fp::t().caption, "Tap Refresh to update", fp::g().ink_3);
    }
    ctx.wide_btn("Refresh", false, Action::Refresh);
}

/// One service's state as a word pair with colour: "Sonarr — Up" /
/// "Sonarr — Down (reason)".
fn svc_word(app: &App, kind: ServiceKind) -> (String, Color) {
    let g = fp::g();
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
    let g = fp::g();
    ctx.line(fp::t().body, "Your services run on your NAS.", g.ink_1);
    ctx.fit_line(fp::t().caption, "Tap a service, type its credential, and Test — it is only saved when the service answers.", g.ink_2);
    ctx.gap(6.0);
    for kind in ServiceKind::all() {
        let c = app.draft_of(kind);
        let top = ctx.y;
        let r = ctx.card(64.0);
        let b = fp::b();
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
    let g = fp::g();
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

fn draw_home(ctx: &mut Ctx, app: &mut App) {
    let g = fp::g();
    let b = fp::b();
    refresh_hint(ctx, false);

    // Downloads card (#1-fixed, #18, #27).
    {
        let totals = combined_totals(&app.dl.jobs);
        let top = ctx.y;
        let r = ctx.card(96.0);
        ctx.f.label(ctx.cv, fp::t().heading, "Downloads", MARGIN + 12.0, top + 8.0, b.ink_1);
        let sab_paused = app.dl.sab.as_ref().map(|q| q.paused).unwrap_or(false);
        let nzb_paused = app.dl.nzb_status.as_ref().map(|s| s.download_paused).unwrap_or(false);
        let paused = if app.dl.sab.is_some() || app.dl.nzb_status.is_some() {
            if sab_paused && nzb_paused {
                "All paused".to_string()
            } else if sab_paused {
                "SABnzbd paused".to_string()
            } else if nzb_paused {
                "NZBGet paused".to_string()
            } else {
                "Running".to_string()
            }
        } else {
            "No client answered".to_string()
        };
        let line = format!("{} · {} jobs · {} left · {}", model::fmt_speed(totals.total_speed_bps), totals.job_count, model::fmt_bytes(totals.total_left_bytes), paused);
        ctx.f.label(ctx.cv, fp::t().body, &ctx.f.fit(fp::t().body, &line, CONTENT_W - 24.0), MARGIN + 12.0, top + 38.0, b.ink_1);
        let mut disk = String::new();
        if let Some(q) = &app.dl.sab {
            if q.disk_total_bytes > 0 {
                disk.push_str(&format!("SABnzbd disk: {} free of {}  ", model::fmt_bytes(q.disk_free_bytes), model::fmt_bytes(q.disk_total_bytes)));
            }
        }
        if let Some(s) = &app.dl.nzb_status {
            disk.push_str(&format!("NZBGet disk: {} free", model::fmt_bytes(s.free_disk_bytes)));
        }
        if disk.is_empty() {
            disk = "Disk space unknown — no client answered.".into();
        }
        ctx.f.label(ctx.cv, fp::t().caption, &ctx.f.fit(fp::t().caption, &disk, CONTENT_W - 24.0), MARGIN + 12.0, top + 66.0, b.ink_2);
        ctx.push_hit(r, Action::TabGo(Tab::Downloads));
    }

    // Health card (#18-adjacent strip, on Home).
    {
        let top = ctx.y;
        let warnings: usize = [ArrKind::Sonarr, ArrKind::Radarr, ArrKind::Lidarr].iter().map(|k| app.arr_data(*k).health.len()).sum();
        let r = ctx.card(96.0);
        ctx.f.label(ctx.cv, fp::t().heading, "Health", MARGIN + 12.0, top + 8.0, b.ink_1);
        let mut words: Vec<String> = Vec::new();
        for kind in ServiceKind::all() {
            let up = app.svc.get(&kind).map(|s| s.up).unwrap_or(false);
            words.push(format!("{} {}", kind.name(), model::up_word(up)));
        }
        ctx.f.label(ctx.cv, fp::t().caption, &ctx.f.fit(fp::t().caption, &words.join(" · "), CONTENT_W - 24.0), MARGIN + 12.0, top + 38.0, b.ink_2);
        let warn_line = if warnings == 0 { "No health warnings".to_string() } else { format!("{warnings} health warning{} — tap for detail", if warnings == 1 { "" } else { "s" }) };
        ctx.f.label(ctx.cv, fp::t().body, &warn_line, MARGIN + 12.0, top + 62.0, if warnings == 0 { b.ink_1 } else { g.caution });
        ctx.push_hit(r, Action::TabGo(Tab::More));
    }

    // Next-up card (#2 next 3).
    {
        let top = ctx.y;
        let r = ctx.card(110.0);
        ctx.f.label(ctx.cv, fp::t().heading, "Next up", MARGIN + 12.0, top + 8.0, b.ink_1);
        if let Some(e) = &app.home_cal_err {
            ctx.f.label(ctx.cv, fp::t().caption, &ctx.f.fit(fp::t().caption, e, CONTENT_W - 24.0), MARGIN + 12.0, top + 40.0, g.fault);
        } else if app.home_cal.is_empty() {
            ctx.f.label(ctx.cv, fp::t().caption, "Nothing in the next 7 days.", MARGIN + 12.0, top + 40.0, b.ink_2);
        } else {
            let today = violet::time::now_utc();
            for (i, e) in app.home_cal.iter().enumerate() {
                let line = format!("{} — {}", model::day_label(&e.entry.date, today), model::calendar_line(e));
                ctx.f.label(ctx.cv, fp::t().caption, &ctx.f.fit(fp::t().caption, &line, CONTENT_W - 24.0), MARGIN + 12.0, top + 38.0 + i as f32 * 22.0, b.ink_1);
            }
        }
        ctx.push_hit(r, Action::TabGo(Tab::Calendar));
    }
    let _ = g;
}

// -------------------------------------------------------------- downloads

fn draw_downloads(ctx: &mut Ctx, app: &mut App) {
    let g = fp::g();
    let b = fp::b();
    refresh_hint(ctx, true);
    let totals = combined_totals(&app.dl.jobs);
    ctx.line(fp::t().body, &format!("{} total · {} left · {} jobs", model::fmt_speed(totals.total_speed_bps), model::fmt_bytes(totals.total_left_bytes), totals.job_count), g.ink_1);

    // Global pause/resume — one labelled control per client, so a pause
    // always lands on the client it names.
    let sab_paused = app.dl.sab.as_ref().map(|q| q.paused);
    let nzb_paused = app.dl.nzb_status.as_ref().map(|s| s.download_paused);
    ctx.btn_pair(
        (if sab_paused == Some(true) { "Resume SABnzbd" } else { "Pause SABnzbd" }, if sab_paused == Some(true) { Action::SabResumeAll } else { Action::SabPauseAll }),
        (if nzb_paused == Some(true) { "Resume NZBGet" } else { "Pause NZBGet" }, if nzb_paused == Some(true) { Action::NzbResumeAll } else { Action::NzbPauseAll }),
    );
    // Speed limits, each in its client's own units.
    let sab_limit_label = match &app.dl.sab {
        Some(q) if q.speed_limit.is_some() => model::sab_readback_limit_words(q.speed_limit.as_deref()),
        _ => model::sab_limit_words(app.sab_limit_pct),
    };
    ctx.btn_pair(
        (&format!("SAB limit: {sab_limit_label}"), Action::SabLimitCycle),
        (&format!("NZBGet limit: {}", model::nzbget_rate_words(app.nzb_rate_kbps)), Action::NzbLimitCycle),
    );
    ctx.btn_pair(("Add NZB by URL", Action::Go(Screen::AddNzb)), ("History", Action::Go(Screen::DlHistory)));

    if let Some(e) = &app.dl.sab_err {
        ctx.fit_line(fp::t().caption, e, g.fault);
    }
    if let Some(e) = &app.dl.nzb_err {
        ctx.fit_line(fp::t().caption, e, g.fault);
    }
    if app.dl.jobs.is_empty() && app.dl.sab_err.is_none() && app.dl.nzb_err.is_none() {
        ctx.line(fp::t().body, "The queue is empty.", g.ink_2);
    }

    for job in &app.dl.jobs {
        let confirming = app.confirm_delete.as_ref().map(|(o, id)| *o == job.owner && *id == job.owner_id).unwrap_or(false);
        let top = ctx.y;
        let is_nzb = job.owner == DownloadOwner::NzbGet;
        let h = if confirming { 132.0 } else if is_nzb { 186.0 } else { 118.0 };
        ctx.card(h);
        ctx.f.label(ctx.cv, fp::t().body, &ctx.f.fit(fp::t().body, &job.name, CONTENT_W - 24.0), MARGIN + 12.0, top + 6.0, b.ink_1);
        let meta = format!("{} · {} · {}", job.owner.name(), if job.category.is_empty() { "no category" } else { &job.category }, job.status);
        ctx.f.label(ctx.cv, fp::t().caption, &meta, MARGIN + 12.0, top + 32.0, b.ink_2);
        let prog = format!("{} · {} left · {} · ETA {}", model::fmt_pct(job.progress_pct), model::fmt_bytes(job.size_left_bytes), model::fmt_speed(job.speed_bps), model::fmt_eta(job.eta_seconds));
        ctx.f.label(ctx.cv, fp::t().caption, &prog, MARGIN + 12.0, top + 54.0, b.ink_2);
        // Progress bar on the row.
        let bar = fp::bounds(MARGIN + 12.0, top + 78.0, CONTENT_W - 24.0, 6.0);
        if ctx.visible(h) {
            ctx.cv.round_rect(bar, 3.0, b.key_well);
            let fill_w = ((CONTENT_W - 24.0) * (job.progress_pct.clamp(0.0, 100.0) as f32) / 100.0).max(0.0);
            if fill_w > 1.0 {
                ctx.cv.round_rect(fp::bounds(MARGIN + 12.0, top + 78.0, fill_w, 6.0), 3.0, g.accent);
            }
        }
        let by = top + 88.0;
        if confirming {
            // On-row confirm: states exactly what will be deleted.
            ctx.f.label(ctx.cv, fp::t().caption, &ctx.f.fit(fp::t().caption, &format!("Delete this job from {}?", job.owner.name()), CONTENT_W - 24.0), MARGIN + 12.0, by, g.fault);
            let bw = (CONTENT_W - 16.0) / 3.0;
            let cy = by + 20.0;
            match job.owner {
                DownloadOwner::Sabnzbd => {
                    ctx.btn(MARGIN + 12.0, cy, bw, 30.0, "Delete", false, true, Action::JobDelete(job.owner, job.owner_id.clone(), false));
                    ctx.btn(MARGIN + 12.0 + bw + 4.0, cy, bw, 30.0, "With files", false, true, Action::JobDelete(job.owner, job.owner_id.clone(), true));
                    ctx.btn(MARGIN + 12.0 + 2.0 * (bw + 4.0), cy, bw, 30.0, "Keep", false, false, Action::ConfirmCancel);
                }
                DownloadOwner::NzbGet => {
                    // NZBGet's GroupDelete removes the group and its
                    // downloaded files together (its own semantics).
                    ctx.btn(MARGIN + 12.0, cy, bw * 1.5, 30.0, "Delete", false, true, Action::JobDelete(job.owner, job.owner_id.clone(), false));
                    ctx.btn(MARGIN + 12.0 + bw * 1.5 + 4.0, cy, bw * 1.5, 30.0, "Keep", false, false, Action::ConfirmCancel);
                }
            }
        } else {
            let paused = job.status.eq_ignore_ascii_case("Paused") || job.status.eq_ignore_ascii_case("PAUSED");
            let bw = (CONTENT_W - 24.0 - 12.0) / 4.0;
            let mut bx = MARGIN + 12.0;
            let (plabel, pact) = if paused {
                ("Resume", Action::JobResume(job.owner, job.owner_id.clone()))
            } else {
                ("Pause", Action::JobPause(job.owner, job.owner_id.clone()))
            };
            ctx.btn(bx, by, bw, 30.0, plabel, false, false, pact);
            bx += bw + 4.0;
            let pri = match job.owner {
                DownloadOwner::Sabnzbd => app.dl.sab.as_ref().and_then(|q| q.jobs.iter().find(|j| j.nzo_id == job.owner_id)).map(|j| j.priority.clone()).unwrap_or_else(|| "Normal".into()),
                DownloadOwner::NzbGet => app.dl.nzb_groups.iter().find(|gr| gr.id.to_string() == job.owner_id).map(|gr| model::nzbget_priority_label(gr.priority)).unwrap_or_else(|| "Normal".into()),
            };
            ctx.btn(bx, by, bw, 30.0, &format!("Pri: {pri}"), false, false, Action::JobPriority(job.owner, job.owner_id.clone()));
            bx += bw + 4.0;
            ctx.btn(bx, by, bw, 30.0, &format!("Cat: {}", if job.category.is_empty() { "none" } else { &job.category }), false, false, Action::JobCategory(job.owner, job.owner_id.clone()));
            bx += bw + 4.0;
            ctx.btn(bx, by, bw, 30.0, "Delete", false, true, Action::JobDeleteAsk(job.owner, job.owner_id.clone(), job.name.clone()));
            if is_nzb {
                // NZBGet queue order controls (#21 move), on the row.
                let my = by + 34.0;
                let mw = (CONTENT_W - 24.0 - 4.0) / 2.0;
                ctx.btn(MARGIN + 12.0, my, mw, 30.0, "Move to top", false, false, Action::JobMoveTop(job.owner_id.clone()));
                ctx.btn(MARGIN + 12.0 + mw + 4.0, my, mw, 30.0, "Move to bottom", false, false, Action::JobMoveBottom(job.owner_id.clone()));
                // Typed category entry (violet keyboard): any category
                // name, not just the ones already in use on the queue.
                let cat_label = if app.editing == Some(Field::JobCategory(job.owner_id.parse().unwrap_or(0))) { app.edit_buf.clone() } else { String::new() };
                let ty = my + 34.0;
                if app.editing == Some(Field::JobCategory(job.owner_id.parse().unwrap_or(0))) {
                    ctx.btn(MARGIN + 12.0, ty, CONTENT_W - 24.0, 30.0, &format!("Category: {cat_label} — tap Done to set"), true, false, Action::DoneTyping);
                } else {
                    ctx.btn(MARGIN + 12.0, ty, CONTENT_W - 24.0, 30.0, "Type category…", false, false, Action::JobCategoryType(job.owner_id.clone()));
                }
            }
        }
    }
    if app.dl.jobs.iter().any(|j| j.owner == DownloadOwner::NzbGet) {
        ctx.fit_line(fp::t().caption, "NZBGet rows: Category cycles the categories in use; Type category sets any name. Queue order follows NZBGet.", g.ink_3);
    }
    let _ = b;
}

fn draw_history(ctx: &mut Ctx, app: &mut App) {
    let g = fp::g();
    let b = fp::b();
    refresh_hint(ctx, false);
    ctx.line(fp::t().heading, "SABnzbd history", g.ink_1);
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
    ctx.line(fp::t().heading, "NZBGet history", g.ink_1);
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
    let g = fp::g();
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

fn arr_nav(ctx: &mut Ctx, kind: ArrKind) {
    let (lib, wanted, queue, add) = match kind {
        ArrKind::Sonarr => (Screen::Tv, Screen::TvWanted, Screen::TvQueue, Some(Screen::TvAdd)),
        ArrKind::Radarr => (Screen::Movies, Screen::MovieWanted, Screen::MovieQueue, Some(Screen::MovieAdd)),
        ArrKind::Lidarr => (Screen::Music, Screen::MusicWanted, Screen::MusicQueue, None),
    };
    let _ = lib;
    match add {
        Some(a) => {
            ctx.btn_pair(("Wanted / Missing", Action::Go(wanted)), ("Queue", Action::Go(queue)));
            ctx.wide_btn(match kind { ArrKind::Sonarr => "Add series", ArrKind::Radarr => "Add movie", ArrKind::Lidarr => "Add" }, false, Action::Go(a));
        }
        None => {
            ctx.btn_pair(("Wanted / Missing", Action::Go(wanted)), ("Queue", Action::Go(queue)));
        }
    }
}

fn draw_arr_library(ctx: &mut Ctx, app: &mut App, kind: ArrKind) {
    let g = fp::g();
    let b = fp::b();
    refresh_hint(ctx, false);
    arr_nav(ctx, kind);
    let d = app.arr_data(kind);
    if let Some(e) = &d.status_err {
        ctx.fit_line(fp::t().body, &format!("{} is Down — {e}", kind.name()), g.fault);
        return;
    }
    if let Some(e) = &d.lib_err {
        ctx.fit_line(fp::t().body, &format!("{} library could not be read: {e}", kind.name()), g.fault);
        return;
    }
    if d.library.is_empty() {
        ctx.line(fp::t().body, "The library is empty.", g.ink_2);
        return;
    }
    let items: Vec<LibraryItem> = d.library.clone();
    for item in &items {
        let top = ctx.y;
        let r = ctx.card(64.0);
        let title = match (kind, item.year) {
            (ArrKind::Radarr, Some(y)) => format!("{} ({y})", item.title),
            _ => item.title.clone(),
        };
        ctx.f.label(ctx.cv, fp::t().body, &ctx.f.fit(fp::t().body, &title, CONTENT_W - 24.0), MARGIN + 12.0, top + 6.0, b.ink_1);
        let meta = match kind {
            ArrKind::Sonarr => format!("{} · {} of {} episodes · {}", if item.monitored { "Monitored" } else { "Not monitored" }, item.file_count, item.extra_count, model::fmt_bytes(item.size_bytes)),
            ArrKind::Radarr => format!("{} · {} · {}", if item.monitored { "Monitored" } else { "Not monitored" }, if item.file_count > 0 { "Has file" } else { "No file yet" }, model::fmt_bytes(item.size_bytes)),
            ArrKind::Lidarr => format!("{} · {} albums · {} tracks · {}", if item.monitored { "Monitored" } else { "Not monitored" }, item.extra_count, item.file_count, model::fmt_bytes(item.size_bytes)),
        };
        ctx.f.label(ctx.cv, fp::t().caption, &ctx.f.fit(fp::t().caption, &meta, CONTENT_W - 24.0), MARGIN + 12.0, top + 32.0, b.ink_2);
        let dest = match kind {
            ArrKind::Sonarr => Screen::TvDetail(item.id),
            ArrKind::Radarr => Screen::MovieDetail(item.id),
            ArrKind::Lidarr => Screen::MusicDetail(item.id),
        };
        ctx.push_hit(r, Action::Go(dest));
    }
}

fn draw_arr_wanted(ctx: &mut Ctx, app: &mut App, kind: ArrKind) {
    let g = fp::g();
    let b = fp::b();
    refresh_hint(ctx, false);
    if kind == ArrKind::Sonarr {
        ctx.wide_btn("Search all missing episodes", false, Action::MissingSearch);
    }
    let d = app.arr_data(kind);
    if let Some(e) = &d.missing_err {
        ctx.fit_line(fp::t().body, &format!("{} wanted list could not be read: {e}", kind.name()), g.fault);
        return;
    }
    if d.missing.is_empty() {
        ctx.line(fp::t().body, "Nothing is missing. All caught up.", g.ink_2);
        return;
    }
    ctx.line(fp::t().caption, &format!("Showing {} of {} missing", d.missing.len(), d.missing_total), g.ink_3);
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
    let g = fp::g();
    let b = fp::b();
    refresh_hint(ctx, false);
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
    let g = fp::g();
    let b = fp::b();
    refresh_hint(ctx, false);
    let item = app.sonarr.library.iter().find(|i| i.id == id).cloned();
    let Some(item) = item else {
        ctx.line(fp::t().body, "This series is no longer in the library.", g.fault);
        return;
    };
    ctx.fit_line(fp::t().heading, &item.title, g.ink_1);
    ctx.line(fp::t().body, &format!("{} · {} of {} episodes have files", if item.monitored { "Monitored" } else { "Not monitored" }, item.file_count, item.extra_count), g.ink_2);
    ctx.line(fp::t().caption, &format!("{} on disk · {}", model::fmt_bytes(item.size_bytes), item.path), g.ink_3);
    ctx.btn_pair(
        (if item.monitored { "Stop monitoring" } else { "Monitor" }, Action::ToggleMonitored(ArrKind::Sonarr, id, !item.monitored)),
        ("Search series", Action::SeriesSearch(id)),
    );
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
        ctx.line(fp::t().heading, &format!("Season {season} — {have}/{} files", eps.len()), g.ink_1);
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
    let g = fp::g();
    refresh_hint(ctx, false);
    let item = app.radarr.library.iter().find(|i| i.id == id).cloned();
    let Some(item) = item else {
        ctx.line(fp::t().body, "This movie is no longer in the library.", g.fault);
        return;
    };
    let title = match item.year {
        Some(y) => format!("{} ({y})", item.title),
        None => item.title.clone(),
    };
    ctx.fit_line(fp::t().heading, &title, g.ink_1);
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
    let g = fp::g();
    let b = fp::b();
    refresh_hint(ctx, false);
    let item = app.lidarr.library.iter().find(|i| i.id == id).cloned();
    let Some(item) = item else {
        ctx.line(fp::t().body, "This artist is no longer in the library.", g.fault);
        return;
    };
    ctx.fit_line(fp::t().heading, &item.title, g.ink_1);
    ctx.line(fp::t().body, &format!("{} · {} albums · {} tracks", if item.monitored { "Monitored" } else { "Not monitored" }, item.extra_count, item.file_count), g.ink_2);
    ctx.line(fp::t().caption, &format!("{} on disk · {}", model::fmt_bytes(item.size_bytes), item.path), g.ink_3);
    ctx.wide_btn("Search artist (all albums)", false, Action::ArtistSearch(id));
    // The FULL album catalogue for this artist (Lidarr /album?artistId=),
    // each album with its file state in words and its own AlbumSearch.
    ctx.gap(4.0);
    ctx.line(fp::t().heading, "All albums", g.ink_1);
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
    ctx.line(fp::t().heading, "Missing albums", g.ink_1);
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
    let g = fp::g();
    let b = fp::b();
    refresh_hint(ctx, false);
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
        let top = ctx.y;
        let extra = if r.rejected { 26.0 + 18.0 * r.rejections.len() as f32 } else { 0.0 };
        ctx.card(84.0 + extra);
        ctx.f.label(ctx.cv, fp::t().body, &ctx.f.fit(fp::t().body, &r.title, CONTENT_W - 24.0), MARGIN + 12.0, top + 6.0, b.ink_1);
        ctx.f.label(ctx.cv, fp::t().caption, &model::release_line(r), MARGIN + 12.0, top + 30.0, b.ink_2);
        if r.rejected {
            ctx.f.label(ctx.cv, fp::t().caption, "Rejected by the service:", MARGIN + 12.0, top + 50.0, g.fault);
            for (j, reason) in r.rejections.iter().enumerate() {
                ctx.f.label(ctx.cv, fp::t().caption, &ctx.f.fit(fp::t().caption, &format!("· {reason}"), CONTENT_W - 36.0), MARGIN + 12.0, top + 68.0 + j as f32 * 18.0, g.fault);
            }
        } else {
            ctx.btn(MARGIN + 12.0, top + 50.0, 120.0, 28.0, "Grab this", true, false, Action::ReleaseGrab(i));
        }
    }
}

fn draw_add_item(ctx: &mut Ctx, app: &mut App, kind: ArrKind) {
    let g = fp::g();
    let b = fp::b();
    let noun = if kind == ArrKind::Sonarr { "series" } else { "movie" };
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
        ctx.line(fp::t().heading, &item.title, g.ink_1);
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

fn draw_calendar(ctx: &mut Ctx, app: &mut App) {
    let g = fp::g();
    let b = fp::b();
    refresh_hint(ctx, false);
    for e in &app.cal_errs {
        ctx.fit_line(fp::t().caption, e, g.fault);
    }
    if app.cal.is_empty() {
        ctx.line(fp::t().body, "Nothing in the next 7 days.", g.ink_2);
        return;
    }
    let today = violet::time::now_utc();
    let groups = model::group_calendar(&app.cal, today);
    for (label, idxs) in &groups {
        ctx.gap(4.0);
        ctx.line(fp::t().heading, label, g.ink_1);
        for &i in idxs {
            let e = &app.cal[i];
            let top = ctx.y;
            ctx.card(48.0);
            ctx.f.label(ctx.cv, fp::t().body, &ctx.f.fit(fp::t().body, &model::calendar_line(e), CONTENT_W - 24.0), MARGIN + 12.0, top + 12.0, b.ink_1);
        }
    }
}

// ------------------------------------------------------------ health/more

fn draw_more(ctx: &mut Ctx, app: &mut App) {
    let g = fp::g();
    let b = fp::b();
    refresh_hint(ctx, false);
    ctx.line(fp::t().heading, "Services", g.ink_1);
    for kind in ServiceKind::all() {
        let (words, ink) = svc_word(app, kind);
        let top = ctx.y;
        ctx.card(112.0);
        ctx.f.label(ctx.cv, fp::t().body, &ctx.f.fit(fp::t().body, &words, CONTENT_W - 24.0), MARGIN + 12.0, top + 8.0, ink);
        // *arr health warnings, in words, on the service's own row.
        let health: Vec<String> = match kind {
            ServiceKind::Sonarr => app.sonarr.health.iter().map(model::health_line).collect(),
            ServiceKind::Radarr => app.radarr.health.iter().map(model::health_line).collect(),
            ServiceKind::Lidarr => app.lidarr.health.iter().map(model::health_line).collect(),
            _ => Vec::new(),
        };
        if health.is_empty() {
            ctx.f.label(ctx.cv, fp::t().caption, "No health warnings", MARGIN + 12.0, top + 32.0, b.ink_2);
        } else {
            for (i, h) in health.iter().take(2).enumerate() {
                ctx.f.label(ctx.cv, fp::t().caption, &ctx.f.fit(fp::t().caption, h, CONTENT_W - 24.0), MARGIN + 12.0, top + 32.0 + i as f32 * 18.0, g.caution);
            }
            if health.len() > 2 {
                ctx.f.label(ctx.cv, fp::t().caption, &format!("… and {} more", health.len() - 2), MARGIN + 12.0, top + 68.0, g.caution);
            }
        }
        let by = top + 78.0;
        let bw = (CONTENT_W - 24.0 - 4.0) / 2.0;
        ctx.btn(MARGIN + 12.0, by, bw, 28.0, "Re-test", false, false, Action::Retest(kind));
        ctx.btn(MARGIN + 12.0 + bw + 4.0, by, bw, 28.0, "Edit", false, false, Action::Go(Screen::SetupEdit(kind)));
    }
    ctx.gap(6.0);
    ctx.line(fp::t().heading, "Set up", g.ink_1);
    ctx.wide_btn("Open the setup wizard", false, Action::Go(Screen::Setup));
    ctx.fit_line(fp::t().caption, "Downloads updates itself every 5 seconds while open. Every other screen updates when opened, or with its Refresh button.", g.ink_3);
    ctx.line(fp::t().caption, "360arr 1.0.0 — text-first, no posters.", g.ink_3);
}
