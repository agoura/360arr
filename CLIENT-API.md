# 360arr — Client API (pinned for Workstream B)

Workstream A deliverable, 2026-12-25. The UI (Workstream B) is built
against this document. Crate: `arr360` (Cargo package names cannot start
with a digit; the install package id / staged ELF name is `360arr`).
App location in the build tree: `apps/open/360arr/` (workspace member
`open/360arr` in `apps/Cargo.toml`).

## Ground rules for B

- **No client talks to the network directly.** Every client is generic
  over `transport::Transport`. On device, construct clients with
  `transport::NetTransport`. In tests, use `transport::MockTransport`.
- **Transport caveat (verified in violet source):** `violet::http` is
  HTTPS-only — it rejects `http://` URLs. `NetTransport` therefore uses
  `violet::http` for `https://` and a plain HTTP/1.1 exchange over
  `std::net::TcpStream` for `http://` (the NAS services are plain HTTP on
  the LAN). Both return `transport::HttpResponse { status: u16, body: String }`.
- **Credentials are config values only.** Build every client from a
  `config::ServiceConfig` the user entered on-device. Nothing in the
  crate contains a real host, key, or password.
- **All service errors are `config::ClientError`**:
  `Unreachable(String) | HttpStatus(u16, String) | BadCredential |
  Parse(String) | WrongService(String)`. Show `Display` text to the user;
  it is already plain words.
- Polling is foreground-only (scope §3): B owns the refresh loop; the
  clients are one-shot calls.

## config

```rust
pub enum ServiceKind { Sabnzbd, NzbGet, Sonarr, Radarr, Lidarr }
impl ServiceKind {
    pub fn name(&self) -> &'static str;          // "SABnzbd", "NZBGet", …
    pub fn default_port(&self) -> u16;           // 8080 / 6789 / 8989 / 7878 / 8686
    pub fn all() -> [ServiceKind; 5];
}
pub struct ServiceConfig {
    pub kind: ServiceKind, pub host: String, pub port: u16,
    pub use_tls: bool,
    pub api_key: String,      // SABnzbd + *arr
    pub username: String,     // NZBGet Control user
    pub password: String,     // NZBGet Control password
}
impl ServiceConfig {
    pub fn new(kind: ServiceKind, host: &str) -> Self;  // default port, no creds
    pub fn base_url(&self) -> String;                  // "http://host:port"
}
pub struct ServicesConfig { pub services: Vec<ServiceConfig> }  // serde; get(kind)
```

## transport

```rust
pub trait Transport {
    fn request(&self, method: &str, url: &str,
               headers: &[(String, String)], body: Option<&[u8]>)
        -> Result<HttpResponse, TransportError>;
    fn get/post/put/delete(...)  // provided helpers
}
pub struct NetTransport;             // production (see caveat above)
pub struct MockTransport;            // tests: MockTransport::new(Vec<HttpResponse>),
                                     // MockTransport::failing(TransportError), .recorded()
pub enum TransportError { Unreachable(String), Invalid(String) }
```

## sab — `SabClient<T: Transport>` (SABnzbd)

Auth: `apikey` query param on `/api?output=json`. Numerics arrive as
strings; the client parses tolerantly.

