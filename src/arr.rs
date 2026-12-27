//! Shared *arr client, parameterised by API base path — Sonarr and Radarr
//! speak `/api/v3`, Lidarr speaks `/api/v1`. The base path is a property of
//! [`ArrKind`], never hard-coded in request code. Auth: `X-Api-Key` header.

use serde_json::{json, Value};

use crate::config::{bool_or, check_status, int_or, str_or, ClientError, Result, ServiceConfig, ServiceKind};
use crate::transport::{url_encode, Transport};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrKind {
    Sonarr,
    Radarr,
    Lidarr,
}

impl ArrKind {
    /// API base path segment — v3 for Sonarr/Radarr, **v1 for Lidarr**.
    pub fn api_base(&self) -> &'static str {
        match self {
            ArrKind::Sonarr | ArrKind::Radarr => "api/v3",
            ArrKind::Lidarr => "api/v1",
        }
    }
    pub fn service_kind(&self) -> ServiceKind {
        match self {
            ArrKind::Sonarr => ServiceKind::Sonarr,
            ArrKind::Radarr => ServiceKind::Radarr,
            ArrKind::Lidarr => ServiceKind::Lidarr,
        }
    }
    pub fn name(&self) -> &'static str {
        self.service_kind().name()
    }
    /// Library collection endpoint for this service.
    pub fn library_endpoint(&self) -> &'static str {
        match self {
            ArrKind::Sonarr => "series",
            ArrKind::Radarr => "movie",
            ArrKind::Lidarr => "artist",
        }
    }
}

/// `system/status` reply.
#[derive(Debug, Clone, PartialEq)]
pub struct ArrSystemStatus {
    pub version: String,
    pub app_name: String,
    pub is_production: bool,
}

/// One page of a paged *arr list (`page`, `pageSize`, `totalRecords`, `records`).
#[derive(Debug, Clone, PartialEq)]
pub struct Page<T> {
    pub page: u32,
    pub page_size: u32,
    pub total_records: u32,
    pub records: Vec<T>,
}

/// A queue record (any *arr).
#[derive(Debug, Clone, PartialEq)]
pub struct ArrQueueItem {
    pub id: i64,
    pub title: String,
    pub status: String,
    pub tracked_state: String,
    pub size_bytes: u64,
    pub size_left_bytes: u64,
    pub progress_pct: f64,
    pub time_left: String,
    pub download_client: String,
    /// The library item this queue record belongs to (series/movie/artist id).
    pub owner_id: i64,
    /// Episode id (Sonarr) when present.
    pub episode_id: Option<i64>,
    pub album_id: Option<i64>,
}

/// A wanted/missing record.
#[derive(Debug, Clone, PartialEq)]
pub struct MissingItem {
    pub id: i64,
    pub title: String,
    /// Series/movie/artist name the item belongs to.
    pub owner_title: String,
    pub owner_id: i64,
    /// Episode "S01E02"-style label, movie year, or album title.
    pub detail: String,
    pub air_date: String,
    pub monitored: bool,
}

/// One calendar entry (any *arr) — the input to the combined calendar.
#[derive(Debug, Clone, PartialEq)]
pub struct ArrCalendarEntry {
    pub id: i64,
    pub title: String,
    pub owner_title: String,
    /// ISO-8601 date/datetime as the service reported it.
    pub date: String,
    pub detail: String,
    pub has_file: bool,
    /// Whether `has_file` came from a real payload signal. Sonarr/Radarr
    /// calendar entries carry `hasFile` directly (known). Lidarr album
    /// resources carry no `hasFile`; file presence is derived from
    /// `statistics.trackFileCount`, so it is known only when statistics
    /// were present — otherwise the UI must omit file state, not guess.
    pub has_file_known: bool,
    pub monitored: bool,
}

/// One library item: series (Sonarr), movie (Radarr) or artist (Lidarr).
#[derive(Debug, Clone, PartialEq)]
pub struct LibraryItem {
    pub id: i64,
    pub title: String,
    pub year: Option<i64>,
    pub monitored: bool,
    pub status: String,
    pub size_bytes: u64,
    /// Sonarr: episode file count / episode count. Radarr: has file (0/1 in
    /// `extra_count`). Lidarr: album count. Kept generic on purpose.
    pub file_count: i64,
    pub extra_count: i64,
    pub quality_profile_id: i64,
    pub path: String,
    /// External id: tvdbId (Sonarr), tmdbId (Radarr), foreignArtistId (Lidarr).
    pub external_id: String,
    /// Radarr only: `customFormatScore` from the movie resource. Sonarr /
    /// Lidarr payloads carry no such field, so it stays `None` there.
    pub custom_format_score: Option<i64>,
    /// Radarr only: `movieFile.quality.quality.name` (e.g. "WEBDL-1080p")
    /// when the movie has a file. `None` for Sonarr/Lidarr and file-less movies.
    pub file_quality_name: Option<String>,
    /// Best available community rating from the payload's `ratings`
    /// object: the first source with a value > 0 in tmdb, imdb, tvdb,
    /// trakt, tvMaze order (see [`parse_rating`]). `None` when the
    /// payload carried no usable rating — the UI then omits the rating
    /// badge entirely rather than guessing one.
    pub rating: Option<f32>,
}

/// One Lidarr album (`GET /api/v1/album?artistId=<id>` — AlbumResource).
#[derive(Debug, Clone, PartialEq)]
pub struct Album {
    pub id: i64,
    pub artist_id: i64,
    pub title: String,
    /// ISO-8601 release date as Lidarr reported it (`releaseDate`).
    pub release_date: String,
    pub monitored: bool,
    /// Total tracks from `statistics.trackCount`, when statistics are present.
    pub track_count: Option<i64>,
    /// Tracks with files from `statistics.trackFileCount`, when present.
    pub track_file_count: Option<i64>,
    /// File presence derived from statistics: `Some(true)` when at least one
    /// track has a file, `Some(false)` when statistics say none do, `None`
    /// when the payload carried no statistics at all (unknown — never guess).
    pub has_file: Option<bool>,
}