```rust
pub fn new(cfg: ServiceConfig, t: T) -> Self
pub fn version(&self) -> Result<String>                       // NO key needed — setup probe
pub fn queue(&self) -> Result<SabQueue>
pub fn full_status(&self) -> Result<SabQueue>                 // mode=fullstatus, same shape
pub fn history(&self, limit: u32) -> Result<Vec<SabHistoryItem>>
pub fn pause_all(&self) / resume_all(&self) -> Result<()>
pub fn pause_job(&self, nzo_id: &str) / resume_job(&self, nzo_id: &str) -> Result<()>
pub fn delete_job(&self, nzo_id: &str, delete_files: bool) -> Result<()>  // del_files only when true
pub fn set_job_priority(&self, nzo_id: &str, p: SabPriority) -> Result<()>
pub fn set_job_category(&self, nzo_id: &str, category: &str) -> Result<()> // mode=change_cat
pub fn set_speedlimit(&self, value: &str) -> Result<()>        // "50" = 50%, "5M" absolute, "0" off
pub fn add_url(&self, url: &str, category: Option<&str>, name: Option<&str>) -> Result<Vec<String>> // nzo_ids
pub fn categories(&self) -> Result<Vec<String>>
pub enum SabPriority { Paused(-2), Low(-1), Normal(0), High(1), Force(2) }

pub struct SabQueue { jobs: Vec<SabJob>, paused: bool, speed_bps: u64, time_left: String,
                      speed_limit: Option<String> /* raw read-back of the queue payload's
                        `speedlimit` string: a percentage ("50"), an absolute form
                        ("5M"), or None when the payload carried none/empty */,
                      size_left_bytes: u64, size_bytes: u64,
                      disk_free_bytes: u64, disk_total_bytes: u64,
                      categories: Vec<String>, version: String }
pub struct SabJob { nzo_id: String, filename: String, progress_pct: f64,
                    size_left_bytes: u64, size_bytes: u64, speed_bps: u64,
                    eta: String, time_left: String, category: String,
                    status: String, priority: String }
pub struct SabHistoryItem { nzo_id, name, status, fail_message: String,
                            size_bytes: u64, category: String, completed_unix: i64 }
```

## nzbget — `NzbGetClient<T: Transport>` (NZBGet)

JSON-RPC POST `/jsonrpc`, Basic `username:password`, positional params.
64-bit sizes reassembled from Lo/Hi exactly (`join_lo_hi` is public).

```rust
pub fn new(cfg: ServiceConfig, t: T) -> Self
pub fn version(&self) -> Result<String>
pub fn status(&self) -> Result<NzbGetStatus>
pub fn list_groups(&self) -> Result<Vec<NzbGetGroup>>
pub fn history(&self, hidden: bool) -> Result<Vec<NzbGetHistoryItem>>
pub fn edit_queue(&self, action: EditAction, ids: &[i64]) -> Result<bool>
pub fn pause_download(&self) / resume_download(&self) -> Result<bool>
pub fn set_rate_kbps(&self, kbps: u32) -> Result<bool>   // NZBGet's own unit; 0 = off
pub fn append_url(&self, name: &str, url: &str, category: &str,
                  priority: i64, add_paused: bool) -> Result<i64>  // new NZBID

pub enum EditAction { Pause, Resume, Delete, MoveTop, MoveBottom,
                      SetPriority(i64), SetCategory(String) }  // owns its string (Workstream C):
                      // categories are runtime values — typed by the user or read
                      // off the live queue — never compile-time literals.
pub struct NzbGetStatus { version: String /* always "" from status(); use version() */,
                          download_paused: bool, download_rate_bps: u64,
                          rate_limit_bps: u64, remaining_bytes: u64,
                          downloaded_bytes: u64, free_disk_bytes: u64, queue_count: u32 }
pub struct NzbGetGroup { id: i64, name, category, status: String, progress_pct: f64,
                         file_size_bytes: u64, remaining_bytes: u64, downloaded_bytes: u64,
                         rate_bps: u64, eta_seconds: Option<u64>, priority: i64 }
pub struct NzbGetHistoryItem { id: i64, name, category, status, detail: String,
                               file_size_bytes: u64, downloaded_bytes: u64 }
pub fn join_lo_hi(lo: i64, hi: i64) -> u64
```

Note: NZBGet's `listgroups` carries no per-group rate for queued groups;
`rate_bps`/`eta_seconds` are filled only when the group reports a rate.

## arr — `ArrClient<T: Transport>` (Sonarr / Radarr / Lidarr)

One client, parameterised: `ArrKind::api_base()` is `api/v3` for
Sonarr/Radarr and **`api/v1` for Lidarr** — never hard-code the base.
Auth: `X-Api-Key` header.