/// Sonarr season drill-down.
#[derive(Debug, Clone, PartialEq)]
pub struct Season {
    pub season_number: i64,
    pub monitored: bool,
    pub episode_count: i64,
    pub episode_file_count: i64,
    pub size_bytes: u64,
}

/// Sonarr episode.
#[derive(Debug, Clone, PartialEq)]
pub struct Episode {
    pub id: i64,
    pub season_number: i64,
    pub episode_number: i64,
    pub title: String,
    pub air_date: String,
    pub has_file: bool,
    pub monitored: bool,
    pub episode_file_id: i64,
}

/// One interactive-search release.
#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub guid: String,
    pub title: String,
    pub indexer: String,
    pub size_bytes: u64,
    pub age_hours: f64,
    pub quality: String,
    pub rejected: bool,
    pub rejections: Vec<String>,
    /// Full release object, kept verbatim — `release/push` needs it back.
    pub raw: Value,
}

/// A lookup result for the add flow (series/movie/artist not yet in library).
#[derive(Debug, Clone, PartialEq)]
pub struct LookupItem {
    pub title: String,
    pub year: Option<i64>,
    pub external_id: String,
    /// The full lookup object; the add POST reuses it as the body seed.
    pub raw: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RootFolder {
    pub id: i64,
    pub path: String,
    pub free_space_bytes: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct QualityProfile {
    pub id: i64,
    pub name: String,
}

/// A health check entry (`health` endpoint).
#[derive(Debug, Clone, PartialEq)]
pub struct HealthItem {
    pub source: String,
    pub kind: String, // "error" | "warning" | "notice"
    pub message: String,
    pub wiki_url: String,
}

/// The add-item request body fields shared by all three services.
#[derive(Debug, Clone, PartialEq)]
pub struct AddOptions {
    pub root_folder_path: String,
    pub quality_profile_id: i64,
    pub monitored: bool,
    /// Sonarr only: "all" | "future" | "missing" | "existing" | "none".
    pub monitor_option: Option<String>,
    /// Sonarr only: "aired" | "all" | "none" (search on add).
    pub search_option: Option<String>,
}

pub struct ArrClient<T: Transport> {
    kind: ArrKind,
    cfg: ServiceConfig,
    t: T,
}

impl<T: Transport> ArrClient<T> {
    pub fn new(kind: ArrKind, cfg: ServiceConfig, t: T) -> Self {
        ArrClient { kind, cfg, t }
    }
    pub fn kind(&self) -> ArrKind {
        self.kind
    }
    pub fn config(&self) -> &ServiceConfig {
        &self.cfg
    }

    fn url(&self, path_and_query: &str) -> String {
        format!("{}/{}/{}", self.cfg.base_url(), self.kind.api_base(), path_and_query)
    }
    fn headers(&self) -> Vec<(String, String)> {
        vec![("X-Api-Key".into(), self.cfg.api_key.clone()), ("Content-Type".into(), "application/json".into())]
    }

    fn get_json(&self, path: &str) -> Result<Value> {
        let r = self.t.get(&self.url(path), &self.headers())?;
        check_status(r.status, &r.body)?;
        serde_json::from_str(&r.body).map_err(|e| ClientError::Parse(e.to_string()))
    }
    fn send_json(&self, method: &str, path: &str, body: &Value) -> Result<Value> {
        let bytes = body.to_string().into_bytes();
        let r = self.t.request(method, &self.url(path), &self.headers(), Some(&bytes))?;
        check_status(r.status, &r.body)?;
        if r.body.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&r.body).map_err(|e| ClientError::Parse(e.to_string()))
    }

    /// Mediacover URL for one library item: Sonarr/Radarr serve
    /// `/api/v3/mediacover/{series|movie}/{id}/{poster|fanart}.jpg`,
    /// Lidarr `/api/v1/mediacover/artist/{id}/...`.
    pub fn mediacover_url(&self, id: i64, which: &str) -> String {
        let coll = match self.kind {
            ArrKind::Sonarr => "series",
            ArrKind::Radarr => "movie",
            ArrKind::Lidarr => "artist",
        };
        self.url(&format!("mediacover/{coll}/{id}/{which}.jpg"))
    }

    /// Fetch mediacover bytes with the service's X-Api-Key header.
    /// A 404 is Ok(None) (e.g. Lidarr fanart often does not exist).
    pub fn mediacover_bytes(&self, id: i64, which: &str) -> Result<Option<Vec<u8>>> {
        let r = self.t.get_bytes(&self.mediacover_url(id, which), &self.headers())?;
        if r.status == 404 {
            return Ok(None);
        }
        check_status(r.status, &String::from_utf8_lossy(&r.body))?;
        Ok(Some(r.body))
    }

    pub fn system_status(&self) -> Result<ArrSystemStatus> {
        let v = self.get_json("system/status")?;
        if v.get("version").is_none() {
            return Err(ClientError::WrongService(format!("{} status reply had no version", self.kind.name())));
        }
        Ok(ArrSystemStatus {
            version: str_or(&v["version"]),
            app_name: str_or(&v["appName"]),
            is_production: bool_or(&v["isProduction"]),
        })
    }

    pub fn health(&self) -> Result<Vec<HealthItem>> {
        let v = self.get_json("health")?;
        let arr = v.as_array().ok_or_else(|| ClientError::Parse("health reply was not an array".into()))?;
        Ok(arr
            .iter()
            .map(|h| HealthItem {
                source: str_or(&h["source"]),
                kind: str_or(&h["type"]),
                message: str_or(&h["message"]),
                wiki_url: str_or(&h["wikiUrl"]),
            })
            .collect())
    }

    fn paged<T2>(&self, path: &str, page: u32, page_size: u32, f: impl Fn(&Value) -> T2) -> Result<Page<T2>> {
        let sep = if path.contains('?') { '&' } else { '?' };
        let v = self.get_json(&format!("{path}{sep}page={page}&pageSize={page_size}"))?;
        parse_page(&v, f)
    }

    pub fn queue(&self, page: u32, page_size: u32) -> Result<Page<ArrQueueItem>> {
        self.paged("queue", page, page_size, parse_queue_item)
    }

    pub fn wanted_missing(&self, page: u32, page_size: u32) -> Result<Page<MissingItem>> {
        let kind = self.kind;
        self.paged("wanted/missing", page, page_size, move |v| parse_missing(kind, v))
    }

    /// Lidarr also exposes wanted/cutoff; Sonarr has wanted/cutoff too. This is
    /// the 1.2 list, included read-only now because it shares the shape.
    pub fn wanted_cutoff(&self, page: u32, page_size: u32) -> Result<Page<MissingItem>> {
        let kind = self.kind;
        self.paged("wanted/cutoff", page, page_size, move |v| parse_missing(kind, v))
    }

    pub fn calendar(&self, start_iso: &str, end_iso: &str) -> Result<Vec<ArrCalendarEntry>> {
        let kind = self.kind;
        let v = self.get_json(&format!("calendar?start={}&end={}", url_encode(start_iso), url_encode(end_iso)))?;
        let arr = v.as_array().ok_or_else(|| ClientError::Parse("calendar reply was not an array".into()))?;
        Ok(arr.iter().map(|e| parse_calendar(kind, e)).collect())
    }

    /// Full library list. The *arr library endpoints are unpaged arrays
    /// (series/movie/artist); callers page client-side for display.
    pub fn library(&self) -> Result<Vec<LibraryItem>> {
        let kind = self.kind;
        let v = self.get_json(self.kind.library_endpoint())?;
        let arr = v.as_array().ok_or_else(|| ClientError::Parse("library reply was not an array".into()))?;
        Ok(arr.iter().map(|i| parse_library_item(kind, i)).collect())
    }

    pub fn library_item(&self, id: i64) -> Result<LibraryItem> {
        let v = self.get_json(&format!("{}/{}", self.kind.library_endpoint(), id))?;
        Ok(parse_library_item(self.kind, &v))
    }

    /// Lidarr: the full album catalogue for one artist
    /// (`GET /api/v1/album?artistId=<id>`, an unpaged array of
    /// AlbumResources). Only meaningful for Lidarr; other kinds return the
    /// same endpoint shape against their own base, which their APIs do not
    /// document — callers use this for Lidarr only.
    pub fn albums_of(&self, artist_id: i64) -> Result<Vec<Album>> {
        let v = self.get_json(&format!("album?artistId={artist_id}"))?;
        let arr = v.as_array().ok_or_else(|| ClientError::Parse("album reply was not an array".into()))?;
        Ok(arr.iter().map(parse_album).collect())
    }

    // --- Sonarr drill-down ---
    pub fn seasons_of(&self, series: &Value) -> Vec<Season> {
        series
            .get("seasons")
            .and_then(|s| s.as_array())
            .map(|a| {
                a.iter()
                    .map(|s| Season {
                        season_number: int_or(&s["seasonNumber"], 0),
                        monitored: bool_or(&s["monitored"]),
                        episode_count: s.get("statistics").map(|st| int_or(&st["episodeCount"], 0)).unwrap_or(0),
                        episode_file_count: s.get("statistics").map(|st| int_or(&st["episodeFileCount"], 0)).unwrap_or(0),
                        size_bytes: s.get("statistics").map(|st| int_or(&st["sizeOnDisk"], 0)).unwrap_or(0).max(0) as u64,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn episodes(&self, series_id: i64) -> Result<Vec<Episode>> {
        let v = self.get_json(&format!("episode?seriesId={series_id}"))?;
        let arr = v.as_array().ok_or_else(|| ClientError::Parse("episode reply was not an array".into()))?;
        Ok(arr
            .iter()
            .map(|e| Episode {
                id: int_or(&e["id"], 0),
                season_number: int_or(&e["seasonNumber"], 0),
                episode_number: int_or(&e["episodeNumber"], 0),
                title: str_or(&e["title"]),
                air_date: str_or(&e["airDateUtc"]),
                has_file: bool_or(&e["hasFile"]),
                monitored: bool_or(&e["monitored"]),
                episode_file_id: int_or(&e["episodeFileId"], 0),
            })
            .collect())
    }

    // --- Add flow ---
    pub fn lookup(&self, term: &str) -> Result<Vec<LookupItem>> {
        let endpoint = match self.kind {
            ArrKind::Sonarr => "series/lookup",
            ArrKind::Radarr => "movie/lookup",
            ArrKind::Lidarr => "artist/lookup",
        };
        let v = self.get_json(&format!("{endpoint}?term={}", url_encode(term)))?;
        let arr = v.as_array().ok_or_else(|| ClientError::Parse("lookup reply was not an array".into()))?;
        let kind = self.kind;
        Ok(arr
            .iter()
            .map(|i| LookupItem {
                title: match kind {
                    ArrKind::Lidarr => str_or(&i["artistName"]),
                    _ => str_or(&i["title"]),
                },
                year: {
                    let y = int_or(&i["year"], 0);
                    if y == 0 {
                        None
                    } else {
                        Some(y)
                    }
                },
                external_id: match kind {
                    ArrKind::Sonarr => int_or(&i["tvdbId"], 0).to_string(),
                    ArrKind::Radarr => int_or(&i["tmdbId"], 0).to_string(),
                    ArrKind::Lidarr => str_or(&i["foreignArtistId"]),
                },
                raw: i.clone(),
            })
            .collect())
    }

    /// POST a looked-up item into the library with root folder + profile.
    pub fn add(&self, item: &LookupItem, opts: &AddOptions) -> Result<LibraryItem> {
        let mut body = item.raw.clone();
        let obj = body.as_object_mut().ok_or_else(|| ClientError::Parse("lookup item was not an object".into()))?;
        obj.insert("rootFolderPath".into(), json!(opts.root_folder_path));
        obj.insert("qualityProfileId".into(), json!(opts.quality_profile_id));
        obj.insert("monitored".into(), json!(opts.monitored));
        match self.kind {
            ArrKind::Sonarr => {
                let mut add_opts = json!({});
                if let Some(m) = &opts.monitor_option {
                    add_opts["monitor"] = json!(m);
                }
                if let Some(s) = &opts.search_option {
                    add_opts["searchForCutoffUnmetEpisodes"] = json!(s == "all");
                }
                add_opts["searchForMissingEpisodes"] = json!(opts.search_option.as_deref() == Some("aired") || opts.search_option.as_deref() == Some("all"));
                obj.insert("addOptions".into(), add_opts);
            }
            ArrKind::Radarr => {
                obj.insert("addOptions".into(), json!({"searchForMovie": opts.search_option.as_deref() != Some("none")}));
            }
            ArrKind::Lidarr => {
                let mut add_opts = json!({});
                if let Some(m) = &opts.monitor_option {
                    add_opts["monitor"] = json!(m);
                }
                add_opts["searchForMissingAlbums"] = json!(opts.search_option.as_deref() != Some("none"));
                obj.insert("addOptions".into(), add_opts);
                // Lidarr needs a metadata profile; default to the first standard one (id 1)
                // when the lookup body does not already carry one.
                obj.entry("metadataProfileId").or_insert(json!(1));
            }
        }
        let v = self.send_json("POST", self.kind.library_endpoint(), &body)?;
        Ok(parse_library_item(self.kind, &v))
    }

    pub fn root_folders(&self) -> Result<Vec<RootFolder>> {
        let v = self.get_json("rootfolder")?;
        let arr = v.as_array().ok_or_else(|| ClientError::Parse("rootfolder reply was not an array".into()))?;
        Ok(arr
            .iter()
            .map(|f| RootFolder { id: int_or(&f["id"], 0), path: str_or(&f["path"]), free_space_bytes: int_or(&f["freeSpace"], 0).max(0) as u64 })
            .collect())
    }

    pub fn quality_profiles(&self) -> Result<Vec<QualityProfile>> {
        let v = self.get_json("qualityprofile")?;
        let arr = v.as_array().ok_or_else(|| ClientError::Parse("qualityprofile reply was not an array".into()))?;
        Ok(arr.iter().map(|p| QualityProfile { id: int_or(&p["id"], 0), name: str_or(&p["name"]) }).collect())
    }

    /// Monitored toggle: GET the item, flip `monitored`, PUT it back whole
    /// (the *arr API requires the full object on PUT).
    pub fn set_monitored(&self, id: i64, monitored: bool) -> Result<LibraryItem> {
        let endpoint = format!("{}/{}", self.kind.library_endpoint(), id);
        let mut body = self.get_json(&endpoint)?;
        body.as_object_mut()
            .ok_or_else(|| ClientError::Parse("library item was not an object".into()))?
            .insert("monitored".into(), json!(monitored));
        let v = self.send_json("PUT", &endpoint, &body)?;
        Ok(parse_library_item(self.kind, &v))
    }

    // --- Commands (async; the reply is the command record) ---
    pub fn post_command(&self, name: &str, fields: Value) -> Result<Value> {
        let mut body = json!({"name": name});
        if let (Some(o), Some(f)) = (body.as_object_mut(), fields.as_object()) {
            for (k, v) in f {
                o.insert(k.clone(), v.clone());
            }
        }
        self.send_json("POST", "command", &body)
    }
    pub fn episode_search(&self, episode_ids: &[i64]) -> Result<Value> {
        self.post_command("EpisodeSearch", json!({"episodeIds": episode_ids}))
    }
    pub fn season_search(&self, series_id: i64, season_number: i64) -> Result<Value> {
        self.post_command("SeasonSearch", json!({"seriesId": series_id, "seasonNumber": season_number}))
    }
    pub fn series_search(&self, series_id: i64) -> Result<Value> {
        self.post_command("SeriesSearch", json!({"seriesId": series_id}))
    }
    pub fn missing_episode_search(&self) -> Result<Value> {
        self.post_command("MissingEpisodeSearch", json!({}))
    }
    pub fn movies_search(&self, movie_ids: &[i64]) -> Result<Value> {
        self.post_command("MoviesSearch", json!({"movieIds": movie_ids}))
    }
    pub fn album_search(&self, album_ids: &[i64]) -> Result<Value> {
        self.post_command("AlbumSearch", json!({"albumIds": album_ids}))
    }
    pub fn artist_search(&self, artist_id: i64) -> Result<Value> {
        self.post_command("ArtistSearch", json!({"artistId": artist_id}))
    }

    // --- Interactive search ---
    /// Interactive release search. Exactly one of the id params applies per
    /// service: episodeId (Sonarr), movieId (Radarr), albumId (Lidarr).
    pub fn release_search(&self, query_key: &str, id: i64) -> Result<Vec<Release>> {
        let v = self.get_json(&format!("release?{query_key}={id}"))?;
        let arr = v.as_array().ok_or_else(|| ClientError::Parse("release reply was not an array".into()))?;
        Ok(arr.iter().map(parse_release).collect())
    }
    pub fn release_search_episode(&self, episode_id: i64) -> Result<Vec<Release>> {
        self.release_search("episodeId", episode_id)
    }
    pub fn release_search_movie(&self, movie_id: i64) -> Result<Vec<Release>> {
        self.release_search("movieId", movie_id)
    }
    pub fn release_search_album(&self, album_id: i64) -> Result<Vec<Release>> {
        self.release_search("albumId", album_id)
    }

    /// Grab a release found by interactive search (`release/push` takes the
    /// release object back verbatim).
    pub fn release_push(&self, release: &Release) -> Result<Value> {
        self.send_json("POST", "release/push", &release.raw)
    }
}

pub fn parse_page<T2>(v: &Value, f: impl Fn(&Value) -> T2) -> Result<Page<T2>> {
    let records = v
        .get("records")
        .and_then(|r| r.as_array())
        .ok_or_else(|| ClientError::WrongService("answered, but with no paged records".into()))?;
    Ok(Page {
        page: int_or(&v["page"], 1).max(0) as u32,
        page_size: int_or(&v["pageSize"], 0).max(0) as u32,
        total_records: int_or(&v["totalRecords"], 0).max(0) as u32,
        records: records.iter().map(f).collect(),
    })
}

pub fn parse_queue_item(q: &Value) -> ArrQueueItem {
    let size = crate::config::num_or(&q["size"], 0.0);
    let left = crate::config::num_or(&q["sizeleft"], 0.0);
    ArrQueueItem {
        id: int_or(&q["id"], 0),
        title: str_or(&q["title"]),
        status: str_or(&q["status"]),
        tracked_state: str_or(&q["trackedDownloadState"]),
        size_bytes: size as u64,
        size_left_bytes: left as u64,
        progress_pct: if size > 0.0 { (size - left) / size * 100.0 } else { 0.0 },
        time_left: str_or(&q["timeleft"]),
        download_client: str_or(&q["downloadClient"]),
        owner_id: {
            let s = int_or(&q["seriesId"], 0);
            if s != 0 {
                s
            } else {
                let m = int_or(&q["movieId"], 0);
                if m != 0 {
                    m
                } else {
                    int_or(&q["artistId"], 0)
                }
            }
        },
        episode_id: {
            let e = int_or(&q["episodeId"], 0);
            if e == 0 {
                None
            } else {
                Some(e)
            }
        },
        album_id: {
            let a = int_or(&q["albumId"], 0);
            if a == 0 {
                None
            } else {
                Some(a)
            }
        },
    }
}

pub fn parse_missing(kind: ArrKind, v: &Value) -> MissingItem {
    match kind {
        ArrKind::Sonarr => MissingItem {
            id: int_or(&v["id"], 0),
            title: str_or(&v["title"]),
            owner_title: v.get("series").map(|s| str_or(&s["title"])).unwrap_or_default(),
            owner_id: int_or(&v["seriesId"], 0),
            detail: format!("S{:02}E{:02}", int_or(&v["seasonNumber"], 0), int_or(&v["episodeNumber"], 0)),
            air_date: str_or(&v["airDateUtc"]),
            monitored: bool_or(&v["monitored"]),
        },
        ArrKind::Radarr => MissingItem {
            id: int_or(&v["id"], 0),
            title: str_or(&v["title"]),
            owner_title: str_or(&v["title"]),
            owner_id: int_or(&v["id"], 0),
            detail: int_or(&v["year"], 0).to_string(),
            air_date: str_or(&v["digitalRelease"]).if_empty(str_or(&v["physicalRelease"])),
            monitored: bool_or(&v["monitored"]),
        },
        ArrKind::Lidarr => MissingItem {
            id: int_or(&v["id"], 0),
            title: str_or(&v["title"]),
            owner_title: v.get("artist").map(|a| str_or(&a["artistName"])).unwrap_or_default(),
            owner_id: int_or(&v["artistId"], 0),
            detail: str_or(&v["title"]),
            air_date: str_or(&v["releaseDate"]),
            monitored: bool_or(&v["monitored"]),
        },
    }
}

trait IfEmpty {
    fn if_empty(self, other: String) -> String;
}
impl IfEmpty for String {
    fn if_empty(self, other: String) -> String {
        if self.is_empty() {
            other
        } else {
            self
        }
    }
}

pub fn parse_calendar(kind: ArrKind, v: &Value) -> ArrCalendarEntry {
    match kind {
        ArrKind::Sonarr => ArrCalendarEntry {
            id: int_or(&v["id"], 0),
            title: str_or(&v["title"]),
            owner_title: v.get("series").map(|s| str_or(&s["title"])).unwrap_or_default(),
            date: str_or(&v["airDateUtc"]),
            detail: format!("S{:02}E{:02}", int_or(&v["seasonNumber"], 0), int_or(&v["episodeNumber"], 0)),
            has_file: bool_or(&v["hasFile"]),
            has_file_known: true,
            monitored: bool_or(&v["monitored"]),
        },
        ArrKind::Radarr => ArrCalendarEntry {
            id: int_or(&v["id"], 0),
            title: str_or(&v["title"]),
            owner_title: str_or(&v["title"]),
            date: str_or(&v["digitalRelease"]).if_empty(str_or(&v["physicalRelease"])).if_empty(str_or(&v["inCinemas"])),
            detail: int_or(&v["year"], 0).to_string(),
            has_file: bool_or(&v["hasFile"]),
            has_file_known: true,
            monitored: bool_or(&v["monitored"]),
        },
        ArrKind::Lidarr => ArrCalendarEntry {
            id: int_or(&v["id"], 0),
            title: str_or(&v["title"]),
            owner_title: v.get("artist").map(|a| str_or(&a["artistName"])).unwrap_or_default(),
            date: str_or(&v["releaseDate"]),
            detail: str_or(&v["title"]),
            // Lidarr's calendar payload is an AlbumResource: it carries no
            // `hasFile` field, but its `statistics` block is a real
            // file-presence signal (trackFileCount > 0 ⇒ files exist).
            // Absent statistics ⇒ false here; the UI wording for Lidarr
            // calendar rows comes from this same statistics-derived value
            // only when statistics were present (see parse_album for the
            // Option-carrying form).
            has_file: v.get("statistics").map(|s| int_or(&s["trackFileCount"], 0) > 0).unwrap_or(false),
            has_file_known: v.get("statistics").is_some(),
            monitored: bool_or(&v["monitored"]),
        },
    }
}

/// Community rating from a Servarr `ratings` object, shaped
/// `{"tmdb": {"value": 7.8, "votes": 123}, "imdb": {"value": 8.1}, ...}`
/// (any subset of sources may be present). Sources are tried in tmdb,
/// imdb, tvdb, trakt, tvMaze order; the first value > 0 wins. A missing
/// object, missing sources, and zero/non-numeric values all yield
/// `None` (unknown — never a fabricated rating).
pub fn parse_rating(v: &Value) -> Option<f32> {
    let ratings = v.get("ratings")?;
    for key in ["tmdb", "imdb", "tvdb", "trakt", "tvMaze"] {
        if let Some(n) = ratings.get(key).and_then(|r| r.get("value")).and_then(|x| x.as_f64()) {
            if n > 0.0 {
                return Some(n as f32);
            }
        }
    }
    None
}

pub fn parse_library_item(kind: ArrKind, v: &Value) -> LibraryItem {
    match kind {
        ArrKind::Sonarr => LibraryItem {
            id: int_or(&v["id"], 0),
            title: str_or(&v["title"]),
            year: {
                let y = int_or(&v["year"], 0);
                if y == 0 { None } else { Some(y) }
            },
            monitored: bool_or(&v["monitored"]),
            status: str_or(&v["status"]),
            size_bytes: v.get("statistics").map(|s| int_or(&s["sizeOnDisk"], 0)).unwrap_or(0).max(0) as u64,
            file_count: v.get("statistics").map(|s| int_or(&s["episodeFileCount"], 0)).unwrap_or(0),
            extra_count: v.get("statistics").map(|s| int_or(&s["episodeCount"], 0)).unwrap_or(0),
            quality_profile_id: int_or(&v["qualityProfileId"], 0),
            path: str_or(&v["path"]),
            external_id: int_or(&v["tvdbId"], 0).to_string(),
            custom_format_score: None,
            file_quality_name: None,
            rating: parse_rating(v),
        },
        ArrKind::Radarr => LibraryItem {
            id: int_or(&v["id"], 0),
            title: str_or(&v["title"]),
            year: {
                let y = int_or(&v["year"], 0);
                if y == 0 { None } else { Some(y) }
            },
            monitored: bool_or(&v["monitored"]),
            status: str_or(&v["status"]),
            size_bytes: v.get("movieFile").map(|f| int_or(&f["size"], 0)).unwrap_or(0).max(0) as u64,
            file_count: if bool_or(&v["hasFile"]) { 1 } else { 0 },
            extra_count: v.get("movieFile").and_then(|f| f.get("quality")).and_then(|q| q.get("quality")).map(|q| int_or(&q["id"], 0)).unwrap_or(0),
            quality_profile_id: int_or(&v["qualityProfileId"], 0),
            path: str_or(&v["path"]),
            external_id: int_or(&v["tmdbId"], 0).to_string(),
            custom_format_score: v.get("customFormatScore").map(|x| int_or(x, 0)),
            file_quality_name: v.get("movieFile").and_then(|f| f.get("quality")).and_then(|q| q.get("quality")).map(|q| str_or(&q["name"])).filter(|n| !n.is_empty()),
            rating: parse_rating(v),
        },
        ArrKind::Lidarr => LibraryItem {
            id: int_or(&v["id"], 0),
            title: str_or(&v["artistName"]),
            year: None,
            monitored: bool_or(&v["monitored"]),
            status: str_or(&v["status"]),
            size_bytes: v.get("statistics").map(|s| int_or(&s["sizeOnDisk"], 0)).unwrap_or(0).max(0) as u64,
            file_count: v.get("statistics").map(|s| int_or(&s["trackFileCount"], 0)).unwrap_or(0),
            extra_count: v.get("statistics").map(|s| int_or(&s["albumCount"], 0)).unwrap_or(0),
            quality_profile_id: int_or(&v["qualityProfileId"], 0),
            path: str_or(&v["path"]),
            external_id: str_or(&v["foreignArtistId"]),
            custom_format_score: None,
            file_quality_name: None,
            rating: parse_rating(v),
        },
    }
}

/// Parse one Lidarr AlbumResource. Track counts / file presence come from
/// the album's `statistics` block (`trackCount` / `trackFileCount`) when the
/// payload carries it; otherwise they stay `None` (unknown, not zero).
pub fn parse_album(v: &Value) -> Album {
    let stats = v.get("statistics");
    let track_count = stats.map(|s| int_or(&s["trackCount"], 0));
    let track_file_count = stats.map(|s| int_or(&s["trackFileCount"], 0));
    Album {
        id: int_or(&v["id"], 0),
        artist_id: int_or(&v["artistId"], 0),
        title: str_or(&v["title"]),
        release_date: str_or(&v["releaseDate"]),
        monitored: bool_or(&v["monitored"]),
        track_count,
        track_file_count,
        has_file: track_file_count.map(|n| n > 0),
    }
}

pub fn parse_release(v: &Value) -> Release {
    Release {
        guid: str_or(&v["guid"]),
        title: str_or(&v["title"]),
        indexer: str_or(&v["indexer"]),
        size_bytes: int_or(&v["size"], 0).max(0) as u64,
        age_hours: crate::config::num_or(&v["ageHours"], 0.0),
        quality: v.get("quality").and_then(|q| q.get("quality")).map(|q| str_or(&q["name"])).unwrap_or_default(),
        rejected: bool_or(&v["rejected"]),
        rejections: v.get("rejections").and_then(|r| r.as_array()).map(|a| a.iter().map(str_or).collect()).unwrap_or_default(),
        raw: v.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{HttpResponse, MockTransport};

    fn cfg(kind: ServiceKind) -> ServiceConfig {
        let mut c = ServiceConfig::new(kind, "nas.local");
        c.api_key = "ARRKEY".into();
        c
    }

    #[test]
    fn lidarr_uses_v1_base_sonarr_radarr_v3() {
        assert_eq!(ArrKind::Lidarr.api_base(), "api/v1");
        assert_eq!(ArrKind::Sonarr.api_base(), "api/v3");
        assert_eq!(ArrKind::Radarr.api_base(), "api/v3");
        let mock = MockTransport::new(vec![HttpResponse { status: 200, body: r#"{"version":"1.2.3","appName":"Lidarr"}"#.into() }]);
        let c = ArrClient::new(ArrKind::Lidarr, cfg(ServiceKind::Lidarr), mock);
        c.system_status().unwrap();
        let req = &c.t.recorded()[0];
        assert!(req.url.contains("/api/v1/system/status"), "url {}", req.url);
        assert!(req.headers.iter().any(|(k, v)| k == "X-Api-Key" && v == "ARRKEY"));
    }

    #[test]
    fn paged_queue_parses() {
        let body = r#"{"page":1,"pageSize":10,"totalRecords":21,"records":[{"id":5,"title":"Ep","status":"downloading","trackedDownloadState":"downloading","size":1000.0,"sizeleft":250.0,"timeleft":"00:05:00","downloadClient":"NZBGet","seriesId":3,"episodeId":9}]}"#;
        let mock = MockTransport::new(vec![HttpResponse { status: 200, body: body.into() }]);
        let c = ArrClient::new(ArrKind::Sonarr, cfg(ServiceKind::Sonarr), mock);
        let p = c.queue(1, 10).unwrap();
        assert_eq!(p.total_records, 21);
        assert_eq!(p.records[0].progress_pct, 75.0);
        assert_eq!(p.records[0].owner_id, 3);
        assert_eq!(p.records[0].episode_id, Some(9));
        assert!(c.t.recorded()[0].url.contains("page=1&pageSize=10"));
    }

    #[test]
    fn missing_sonarr_detail_label() {
        let v = json!({"id": 1, "title": "Pilot", "series": {"title": "The Show"}, "seriesId": 3, "seasonNumber": 1, "episodeNumber": 2, "airDateUtc": "2026-12-20T00:00:00Z", "monitored": true});
        let m = parse_missing(ArrKind::Sonarr, &v);
        assert_eq!(m.detail, "S01E02");
        assert_eq!(m.owner_title, "The Show");
    }

    #[test]
    fn calendar_radarr_prefers_digital_release() {
        let v = json!({"id": 2, "title": "Film", "year": 2026, "digitalRelease": "2026-12-28T00:00:00Z", "physicalRelease": "2027-01-15T00:00:00Z", "hasFile": false, "monitored": true});
        let e = parse_calendar(ArrKind::Radarr, &v);
        assert_eq!(e.date, "2026-12-28T00:00:00Z");
    }

    #[test]
    fn error_status_maps() {
        let mock = MockTransport::new(vec![HttpResponse { status: 401, body: "Unauthorized".into() }]);
        let c = ArrClient::new(ArrKind::Radarr, cfg(ServiceKind::Radarr), mock);
        assert_eq!(c.system_status().unwrap_err(), ClientError::BadCredential);
        let mock = MockTransport::new(vec![HttpResponse { status: 500, body: "boom".into() }]);
        let c = ArrClient::new(ArrKind::Radarr, cfg(ServiceKind::Radarr), mock);
        assert!(matches!(c.system_status().unwrap_err(), ClientError::HttpStatus(500, _)));
    }

    #[test]
    fn command_body_shape() {
        let mock = MockTransport::new(vec![HttpResponse { status: 201, body: r#"{"id":1,"name":"EpisodeSearch"}"#.into() }]);
        let c = ArrClient::new(ArrKind::Sonarr, cfg(ServiceKind::Sonarr), mock);
        c.episode_search(&[9, 10]).unwrap();
        let req = &c.t.recorded()[0];
        assert_eq!(req.method, "POST");
        let body: Value = serde_json::from_str(&req.body).unwrap();
        assert_eq!(body["name"], "EpisodeSearch");
        assert_eq!(body["episodeIds"], json!([9, 10]));
    }

    #[test]
    fn monitored_toggle_puts_full_object() {
        let item = r#"{"id":3,"title":"The Show","monitored":true,"tvdbId":121361,"qualityProfileId":1,"path":"/tv/show","status":"continuing","year":2024,"statistics":{"sizeOnDisk":10,"episodeFileCount":2,"episodeCount":3}}"#;
        let mock = MockTransport::new(vec![
            HttpResponse { status: 200, body: item.into() },
            HttpResponse { status: 200, body: item.replace("\"monitored\":true", "\"monitored\":false").into() },
        ]);
        let c = ArrClient::new(ArrKind::Sonarr, cfg(ServiceKind::Sonarr), mock);
        let out = c.set_monitored(3, false).unwrap();
        assert!(!out.monitored);
        let reqs = c.t.recorded();
        assert_eq!(reqs[1].method, "PUT");
        let body: Value = serde_json::from_str(&reqs[1].body).unwrap();
        assert_eq!(body["monitored"], json!(false));
        assert_eq!(body["title"], "The Show", "PUT must carry the full object");
    }

    #[test]
    fn albums_of_hits_album_endpoint_with_artist_id() {
        let body = r#"[{"id":21,"artistId":4,"title":"First Album","releaseDate":"2020-05-01T00:00:00Z","monitored":true,"statistics":{"trackCount":10,"trackFileCount":10,"sizeOnDisk":300000000}},{"id":22,"artistId":4,"title":"Second Album","releaseDate":"2022-06-01T00:00:00Z","monitored":true,"statistics":{"trackCount":12,"trackFileCount":0}}]"#;
        let mock = MockTransport::new(vec![HttpResponse { status: 200, body: body.into() }]);
        let c = ArrClient::new(ArrKind::Lidarr, cfg(ServiceKind::Lidarr), mock);
        let albums = c.albums_of(4).unwrap();
        assert_eq!(albums.len(), 2);
        assert_eq!(albums[0].title, "First Album");
        assert_eq!(albums[0].track_count, Some(10));
        assert_eq!(albums[0].has_file, Some(true));
        assert_eq!(albums[1].has_file, Some(false));
        assert!(c.t.recorded()[0].url.contains("/api/v1/album?artistId=4"), "url {}", c.t.recorded()[0].url);
    }

    #[test]
    fn album_without_statistics_has_unknown_file_state() {
        let v = json!({"id": 23, "artistId": 4, "title": "Mystery", "releaseDate": "2023-01-01T00:00:00Z", "monitored": false});
        let a = parse_album(&v);
        assert_eq!(a.track_count, None);
        assert_eq!(a.has_file, None);
    }

    #[test]
    fn radarr_library_parses_custom_format_score_and_file_quality() {
        let v = json!({"id": 7, "title": "Some Movie", "year": 2026, "monitored": true, "status": "released", "tmdbId": 555, "qualityProfileId": 1, "path": "/movies/Some Movie", "hasFile": true, "customFormatScore": 42, "movieFile": {"size": 2000000000, "quality": {"quality": {"id": 7, "name": "WEBDL-1080p"}}}});
        let item = parse_library_item(ArrKind::Radarr, &v);
        assert_eq!(item.custom_format_score, Some(42));
        assert_eq!(item.file_quality_name.as_deref(), Some("WEBDL-1080p"));
        // Sonarr payloads carry neither field.
        let s = json!({"id": 3, "title": "The Show", "year": 2024, "monitored": true, "status": "continuing", "tvdbId": 1, "qualityProfileId": 1, "path": "/tv", "statistics": {"sizeOnDisk": 1, "episodeFileCount": 1, "episodeCount": 2}});
        let item = parse_library_item(ArrKind::Sonarr, &s);
        assert_eq!(item.custom_format_score, None);
        assert_eq!(item.file_quality_name, None);
    }

    #[test]
    fn lidarr_calendar_file_state_comes_from_statistics() {
        let with = json!({"id": 22, "title": "Next Album", "artistId": 4, "artist": {"artistName": "The Band"}, "releaseDate": "2026-12-30T00:00:00Z", "monitored": true, "statistics": {"trackCount": 10, "trackFileCount": 3}});
        let e = parse_calendar(ArrKind::Lidarr, &with);
        assert!(e.has_file && e.has_file_known);
        let without = json!({"id": 22, "title": "Next Album", "artistId": 4, "artist": {"artistName": "The Band"}, "releaseDate": "2026-12-30T00:00:00Z", "monitored": true});
        let e = parse_calendar(ArrKind::Lidarr, &without);
        assert!(!e.has_file && !e.has_file_known, "absent statistics must stay unknown, not a guessed no-file");
    }

    #[test]
    fn release_parse_and_push_roundtrip() {
        let body = r#"[{"guid":"g1","title":"Rel.1080p","indexer":"Idx","size":2000000000,"ageHours":5.5,"quality":{"quality":{"name":"WEBDL-1080p"}},"rejected":false,"rejections":[],"downloadUrl":"http://idx/dl"}]"#;
        let mock = MockTransport::new(vec![
            HttpResponse { status: 200, body: body.into() },
            HttpResponse { status: 200, body: r#"{"id":1}"#.into() },
        ]);
        let c = ArrClient::new(ArrKind::Radarr, cfg(ServiceKind::Radarr), mock);
        let rels = c.release_search_movie(7).unwrap();
        assert_eq!(rels[0].quality, "WEBDL-1080p");
        assert!(c.t.recorded()[0].url.contains("release?movieId=7"));
        c.release_push(&rels[0]).unwrap();
        let push_body: Value = serde_json::from_str(&c.t.recorded()[1].body).unwrap();
        assert_eq!(push_body["guid"], "g1", "push must send the release object back verbatim");
    }

    #[test]
    fn rating_prefers_tmdb_then_imdb_then_tvdb_trakt_tvmaze() {
        let v: Value = serde_json::json!({"ratings": {"imdb": {"value": 8.1}, "tmdb": {"value": 7.8}}});
        assert_eq!(parse_rating(&v), Some(7.8));
        let v: Value = serde_json::json!({"ratings": {"tvdb": {"value": 8.9}, "imdb": {"value": 8.1}}});
        assert_eq!(parse_rating(&v), Some(8.1));
        let v: Value = serde_json::json!({"ratings": {"tvMaze": {"value": 6.4}, "trakt": {"value": 7.0}}});
        assert_eq!(parse_rating(&v), Some(7.0));
        let v: Value = serde_json::json!({"ratings": {"tvMaze": {"value": 6.4}}});
        assert_eq!(parse_rating(&v), Some(6.4));
    }

    #[test]
    fn rating_zero_and_missing_sources_are_none() {
        let v: Value = serde_json::json!({"ratings": {"tmdb": {"value": 0}, "imdb": {"value": 0.0}}});
        assert_eq!(parse_rating(&v), None);
        let v: Value = serde_json::json!({"ratings": {}});
        assert_eq!(parse_rating(&v), None);
        let v: Value = serde_json::json!({"title": "No ratings object"});
        assert_eq!(parse_rating(&v), None);
        // A zero from an earlier source must not shadow a real later one.
        let v: Value = serde_json::json!({"ratings": {"tmdb": {"value": 0}, "imdb": {"value": 8.4}}});
        assert_eq!(parse_rating(&v), Some(8.4));
    }

    #[test]
    fn library_item_carries_parsed_rating() {
        let v: Value = serde_json::json!({"id": 3, "title": "The Show", "year": 2024, "monitored": true,
            "status": "continuing", "tvdbId": 121361, "qualityProfileId": 1, "path": "/tv/The Show",
            "ratings": {"tmdb": {"value": 7.8, "votes": 42}, "imdb": {"value": 8.0}}});
        let item = parse_library_item(ArrKind::Sonarr, &v);
        assert_eq!(item.rating, Some(7.8));
        let v: Value = serde_json::json!({"id": 7, "title": "Some Movie", "year": 2026, "monitored": true,
            "status": "released", "tmdbId": 555, "qualityProfileId": 1, "path": "/movies/Some Movie"});
        let item = parse_library_item(ArrKind::Radarr, &v);
        assert_eq!(item.rating, None);
    }
}