```rust
pub fn new(kind: ArrKind, cfg: ServiceConfig, t: T) -> Self
pub fn system_status(&self) -> Result<ArrSystemStatus>   // { version, app_name, is_production }
pub fn health(&self) -> Result<Vec<HealthItem>>          // { source, kind, message, wiki_url }
pub fn queue(&self, page: u32, page_size: u32) -> Result<Page<ArrQueueItem>>
pub fn wanted_missing(&self, page: u32, page_size: u32) -> Result<Page<MissingItem>>
pub fn wanted_cutoff(&self, page: u32, page_size: u32) -> Result<Page<MissingItem>>
pub fn calendar(&self, start_iso: &str, end_iso: &str) -> Result<Vec<ArrCalendarEntry>>
pub fn library(&self) -> Result<Vec<LibraryItem>>        // series | movie | artist (unpaged array)
pub fn library_item(&self, id: i64) -> Result<LibraryItem>
pub fn seasons_of(&self, series_json: &Value) -> Vec<Season>   // Sonarr drill-down helper
pub fn episodes(&self, series_id: i64) -> Result<Vec<Episode>> // Sonarr
pub fn albums_of(&self, artist_id: i64) -> Result<Vec<Album>>  // Lidarr: GET album?artistId=<id> (api/v1)
pub fn lookup(&self, term: &str) -> Result<Vec<LookupItem>>
pub fn add(&self, item: &LookupItem, opts: &AddOptions) -> Result<LibraryItem>
pub fn root_folders(&self) -> Result<Vec<RootFolder>>
pub fn quality_profiles(&self) -> Result<Vec<QualityProfile>>
pub fn set_monitored(&self, id: i64, monitored: bool) -> Result<LibraryItem> // GET + full-object PUT
// commands (async — POST returns the command record; show "search started")
pub fn post_command(&self, name: &str, fields: Value) -> Result<Value>
pub fn episode_search(&self, episode_ids: &[i64]) / season_search(series_id, season_number)
     / series_search(series_id) / missing_episode_search()
     / movies_search(&[i64]) / album_search(&[i64]) / artist_search(artist_id) -> Result<Value>
// interactive search
pub fn release_search_episode(episode_id) / release_search_movie(movie_id)
     / release_search_album(album_id) -> Result<Vec<Release>>
pub fn release_push(&self, release: &Release) -> Result<Value>  // sends release.raw back verbatim

pub struct Page<T> { page, page_size, total_records: u32, records: Vec<T> }
pub struct ArrQueueItem { id, title, status, tracked_state, size_bytes, size_left_bytes,
                          progress_pct, time_left, download_client, owner_id,
                          episode_id: Option<i64>, album_id: Option<i64> }
pub struct MissingItem { id, title, owner_title, owner_id, detail /* "S01E02" | year | album */,
                         air_date, monitored }
pub struct ArrCalendarEntry { id, title, owner_title, date /* ISO */, detail, has_file,
                         has_file_known /* Lidarr: derived from album statistics.trackFileCount,
                           known only when statistics present */, monitored }
pub struct Album { id, artist_id, title, release_date, monitored,
                   track_count: Option<i64> /* statistics.trackCount */,
                   track_file_count: Option<i64> /* statistics.trackFileCount */,
                   has_file: Option<bool> /* Some(track_file_count > 0) when statistics present */ }
pub struct LibraryItem { id, title, year: Option<i64>, monitored, status, size_bytes,
                         file_count, extra_count, quality_profile_id, path, external_id,
                         custom_format_score: Option<i64> /* Radarr customFormatScore; None otherwise */,
                         file_quality_name: Option<String> /* Radarr movieFile.quality.quality.name; None otherwise */ }
pub struct Release { guid, title, indexer, size_bytes, age_hours, quality,
                     rejected, rejections: Vec<String>, raw: Value }
pub struct AddOptions { root_folder_path: String, quality_profile_id: i64, monitored: bool,
                        monitor_option: Option<String>, search_option: Option<String> }
```

Lidarr add: the client inserts `metadataProfileId: 1` when the lookup
body lacks one — B should surface the metadata profile choice in the add
form in a later release (v1.0 uses the default).

## model helpers added by Workstream C

```rust
pub fn sab_limit_from_readback(raw: Option<&str>) -> Option<u32>  // "50"/"50%" -> Some(50); "5M" -> None
pub fn sab_readback_limit_words(raw: Option<&str>) -> String      // "No limit" | "50% of line speed" | "5M limit"
pub fn album_line(a: &Album) -> String  // title + file state in words (only when known) + tracks + release date
```

## combined — pure merges for the Downloads / Calendar tabs

```rust
pub fn merge_downloads(sab: &[SabJob], nzbget: &[NzbGetGroup]) -> Vec<CombinedJob>
pub fn combined_totals(&[CombinedJob]) -> CombinedTotals { job_count, total_speed_bps, total_left_bytes }
pub fn merge_calendar(sonarr: &[ArrCalendarEntry], radarr: &[ArrCalendarEntry],
                      lidarr: &[ArrCalendarEntry]) -> Vec<CombinedCalendarEntry>

pub struct CombinedJob { owner: DownloadOwner /* Sabnzbd | NzbGet, .name() -> "SABnzbd"/"NZBGet" */,
                         owner_id: String /* route actions back to this client + id */,
                         name, category, status, progress_pct,
                         size_left_bytes, size_bytes, speed_bps, eta_seconds: Option<u64> }
pub struct CombinedCalendarEntry { source: ServiceKind /* Sonarr|Radarr|Lidarr */, entry: ArrCalendarEntry }
```

`merge_downloads` puts actively-downloading jobs first (stable within
state). Route every per-job action by `owner` — that is the combined-view
contract (scope §8.1 / PROGRESS census).

## probe — setup wizard

```rust
pub fn probe_service(cfg: &ServiceConfig) -> ProbeResult          // NetTransport
pub fn probe_service_with<T: Transport>(cfg: &ServiceConfig, t: T) -> ProbeResult
pub fn classify(Result<String, ClientError>) -> ProbeResult       // pure mapping
pub enum ProbeResult { Connected { version: String }, Refused(ProbeReason) }
pub enum ProbeReason { Unreachable, BadCredential, WrongService, ServiceError(String) }
impl ProbeReason { pub fn words(&self, kind: ServiceKind) -> String }  // show verbatim in setup
```

SABnzbd probing is two-step (unauthenticated `version`, then a keyed
queue call) so "service is there" and "key works" fail separately.
NZBGet probing requires the authenticated `status` call to succeed.

## Build & test (verified on the QC Rig, 2026-12-25)

Host tests (unit + fixture integration):

```sh
cd ~/violetos-360arr/apps
cargo test -p arr360                                   # 38 unit tests
python3 ~/360arr-fixtures/fixture_servers.py &         # fixtures on 28080/26789/28989/27878/28686
ARR360_FIXTURE_TEST=1 cargo test -p arr360 --test fixture_integration   # 1 integration test
```

Cross-compile the device ELF (standalone route; system clang + the
repo's prebuilt musl sysroot + rust-lld — no `aarch64-linux-musl-gcc`
exists on the Rig):

```sh
cd ~/violetos-360arr/apps
SYSROOT=$HOME/violetos-360arr/build/open-toolchain/aarch64/sysroot
LLD=$HOME/.rustup/toolchains/1.91.1-x86_64-unknown-linux-gnu/lib/rustlib/x86_64-unknown-linux-gnu/bin/rust-lld
CC_aarch64_unknown_linux_musl="clang --target=aarch64-linux-musl --sysroot=$SYSROOT" \
AR_aarch64_unknown_linux_musl=llvm-ar \
CFLAGS_aarch64_unknown_linux_musl="--target=aarch64-linux-musl --sysroot=$SYSROOT -march=armv8-a -mcpu=cortex-a53 -mno-outline-atomics" \
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=$LLD \
RUSTFLAGS="-C linker-flavor=ld.lld -C target-cpu=cortex-a53 -C target-feature=-outline-atomics" \
cargo build -p arr360 --release --target aarch64-unknown-linux-musl
# → target/aarch64-unknown-linux-musl/release/arr360  (crate/bin name arr360)
# stage as: 360arr-aarch64.elf
```

Verified output: ELF 64-bit ARM aarch64, statically linked, stripped,
1,839,528 bytes, sha256
`6c4e78593c53fe278e658f021a4d200b045fca7d74b5713a50aaeca1d25a0f6a`
(mirrored at `~/workspace/360arr/360arr-aarch64.elf`).
