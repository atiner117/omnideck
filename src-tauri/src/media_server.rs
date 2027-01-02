// OmniDeck — media-server integration (Jellyfin-first; NOTES-DEEPDIVE-MEDIA-SERVER.md).
//
// Talks to the server's HTTP API to browse libraries and fetch posters, and hands playback
// to a real player (mpv direct-stream for 4K hwdec, or the desktop client). It does NOT
// re-implement Jellyfin's UI or scan local files — the server already solved metadata,
// resume points, and art.
//
// Configuration resolves in order:
//   1. the `[media_server]` table in config.toml (kind/url/token, Jellyfin only for now)
//   2. jellyfin-mpv-shim's pairing file (~/.config/jellyfin-mpv-shim/cred.json) — if the
//      user already paired the shim, OmniDeck adopts the same server + token, zero setup.
//
// Secrets: the token lives in config.toml (same plaintext, single-user posture as
// steamgriddb_key), is sent as an `Authorization: MediaBrowser Token="…"` header (never in a
// URL) and is NEVER logged or echoed to the webview (get_config blanks it; posters go through
// the rooted omnideck:// protocol so the frontend never sees an authenticated URL). mpv reads
// the same header from an owner-only file (`mpv_login_file`), so the token is neither on its
// command line, where every process list shows it, nor in its log/OSD/IPC, watch-later state
// or the server's access log.
//
// That header is the only login Jellyfin 12 accepts: `X-Emby-Token`, `api_key=` and the `Emby`
// scheme are legacy there and off by default. 10.x takes it as well.
use reqwest::header::{HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use crate::tracks::Film;

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct MediaLibrary {
    pub id: String,
    pub name: String,
    pub kind: String, // Jellyfin CollectionType: "movies" | "tvshows" | "music" | ...
}

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct MediaItem {
    pub id: String,
    pub name: String,
    pub kind: String, // "Movie" | "Series" | "Season" | "Episode" | ...
    pub overview: Option<String>,
    pub played_pct: Option<f64>,
    pub runtime_mins: Option<u64>,
    pub series: Option<String>, // parent series name for episodes
    /// Resume point in whole seconds (UserData.PlaybackPositionTicks). None = start from the
    /// top, so "does this have a resume point" is one null-check on the frontend.
    pub position_secs: Option<u64>,
    /// UserData.Played — the server's fully-watched flag, for the ✓ marker on browse rows.
    pub played: Option<bool>,
    /// BaseItemDto.IsFolder — the server's OWN answer to "is this a container". The frontend
    /// used to infer that from a hard-coded `Type` allowlist, which is the wrong shape: an
    /// unlisted container kind (MusicAlbum, Playlist, UserView, …) fell through as playable,
    /// so Enter handed a folder id to mpv and W offered to mark a whole container watched —
    /// the exact thing `toggleWatched` documents it must never do. None = the server didn't
    /// say, and the frontend falls back to the name list.
    pub is_folder: Option<bool>,
    /// Season and episode number of an episode, as far as the server knows them.
    pub season: Option<u32>,
    pub episode: Option<u32>,
}

/// One `browse` request's page size, and the most items one folder shows. The cap is far
/// above any real library folder; it only bounds a server whose `TotalRecordCount` is wrong.
const BROWSE_PAGE: usize = 500;
const BROWSE_MAX: usize = 20_000;

/// Jellyfin ticks (100 ns each) → whole seconds, rounding down. Sub-second precision is
/// noise for a resume point and mpv's `--start` is happier with an integer.
fn ticks_to_secs(ticks: u64) -> u64 {
    ticks / 10_000_000
}

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct MediaSections {
    pub server_name: String,
    pub resume: Vec<MediaItem>,
    /// The next episode of every show someone is in the middle of.
    pub next_up: Vec<MediaItem>,
    pub latest: Vec<MediaItem>,
    pub libraries: Vec<MediaLibrary>,
}

/// `[media_server]` in config.toml. Empty kind/url = unconfigured (shim fallback applies).
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct MediaServerConfig {
    pub kind: String,  // "" | "jellyfin"  (emby/plex are future impls of the same shape)
    pub url: String,   // http(s)://host[:port]
    pub token: String, // a user's access token or a Jellyfin API key; blanked over IPC
    /// Whose library to show. Only needed when `token` is an API key: a key belongs to no
    /// user, so the server cannot tell us. It is the `userId=` in the address bar when you
    /// open the user under Dashboard > Users.
    pub user_id: String,
    pub prefer_mpv: bool,
    /// Extra mpv flags for direct-play, e.g. `["--include=~/.config/jellyfin-mpv-shim/mpv.conf"]`
    /// to reuse an existing profile set (VapourSynth interpolation/denoise, keybinds).
    /// When set, OmniDeck stops passing its own `--hwdec` so the config's choice rules
    /// (VapourSynth filters need `hwdec=auto-copy`; a CLI `--hwdec` would override it),
    /// and the auto-generated profile set below is not used.
    pub mpv_args: Vec<String>,
    /// Use OmniDeck's generated display-aware profile set (media_profiles.rs) when
    /// `mpv_args` is empty and mpv has VapourSynth. Default true; false = bare launch.
    pub auto_profiles: bool,
    /// Force mpv's audio output samplerate (Hz) in the generated profile set — e.g. 96000 for
    /// a fixed-rate DAC or LDAC headphones. 0 (default) leaves mpv's native rate (bit-perfect;
    /// forcing a rate resamples everything, so only set it when your gear wants a fixed rate).
    pub audio_samplerate: u32,
    /// Display refresh rate (Hz) to bake into the generated profiles and pass as
    /// `--display-fps-override`, for when OmniDeck can't detect it — i.e. daily use *outside*
    /// the gamescope session, where the RandR probe is unavailable and the profiles would
    /// otherwise fall back to 60. 0 (default) = auto-detect from the session's RandR mode.
    pub display_fps: f64,
    /// Artwork disk-cache budget in MB (artwork_cache.rs LRU sweep). 0 (default) = 200 MB.
    pub art_cache_mb: u64,
}

/// Manual impl (not derived): `auto_profiles` must default ON — the derive would pick
/// `false`, silently disabling the feature for every config that doesn't mention it.
/// (`audio_samplerate`/`display_fps` default to 0 = "leave it alone", which the derive
/// would also give, but they ride along here to keep the whole default in one place.)
impl Default for MediaServerConfig {
    fn default() -> Self {
        Self {
            kind: String::new(),
            url: String::new(),
            token: String::new(),
            user_id: String::new(),
            prefer_mpv: false,
            mpv_args: Vec::new(),
            auto_profiles: true,
            audio_samplerate: 0,
            display_fps: 0.0,
            art_cache_mb: 0,
        }
    }
}

impl MediaServerConfig {
    /// Same posture as Settings::normalize — enum-check + URL-scheme-check hand-edited values.
    pub fn normalize(&mut self) {
        if !matches!(self.kind.as_str(), "" | "jellyfin") {
            self.kind.clear();
        }
        if !self.url.is_empty()
            && !self.url.starts_with("https://")
            && !self.url.starts_with("http://")
        {
            self.url.clear();
        }
        // Flags only — a bare word here would be handed to mpv as a filename/URL.
        self.mpv_args.retain(|a| a.starts_with("--"));
    }
}

pub struct JellyfinServer {
    base: String,
    /// The whole `Authorization` value. Marked sensitive, so its Debug output is hidden.
    auth: HeaderValue,
    /// Where the server really answers, when `base` turned out to redirect (http to https).
    /// mpv gets this one: it drops the login on a redirect to another port.
    direct_base: OnceLock<String>,
    user_id: OnceLock<String>, // resolved lazily via /Users/Me; only SUCCESSES are cached
    preknown_user: Option<String>,
}

/// A syntactically-valid Jellyfin item id: non-empty, length-bounded, and only the characters
/// real ids use (hex GUIDs, occasionally dashed). Rejects anything that could alter the request
/// path or query (`/`, `?`, `&`, `.`) — the Tauri media commands accept arbitrary frontend
/// strings, and these ids are interpolated straight into URLs.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The login header for `token`, or None if this cannot be a Jellyfin token (they are hex).
/// The charset is what keeps it a single value in the header and in mpv's comma-separated list.
fn auth_header(token: &str) -> Option<HeaderValue> {
    let ok = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
    if token.is_empty() || !token.bytes().all(ok) {
        return None;
    }
    let mut value = HeaderValue::from_str(&format!("MediaBrowser Token=\"{token}\"")).ok()?;
    value.set_sensitive(true);
    Some(value)
}

/// Cached resolution: outer `None` = "not resolved yet / invalidated", inner `None` =
/// "resolved to unconfigured". A `RwLock` (not `OnceLock`) so `invalidate()` can drop the
/// cache when config.toml is saved — the frontend probes `media_available` at mount, and a
/// `OnceLock` would pin that first `None` until restart even after the user configures
/// Jellyfin in the UI.
static SERVER: RwLock<Option<Option<Arc<JellyfinServer>>>> = RwLock::new(None);

/// The currently-resolved server (config first, then shim pairing), or None. Re-resolves
/// lazily after `invalidate()`.
pub fn server() -> Option<Arc<JellyfinServer>> {
    // Poison-tolerant (`into_inner`), like every other lock in the codebase: one panic
    // inside a holder must degrade to a re-resolve, not wedge the media subsystem with
    // a poisoned-lock panic for the rest of the process lifetime.
    if let Some(cached) = SERVER.read().unwrap_or_else(|e| e.into_inner()).clone() {
        return cached;
    }
    // Resolve outside the lock (config + shim file I/O); a racing thread may resolve too —
    // get_or_insert keeps whichever landed first, both read the same config.
    let resolved = resolve();
    SERVER.write().unwrap_or_else(|e| e.into_inner()).get_or_insert(resolved).clone()
}

/// Drop the cached resolution so the next `server()` call re-reads config.toml / the shim
/// pairing. Called after every config save (config::mutate_and_save).
pub fn invalidate() {
    *SERVER.write().unwrap_or_else(|e| e.into_inner()) = None;
}

fn resolve() -> Option<Arc<JellyfinServer>> {
    let ms = crate::config::load_or_create().media_server;
    if ms.kind == "jellyfin" && !ms.url.is_empty() && !ms.token.is_empty() {
        let user = Some(ms.user_id.trim().to_string()).filter(|u| !u.is_empty());
        let srv = JellyfinServer::new(&ms.url, ms.token.trim(), user);
        if srv.is_none() {
            tracing::warn!("media: [media_server] token has characters no Jellyfin token has");
        }
        return srv.map(Arc::new);
    }
    shim_pairing().map(Arc::new)
}

/// Adopt jellyfin-mpv-shim's pairing (address + user AccessToken + UserId). The file is a
/// JSON array of servers; we take the first one marked connected (or just the first).
fn shim_pairing() -> Option<JellyfinServer> {
    let path = crate::config::config_base()?.join("jellyfin-mpv-shim/cred.json");
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    let servers = v.as_array()?;
    let s = servers
        .iter()
        .find(|s| s.get("connected").and_then(|c| c.as_bool()).unwrap_or(false))
        .or_else(|| servers.first())?;
    let base = s.get("address")?.as_str()?;
    if !base.starts_with("http") {
        return None;
    }
    let user = s.get("UserId").and_then(|u| u.as_str()).map(str::to_string);
    let srv = JellyfinServer::new(base, s.get("AccessToken")?.as_str()?, user)?;
    tracing::info!("media: adopted jellyfin-mpv-shim pairing for {}", srv.base);
    Some(srv)
}

impl JellyfinServer {
    fn new(base: &str, token: &str, preknown_user: Option<String>) -> Option<Self> {
        Some(JellyfinServer {
            base: base.trim_end_matches('/').to_string(),
            auth: auth_header(token)?,
            direct_base: OnceLock::new(),
            user_id: OnceLock::new(),
            preknown_user,
        })
    }

    async fn get(&self, path: &str) -> Result<serde_json::Value, String> {
        let resp = self.send(reqwest::Method::GET, path).await?;
        match resp.status().as_u16() {
            200..=299 => {}
            401 => {
                return Err("media server: login refused (HTTP 401). The token is wrong or was revoked".into())
            }
            // What Jellyfin answers here for a key without a user, in every version.
            400 if path == "/Users/Me" => {
                return Err("media server: this token is an API key, which belongs to no user. Set user_id in [media_server] as well".into())
            }
            _ => {
                tracing::warn!("media server: HTTP {} on {path}", resp.status());
                return Err(format!("media server: it answered with an error (HTTP {})", resp.status()));
            }
        }
        resp.json().await.map_err(|e| format!("media server: bad JSON: {e}"))
    }

    /// A request with one retry on a *transient* network error (connect/timeout) — a living-room
    /// box's wifi/DNS can blip, and a single retry turns a spurious empty section into a normal
    /// load. HTTP status errors are deterministic and are NOT retried.
    ///
    /// Retrying, and repeating the verb behind a redirect (`http::server_send`), is only safe
    /// because every verb this sends is idempotent: GET reads, and `PlayedItems` POST/DELETE set
    /// an *absolute* watched state rather than incrementing a counter, so a replayed request
    /// lands on the same result. Keep that true of anything added here — a non-idempotent verb
    /// would be double-applied by the retry.
    async fn send(&self, method: reqwest::Method, path: &str) -> Result<reqwest::Response, String> {
        let url = format!("{}{path}", self.base);
        let once = || crate::http::server_send(method.clone(), &url, &self.auth, HeaderMap::new());
        let resp = match once().await {
            Err(e) if e.is_transient() => {
                tracing::debug!("media server: transient error on {url}, retrying once: {e:?}");
                once().await
            }
            r => r,
        }
        .map_err(|e| {
            tracing::warn!("media server: {url}: {e:?}");
            e.to_string()
        })?;
        if let Some(b) = resp.url().as_str().strip_suffix(path).filter(|b| *b != self.base) {
            let _ = self.direct_base.set(b.to_string());
        }
        Ok(resp)
    }

    async fn user(&self) -> Result<String, String> {
        // The user id is interpolated into request paths exactly like item ids, and it
        // arrives from outside (config.toml / the shim's cred.json / the server's own
        // /Users/Me answer) — gate it with the same charset check as valid_id so a value
        // containing `/` or `?` can't reshape a path, least of all PlayedItems' mutating one.
        if let Some(u) = &self.preknown_user {
            if !valid_id(u) {
                return Err("media server: configured user id is not a valid Jellyfin id".into());
            }
            return Ok(u.clone());
        }
        if let Some(u) = self.user_id.get() {
            return Ok(u.clone()); // only ever cached on success, so this is never a poisoned None
        }
        let me = self.get("/Users/Me").await?;
        let id = me
            .get("Id")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .ok_or_else(|| "media server: couldn't resolve user".to_string())?;
        if !valid_id(&id) {
            return Err("media server: /Users/Me returned an invalid user id".into());
        }
        let _ = self.user_id.set(id.clone()); // cache the success; a transient failure isn't sticky
        Ok(id)
    }

    pub async fn sections(&self) -> Result<MediaSections, String> {
        let user = self.user().await?;
        // The five fetches are independent — run them concurrently instead of stacking
        // five serial LAN round-trips on every media-screen open. join! (not try_join!):
        // resume/latest/server-name degrade per-section below; only Views failing fails
        // the whole screen.
        let views_url = format!("/Users/{user}/Views");
        let resume_url =
            format!("/Users/{user}/Items/Resume?Limit=12&MediaTypes=Video&Fields=Overview");
        let latest_url =
            format!("/Users/{user}/Items/Latest?Limit=16&IncludeItemTypes=Movie,Series");
        // An episode that was started is in Continue Watching already.
        let next_url = format!("/Shows/NextUp?UserId={user}&Limit=12&Fields=Overview&EnableResumable=false");
        let (views, resume_res, next_res, latest_res, info_res) = tokio::join!(
            self.get(&views_url),
            self.get(&resume_url),
            self.get(&next_url),
            self.get(&latest_url),
            self.get("/System/Info/Public"),
        );
        let views = views?;
        let libraries = views["Items"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| {
                        let kind = v["CollectionType"].as_str().unwrap_or("").to_string();
                        // v1 is video-shaped: skip music/playlist views (their tiles still exist).
                        if !matches!(kind.as_str(), "movies" | "tvshows" | "homevideos" | "") {
                            return None;
                        }
                        Some(MediaLibrary {
                            id: v["Id"].as_str()?.to_string(),
                            name: v["Name"].as_str()?.to_string(),
                            kind,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        // A failed row degrades to empty rather than failing the whole screen, but it's LOGGED
        // now (was silently indistinguishable from a genuinely empty library) and the get()
        // retry above already absorbs a single transient blip.
        let resume = match resume_res {
            Ok(v) => items_of(&v["Items"]),
            Err(e) => {
                tracing::warn!("media: Continue Watching unavailable ({e}) — showing none");
                Vec::new()
            }
        };
        let next_up = match next_res {
            Ok(v) => items_of(&v["Items"]),
            Err(e) => {
                tracing::warn!("media: Next Up unavailable ({e}) — showing none");
                Vec::new()
            }
        };
        let latest = match latest_res {
            Ok(v) => items_of(&v), // /Latest returns a bare array
            Err(e) => {
                tracing::warn!("media: Latest unavailable ({e}) — showing none");
                Vec::new()
            }
        };
        let name = info_res
            .ok()
            .and_then(|v| v["ServerName"].as_str().map(str::to_string))
            .unwrap_or_else(|| "Jellyfin".into());
        Ok(MediaSections { server_name: name, resume, next_up, latest, libraries })
    }

    /// Children of a library or series/season — one call covers every drill-down level.
    pub async fn browse(&self, parent: &str) -> Result<Vec<MediaItem>, String> {
        if !valid_id(parent) {
            return Err("invalid item id".into());
        }
        let user = self.user().await?;
        // Non-recursive keeps the natural hierarchy (Series → Seasons → Episodes) and
        // matches how Jellyfin's own clients browse.
        //
        // Paged: one request of `Limit=500` used to be the whole answer, so a library of 1200
        // films silently ended at the 500th title with nothing to say more existed. Ask page
        // after page until the server's own `TotalRecordCount` is reached. A server that
        // leaves the count out gets one page, as before; a short or empty page ends the walk
        // too, so a count that lies can't loop, and `BROWSE_MAX` bounds the worst case.
        let (mut out, mut start) = (Vec::new(), 0usize);
        // A list that shifts between two pages (a title added while loading, equal sort names
        // at a page edge) sends one item twice. The page keys its rows by id, and a duplicate
        // key makes the whole folder fail to render, so each id is kept once.
        let mut seen = std::collections::HashSet::new();
        loop {
            let v = self
                .get(&format!(
                    "/Users/{user}/Items?ParentId={parent}&SortBy=SortName&Fields=Overview&StartIndex={start}&Limit={BROWSE_PAGE}"
                ))
                .await?;
            // Count what the server sent, not what survived items_of's filter: StartIndex is
            // the server's position, and a dropped malformed row must not make us re-ask.
            let got = v["Items"].as_array().map_or(0, Vec::len);
            start += got;
            out.extend(items_of(&v["Items"]).into_iter().filter(|i| seen.insert(i.id.clone())));
            let total = v["TotalRecordCount"].as_u64().unwrap_or(0) as usize;
            if got < BROWSE_PAGE || start >= total.min(BROWSE_MAX) {
                if total > BROWSE_MAX {
                    tracing::warn!("media: folder {parent} has {total} items; showing the first {BROWSE_MAX}");
                    out.truncate(BROWSE_MAX);
                }
                return Ok(out);
            }
        }
    }

    /// Mark an item watched (`played = true`) or unwatched on the server — Jellyfin's
    /// `PlayedItems`: POST sets the flag, DELETE clears it. Both set an absolute state, so
    /// the transport retry above can't double-apply and a double press from the couch lands
    /// exactly where the label promised.
    ///
    /// Marking watched also clears the item's server-side resume point (this is Jellyfin's
    /// behaviour, not ours) — that's the expected meaning of "I'm done with this", but it is
    /// why this is gated to a single playable item and not a whole series: un-marking
    /// restores the flag, never the positions.
    ///
    /// That gate used to live only in the frontend row model, which made it a *convention*
    /// rather than a rule — the CLI, a new Tauri command, or any future Rust caller could
    /// hand a series/season id straight to `PlayedItems` and silently wipe the resume point
    /// of every episode under it. So the rule is enforced here, on the one code path every
    /// caller shares: ask the server what the item actually is before mutating it.
    pub async fn set_played(&self, id: &str, played: bool) -> Result<(), String> {
        if !valid_id(id) {
            return Err("invalid item id".into());
        }
        let user = self.user().await?;
        // One extra LAN round-trip per toggle, deliberately: this is the only destructive
        // shape this API has, and it is *irreversible* (un-marking restores the Played flag,
        // never the positions it cleared). Fail closed if the probe fails — a server that
        // can't answer a GET wouldn't have applied the POST either, so this costs no
        // behaviour we would otherwise have had. Not on the rAF/input path (NOTES-PERFORMANCE).
        let item = self.get(&format!("/Users/{user}/Items/{id}")).await?;
        if is_container(&item) {
            let kind = item.get("Type").and_then(|t| t.as_str()).unwrap_or("folder");
            return Err(format!(
                "media server: refusing to change watch state on a {kind} — marking a container watched clears the resume point of everything inside it, and that can't be undone. Mark the individual episode/movie instead."
            ));
        }
        let (method, path) = played_request(&user, id, played);
        let resp = self.send(method, &path).await?;
        if !resp.status().is_success() {
            return Err(format!("media server: HTTP {} marking watched", resp.status()));
        }
        // Jellyfin answers PlayedItems with the item's UserItemDataDto, whose `Played`
        // field is the authoritative outcome — and deployments exist where the route
        // answers 200 without applying (jellyfin#8168). The optimistic ✓ upstream can
        // only roll back on an Err, so when the body is parseable, hold the server to
        // its word; an empty or non-JSON body still counts as success (be lenient with
        // Emby-lineage servers that answer 204).
        if let Ok(v) = resp.json::<serde_json::Value>().await {
            if let Some(got) = v.get("Played").and_then(|p| p.as_bool()) {
                if got != played {
                    return Err(format!(
                        "media server: acknowledged the request but reports Played={got} (expected {played})"
                    ));
                }
            }
        }
        Ok(())
    }

    /// One item by id, as the server sees it *now* — watched flag and resume point included.
    /// `set_played` can only report what the response body said; this re-reads the item, which
    /// is how `omnideck watched` proves a change actually landed (and the only way to observe
    /// the mark-watched path headlessly — the couch UI is the only other caller of it).
    pub async fn item(&self, id: &str) -> Result<MediaItem, String> {
        if !valid_id(id) {
            return Err("invalid item id".into());
        }
        let user = self.user().await?;
        // This route answers with a bare BaseItemDto, not an `Items` envelope — wrap it in a
        // one-element array so the field mapping stays in items_of instead of being duplicated.
        let v = self.get(&format!("/Users/{user}/Items/{id}")).await?;
        items_of(&serde_json::Value::Array(vec![v]))
            .pop()
            .ok_or_else(|| format!("media server: no usable item data for {id}"))
    }

    /// Direct-play URL for mpv. `static=true` asks the server for the untranscoded file —
    /// the whole point: mpv + hwdec does the 4K work, not a server transcode. Carries NO
    /// credential: the caller sends `auth()` or gives mpv `mpv_login_file()` with it.
    pub fn stream_url(&self, id: &str) -> String {
        let base = self.direct_base.get().unwrap_or(&self.base);
        format!("{base}/Videos/{id}/stream?static=true")
    }

    /// The `Authorization` value for a request to this server. Don't log it.
    pub fn auth(&self) -> &HeaderValue {
        &self.auth
    }

    /// Write the login for mpv to an owner-only file and return its path, for `--include`.
    /// On the command line every process list and pasted diagnostics would show the token.
    /// The file goes to the runtime directory (memory, gone at logout), or next to config.toml,
    /// which holds the same secret with the same mode.
    pub fn mpv_login_file(&self) -> Result<PathBuf, String> {
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|d| d.is_dir())
            .or_else(|| Some(crate::config::config_base()?.join("omnideck")))
            .ok_or("no place for mpv's login file")?;
        self.write_mpv_login(&dir.join("omnideck-mpv-login.conf"))
    }

    /// mpv waits and goes on when the server restarts under a running film: about a minute, with
    /// growing pauses. mpv 0.42 fetches with curl by default, which tries five times within a
    /// millisecond and ends the film. An option an older mpv does not know is skipped in a file.
    /// Not `reconnect_on_network_error`: that would also hold up the message about a dead server.
    const MPV_RECONNECT: &'static str = "curl-enabled=no\nstream-lavf-o-append=reconnect_delay_max=31\n";

    fn write_mpv_login(&self, path: &Path) -> Result<PathBuf, String> {
        let auth = self.auth.to_str().map_err(|e| e.to_string())?;
        let text = format!("{}http-header-fields=Authorization: {auth}\n", Self::MPV_RECONNECT);
        crate::config::write_atomic_with(path, text.as_bytes(), crate::config::WriteMode::Sealed)
            .map_err(|e| format!("could not write mpv's login file: {e}"))?;
        Ok(path.to_path_buf())
    }

    /// The server base URL (scheme://host[:port], no trailing slash) — the trust anchor
    /// for `commands::get_artwork`'s URL allowlist (artwork_cache::url_within_base).
    pub fn base(&self) -> &str {
        &self.base
    }

    /// The primary-poster URL for an item (the artwork_cache key for it).
    pub fn poster_url(&self, id: &str) -> String {
        format!("{}/Items/{id}/Images/Primary?maxWidth=480&quality=90", self.base)
    }

    /// Disk-cached primary poster; returns the local path for omnideck://. All the cache
    /// mechanics (ETag revalidation, atomic writes, LRU budget) live in artwork_cache.rs.
    pub async fn poster(&self, id: &str) -> Option<PathBuf> {
        // valid_id landed on main after the pick was authored: the id is interpolated into
        // poster_url, so the injection gate stays even though the fetch moved to the cache.
        if !valid_id(id) {
            return None;
        }
        crate::artwork_cache::get(&self.poster_url(id), Some(&self.auth)).await
    }

    /// Warm the poster cache for `ids` in the background (artwork_cache::prefetch, 4
    /// workers): fired after the landing sections load so rail art is on disk before the
    /// tiles scroll into view — no pop-in on the next cold boot either.
    pub fn prefetch_posters(self: &Arc<Self>, ids: impl IntoIterator<Item = String>) {
        let urls: Vec<String> = ids.into_iter().map(|id| self.poster_url(&id)).collect();
        crate::artwork_cache::prefetch(urls, Some(self.auth.clone()), 4);
    }
}

// ---- Playback reporting (mpv → Jellyfin) ----
//
// Jellyfin keeps a resume point and the watched mark only from what a client REPORTS:
// `/Sessions/Playing` when playback starts, `/Sessions/Playing/Progress` while it runs, and
// `/Sessions/Playing/Stopped` with the final position. The server then applies its own rules
// (under 5% keeps no position, over 90% marks the item watched). OmniDeck plays through mpv and
// used to report nothing, so a film watched for 40 minutes came back at its old place and a
// finished episode never got its tick (SS-3).
//
// mpv is started with an IPC socket; one thread per playback observes `time-pos` and `pause`
// there and posts the reports. mpv closing the socket (it quit, crashed or was closed from the
// switcher) is the stop. Nothing here is on the UI or input path: it is a plain thread that
// sleeps on the socket.

/// How often a running playback reports its position. Jellyfin's own clients use 10 s.
pub const PROGRESS_EVERY: std::time::Duration = std::time::Duration::from_secs(10);

/// mpv's IPC socket for launch number `seq`: in the runtime directory (owner-only, like the
/// login file next to it), since anyone who can open the socket can drive mpv.
pub fn mpv_ipc_path(seq: u64) -> Option<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|d| d.is_dir())
        .or_else(|| Some(crate::config::config_base()?.join("omnideck")))?;
    Some(dir.join(format!("omnideck-mpv-{}-{seq}.sock", std::process::id())))
}

/// How often a film was picked, also one that was open already.
pub static PICKED: AtomicU64 = AtomicU64::new(0);

/// The credits count as the end: from 90 % on, where Jellyfin marks an item watched too.
fn watched_to_the_end(pos: Option<f64>, length: Option<f64>) -> bool {
    matches!((pos, length), (Some(p), Some(l)) if p >= l * 0.9)
}

/// One report body. Jellyfin reads positions in ticks (100 ns).
fn report_body(id: &str, session: &str, pos_secs: f64, paused: bool, film: Option<&Film>) -> serde_json::Value {
    let mut body = serde_json::json!({
        "ItemId": id,
        "PlaySessionId": session,
        "PositionTicks": (pos_secs.max(0.0) * 10_000_000.0) as u64,
        "IsPaused": paused,
        "CanSeek": true,
        "PlayMethod": "DirectPlay",
    });
    if let Some(f) = film {
        for (key, index) in [("AudioStreamIndex", f.told_audio), ("SubtitleStreamIndex", f.told_subs)] {
            if let Some(i) = index { body[key] = i.into() }
        }
    }
    body
}

/// What one line from mpv's IPC socket says: a new position, a pause state, the track that plays
/// (`audio` or subtitles, null for none), the picture options, a refused command, the end, or nothing.
#[derive(Debug, PartialEq)]
enum MpvEvent {
    Pos(f64),
    Paused(bool),
    Refused(String),
    Length(f64),
    Track { audio: bool, now: serde_json::Value },
    Picture(serde_json::Value),
    End,
    Other,
}

fn mpv_event(line: &str) -> MpvEvent {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { return MpvEvent::Other };
    if let Some(e) = v["error"].as_str().filter(|e| *e != "success") {
        return MpvEvent::Refused(e.into());
    }
    if v["event"] == "end-file" {
        return MpvEvent::End;
    }
    if v["event"] != "property-change" {
        return MpvEvent::Other;
    }
    match (v["name"].as_str(), &v["data"]) {
        // time-pos is null while nothing is loaded (startup, between files): not a position.
        (Some("time-pos"), d) if d.as_f64().is_some_and(|p| p.is_finite() && p >= 0.0) => {
            MpvEvent::Pos(d.as_f64().unwrap_or(0.0))
        }
        (Some("duration"), d) if d.as_f64().is_some_and(|l| l.is_finite() && l > 0.0) => MpvEvent::Length(d.as_f64().unwrap_or(0.0)),
        (Some("pause"), serde_json::Value::Bool(b)) => MpvEvent::Paused(*b),
        (Some("current-tracks/audio"), now) => MpvEvent::Track { audio: true, now: now.clone() },
        (Some("current-tracks/sub"), now) => MpvEvent::Track { audio: false, now: now.clone() },
        (Some("user-data/omnideck-toggles"), now) => MpvEvent::Picture(now.clone()),
        _ => MpvEvent::Other,
    }
}

impl JellyfinServer {
    async fn post_report(&self, path: &str, body: &serde_json::Value) -> Result<(), String> {
        let url = format!("{}{path}", self.base);
        let mut headers = HeaderMap::new();
        headers.insert(reqwest::header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
        let bytes = serde_json::to_vec(body).map_err(|e| e.to_string())?;
        let resp = crate::http::server_send_body(reqwest::Method::POST, &url, &self.auth, headers, Some(bytes))
            .await
            .map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("HTTP {} on {path}", resp.status()));
        }
        Ok(())
    }

    /// Report one mpv playback of item `id` to the server until mpv goes away. `film` is None if the
    /// server had not answered when mpv started; it is asked again then. Returns at once;
    /// the work is a thread of its own. `every` is the progress interval ([`PROGRESS_EVERY`]).
    /// An episode that was watched to its end calls `next` with the one after it, if there is one.
    pub fn report_playback(
        self: &Arc<Self>, id: String, film: Option<Film>, sock: PathBuf, every: std::time::Duration, next: impl FnOnce(MediaItem) + Send + 'static,
    ) {
        let srv = self.clone();
        let spawned = std::thread::Builder::new().name("media-report".into()).spawn(move || {
            match srv.report_blocking(&id, film, &sock, every) {
                Err(e) => tracing::warn!("media: playback of {id} not reported to the server ({e})"),
                Ok(None) => {}
                Ok(Some(picked)) => match tauri::async_runtime::block_on(srv.next_episode(&id)) {
                    // A slow server answers when another film has been picked: no question behind that one.
                    Ok(Some(item)) if PICKED.load(Ordering::Relaxed) == picked => next(item),
                    Ok(_) => {}
                    Err(e) => tracing::warn!("media: no next episode after {id} ({e})"),
                },
            }
        });
        if let Err(e) = spawned {
            tracing::warn!("media: could not start the playback reporter ({e})");
        }
    }

    /// The tracks of a film and which of them to start with.
    pub async fn film(&self, id: &str) -> Result<Film, String> {
        let user = self.user().await?;
        Ok(Film::new(id, &self.get(&format!("/Users/{user}/Items/{id}")).await?))
    }

    /// If it was watched to its end: what `PICKED` was then.
    fn report_blocking(self: &Arc<Self>, id: &str, film: Option<Film>, sock: &Path, every: std::time::Duration) -> Result<Option<u64>, String> {
        use std::io::{BufRead, BufReader, Write};
        use std::time::{Duration, Instant};
        // mpv makes the socket while it starts; a slow first start (cold cache, a big profile
        // include) can take a few seconds.
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut stream = loop {
            match std::os::unix::net::UnixStream::connect(sock) {
                Ok(s) => break s,
                Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(200)),
                Err(e) => return Err(format!("mpv's control socket never opened: {e}")),
            }
        };
        stream
            .write_all(b"{\"command\":[\"observe_property\",1,\"time-pos\"]}\n{\"command\":[\"observe_property\",2,\"pause\"]}\n{\"command\":[\"observe_property\",3,\"duration\"]}\n")
            .map_err(|e| e.to_string())?;
        // Wake at least once a second, so a paused film still reports on time.
        stream.set_read_timeout(Some(Duration::from_secs(1))).map_err(|e| e.to_string())?;
        let session = format!("omnideck-{}-{}", std::process::id(), sock.file_name().and_then(|f| f.to_str()).unwrap_or(""));
        let post = |path: &str, pos: f64, paused: bool, film: Option<&Film>| {
            let body = report_body(id, &session, pos, paused, film);
            if let Err(e) = tauri::async_runtime::block_on(self.post_report(path, &body)) {
                tracing::warn!("media: {path} for {id} failed: {e}");
            }
        };
        // Asked on the side: a server that takes its time must not hold up the reports.
        let (tell, answer) = std::sync::mpsc::channel();
        let late = film.is_none();
        match film {
            Some(f) => drop(tell.send(Ok(f))),
            None => {
                let (srv, id) = (self.clone(), id.to_string());
                tauri::async_runtime::spawn(async move { tell.send(srv.film(&id).await) });
            }
        }
        let mut film = None::<Film>;
        // mpv's first word about a track is where the film started, any later one is a choice.
        let mut heard = [false; 2];
        let mut reader = BufReader::new(stream);
        let (mut pos, mut paused, mut started) = (None::<f64>, false, false);
        let mut length = None::<f64>;
        let mut ended_file = false;
        let mut last = Instant::now();
        let mut line = String::new();
        loop {
            // A timeout can land mid-line: what was read so far stays in `line` and the rest
            // is appended next time round, so only a complete line is parsed and cleared.
            let ended = match reader.read_line(&mut line) {
                Ok(0) => true, // mpv closed the socket: it is gone
                Ok(_) => false,
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => false,
                Err(_) => true,
            };
            if ended {
                break;
            }
            let event = if line.ends_with('\n') { mpv_event(line.trim()) } else { MpvEvent::Other };
            if line.ends_with('\n') {
                line.clear();
            }
            match event {
                MpvEvent::Pos(p) => pos = Some(p),
                MpvEvent::Length(l) => length = Some(l),
                MpvEvent::Paused(p) if p != paused => {
                    paused = p;
                    if started && !paused { crate::mpris::film_plays(); }
                    // A pause is reported at once, as Jellyfin's clients do, so the place is
                    // saved even if the box loses power while the film sits paused.
                    if let (true, Some(p)) = (started, pos) {
                        post("/Sessions/Playing/Progress", p, paused, film.as_ref());
                        last = Instant::now();
                    }
                }
                MpvEvent::Track { audio, now } if !ended_file => {
                    let first = !std::mem::replace(&mut heard[usize::from(audio)], true);
                    let told = !first && film.as_mut().is_some_and(|f| f.changed(audio, &now));
                    if let (true, true, Some(p)) = (told, started, pos) {
                        post("/Sessions/Playing/Progress", p, paused, film.as_ref());
                        last = Instant::now();
                    }
                }
                MpvEvent::Picture(now) => {
                    if let Some(f) = &film { f.picture(&now) }
                }
                // Then mpv puts the tracks away, which nobody chose.
                MpvEvent::End => ended_file = true,
                MpvEvent::Refused(e) => tracing::warn!("media: mpv could not load a subtitle file of {id}: {e}"),
                _ => {}
            }
            // mpv takes them only once the film runs. If it is gone, the next read says so.
            if pos.is_some() {
                match answer.try_recv() {
                    Ok(Ok(f)) => {
                        let base = self.direct_base.get().unwrap_or(&self.base);
                        drop(reader.get_mut().write_all(f.commands(base, late).as_bytes()));
                        film = Some(f);
                    }
                    Ok(Err(e)) => tracing::warn!("media: no answer about the tracks of {id}: {e}"),
                    Err(_) => {} // not yet, or done
                }
            }
            // Start is reported once the file is really playing (the first real position).
            if let (false, Some(p)) = (started, pos) {
                if !paused { crate::mpris::film_plays(); }
                post("/Sessions/Playing", p, paused, film.as_ref());
                started = true;
                last = Instant::now();
            } else if let (true, Some(p)) = (started, pos) {
                if last.elapsed() >= every {
                    post("/Sessions/Playing/Progress", p, paused, film.as_ref());
                    last = Instant::now();
                }
            }
        }
        let picked = PICKED.load(Ordering::Relaxed); // now: a slow server takes its time for what follows
        if let (true, Some(p)) = (started, pos) {
            post("/Sessions/Playing/Stopped", p, paused, None);
        }
        let _ = std::fs::remove_file(sock); // mpv removes it on a clean exit, not on a crash
        Ok(watched_to_the_end(pos, length).then_some(picked))
    }

    /// The episode after `id` in its show, over the end of a season too. None for a film, and
    /// after the last one.
    async fn next_episode(&self, id: &str) -> Result<Option<MediaItem>, String> {
        let user = self.user().await?;
        let item = self.get(&format!("/Users/{user}/Items/{id}")).await?;
        let Some(show) = item["SeriesId"].as_str().filter(|s| item["Type"] == "Episode" && valid_id(s)) else { return Ok(None) };
        let two = self.get(&format!("/Shows/{show}/Episodes?UserId={user}&StartItemId={id}&Limit=2&IsMissing=false&Fields=Overview")).await?;
        let mut after = items_of(&two["Items"]).into_iter().skip_while(|i| i.id != id);
        after.next(); // `id` itself
        Ok(after.next())
    }
}

/// The verb + path for a watch-state change: Jellyfin's `PlayedItems` uses the SAME path in
/// both directions and only flips the method (POST sets, DELETE clears). Split out of
/// `set_played` so that choice is unit-testable without a live server — the same reason
/// `mpv_start_flag` lives outside the launch path.
fn played_request(user: &str, id: &str, played: bool) -> (reqwest::Method, String) {
    let method = if played { reqwest::Method::POST } else { reqwest::Method::DELETE };
    (method, format!("/Users/{user}/PlayedItems/{id}"))
}

/// Container `Type` names — the fallback for servers whose response omits `IsFolder`. Only
/// consulted when the server didn't answer the question itself, so it never has to be
/// exhaustive; it just has to cover the kinds that would do real damage.
const CONTAINER_KINDS: &[&str] = &[
    "Series",
    "Season",
    "BoxSet",
    "Folder",
    "CollectionFolder",
    "UserView",
    "AggregateFolder",
    "MusicAlbum",
    "MusicArtist",
    "Playlist",
];

/// Whether a `BaseItemDto` describes a **container** (series, season, library view, album…)
/// rather than something playable. Split out of `set_played` for the same reason
/// `played_request` is: it makes the rule unit-testable without a live server.
///
/// `IsFolder` is the server's own answer and wins outright — including when it is `false`,
/// which is why this is a nested lookup and not an `||` over both sources. A name-list
/// fallback ORed in would let a stale entry override a server that explicitly said
/// "playable". The list only runs when `IsFolder` is absent.
fn is_container(item: &serde_json::Value) -> bool {
    match item.get("IsFolder").and_then(|f| f.as_bool()) {
        Some(is_folder) => is_folder,
        None => item
            .get("Type")
            .and_then(|t| t.as_str())
            .is_some_and(|t| CONTAINER_KINDS.contains(&t)),
    }
}

/// The rows of a list. Photos and books are left out: a library of home videos and a mixed one
/// hold them too, and mpv cannot show them.
fn items_of(v: &serde_json::Value) -> Vec<MediaItem> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter(|i| !matches!(i["Type"].as_str(), Some("Photo" | "Book")))
                .filter_map(|i| {
                    let ud = &i["UserData"]; // one lookup; missing UserData indexes as Null
                    Some(MediaItem {
                        id: i["Id"].as_str()?.to_string(),
                        name: i["Name"].as_str()?.to_string(),
                        kind: i["Type"].as_str().unwrap_or("").to_string(),
                        overview: i["Overview"].as_str().map(str::to_string),
                        played_pct: ud["PlayedPercentage"].as_f64(),
                        runtime_mins: i["RunTimeTicks"].as_u64().map(|t| ticks_to_secs(t) / 60),
                        series: i["SeriesName"].as_str().map(str::to_string),
                        // 0 ticks means "no resume point", NOT "resume at 0:00" — collapse it
                        // to None so a never-started item can't ask mpv to seek.
                        position_secs: ud["PlaybackPositionTicks"]
                            .as_u64()
                            .map(ticks_to_secs)
                            .filter(|s| *s > 0),
                        played: ud["Played"].as_bool(),
                        is_folder: i["IsFolder"].as_bool(),
                        season: i["ParentIndexNumber"].as_u64().and_then(|n| n.try_into().ok()),
                        episode: i["IndexNumber"].as_u64().and_then(|n| n.try_into().ok()),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{
        auth_header, is_container, items_of, played_request, ticks_to_secs, valid_id,
        JellyfinServer, MediaServerConfig,
    };
    use std::sync::{Arc, Mutex};

    type Seen = Arc<Mutex<Vec<String>>>;

    /// An HTTP server on `host`: `reply` gets the request head and returns status line,
    /// extra headers and body. Returns its base URL and the heads it saw.
    fn mock(
        host: &str,
        reply: impl Fn(&str) -> (&'static str, String, String) + Send + 'static,
    ) -> (String, Seen) {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind((host, 0)).unwrap();
        let base = format!("http://{host}:{}", listener.local_addr().unwrap().port());
        let seen = Seen::default();
        let log = seen.clone();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let lines = BufReader::new(&s).lines().map_while(Result::ok);
                let head = lines.take_while(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
                let (status, headers, body) = reply(&head);
                log.lock().unwrap().push(head);
                let _ = write!(
                    s,
                    "HTTP/1.1 {status}\r\n{headers}content-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        (base, seen)
    }

    /// Jellyfin 12 with its default settings: only `Authorization: MediaBrowser` is a login,
    /// and `/Users/Me` has no answer for an API key ("key").
    fn jellyfin12(host: &str) -> (String, Seen) {
        mock(host, |head| {
            let auth = head.lines().find_map(|l| l.strip_prefix("authorization: "));
            let user = auth == Some("MediaBrowser Token=\"tok\"");
            if !user && auth != Some("MediaBrowser Token=\"key\"") {
                return ("401 Unauthorized", String::new(), String::new());
            }
            let path = head.split(' ').nth(1).unwrap().split('?').next().unwrap();
            let film = r#"{"Id":"f1","Name":"Film","Type":"Movie","IsFolder":false}"#;
            let body = match path {
                "/Users/Me" if !user => return ("400 Bad Request", String::new(), String::new()),
                "/Users/Me" => r#"{"Id":"u1"}"#.to_string(),
                "/Users/u1/Views" => {
                    r#"{"Items":[{"Id":"lib","Name":"Films","CollectionType":"movies"}]}"#.into()
                }
                "/Users/u1/Items/Latest" => format!("[{film}]"),
                "/Users/u1/Items/f1" => film.into(),
                "/Users/u1/PlayedItems/f1" => r#"{"Played":true}"#.into(),
                _ => format!(r#"{{"Items":[{film}]}}"#),
            };
            ("200 OK", String::new(), body)
        })
    }

    #[test]
    fn logs_in_the_way_jellyfin_12_accepts() {
        let (base, seen) = jellyfin12("127.0.0.1");
        let srv = JellyfinServer::new(&base, "tok", None).unwrap();
        tauri::async_runtime::block_on(async {
            let s = srv.sections().await.unwrap_or_else(|e| panic!("{e}"));
            assert_eq!((s.libraries.len(), s.resume.len(), s.latest.len()), (1, 1, 1));
            assert_eq!(srv.browse("lib").await.map(|v| v.len()), Ok(1));
            srv.set_played("f1", true).await.unwrap();
        });
        assert!(!seen.lock().unwrap().iter().any(|h| h.to_lowercase().contains("x-emby")));

        let wrong = JellyfinServer::new(&base, "old", None).unwrap();
        let e = tauri::async_runtime::block_on(wrong.sections()).err().unwrap();
        assert!(e.contains("login refused (HTTP 401"), "{e}");
    }

    /// A folder of `total` films that answers `StartIndex`/`Limit` the way Jellyfin does.
    fn big_folder(total: usize, report_total: bool) -> (String, Seen) {
        mock("127.0.0.1", move |head| {
            let q = head.split(' ').nth(1).unwrap().split_once('?').map_or("", |(_, q)| q).to_string();
            let arg = |k: &str| {
                q.split('&').find_map(|kv| kv.strip_prefix(k)?.strip_prefix('=')?.parse::<usize>().ok())
            };
            let (start, limit) = (arg("StartIndex").unwrap_or(0), arg("Limit").unwrap_or(usize::MAX));
            let items: Vec<String> = (start..total.min(start.saturating_add(limit)))
                .map(|n| format!(r#"{{"Id":"f{n}","Name":"Film {n}","Type":"Movie","IsFolder":false}}"#))
                .collect();
            let count = if report_total { format!(r#","TotalRecordCount":{total}"#) } else { String::new() };
            ("200 OK", String::new(), format!(r#"{{"Items":[{}]{count}}}"#, items.join(",")))
        })
    }

    #[test]
    fn browse_reads_every_page_of_a_big_folder() {
        // SS-2: 1200 films used to stop at the 500th with no sign more existed.
        let (base, seen) = big_folder(1200, true);
        let srv = JellyfinServer::new(&base, "tok", Some("u1".into())).unwrap();
        let got = tauri::async_runtime::block_on(srv.browse("lib")).unwrap();
        assert_eq!(got.len(), 1200);
        assert_eq!((got[0].id.as_str(), got[1199].id.as_str()), ("f0", "f1199"));
        let asked: Vec<String> = seen.lock().unwrap().iter()
            .filter_map(|h| h.split("StartIndex=").nth(1)?.split('&').next().map(str::to_string))
            .collect();
        assert_eq!(asked, ["0", "500", "1000"]);

        // Exactly one page's worth ends after that page, not with an extra empty request.
        let (base, seen) = big_folder(500, true);
        let srv = JellyfinServer::new(&base, "tok", Some("u1".into())).unwrap();
        assert_eq!(tauri::async_runtime::block_on(srv.browse("lib")).map(|v| v.len()), Ok(500));
        assert_eq!(seen.lock().unwrap().len(), 1);

        // A list that shifts by one between pages repeats an id at the edge: kept once.
        let (base, _) = mock("127.0.0.1", |head| {
            let start = head.split("StartIndex=").nth(1).and_then(|s| s.split('&').next()).unwrap_or("0");
            let ids: Vec<usize> = if start == "0" { (0..500).collect() } else { (499..700).collect() };
            let items: Vec<String> = ids.iter().map(|n| format!(r#"{{"Id":"f{n}","Name":"Film {n}","IsFolder":false}}"#)).collect();
            ("200 OK", String::new(), format!(r#"{{"Items":[{}],"TotalRecordCount":701}}"#, items.join(",")))
        });
        let srv = JellyfinServer::new(&base, "tok", Some("u1".into())).unwrap();
        let got = tauri::async_runtime::block_on(srv.browse("lib")).unwrap();
        let mut ids: Vec<&str> = got.iter().map(|i| i.id.as_str()).collect();
        let n = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!((n, ids.len()), (700, 700));

        // A server that leaves the count out gets one page, as before, and never loops.
        let (base, seen) = big_folder(1200, false);
        let srv = JellyfinServer::new(&base, "tok", Some("u1".into())).unwrap();
        assert_eq!(tauri::async_runtime::block_on(srv.browse("lib")).map(|v| v.len()), Ok(500));
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn mpv_events_become_positions_and_pauses() {
        use super::{mpv_event, MpvEvent};
        let ev = |s: &str| mpv_event(s);
        assert_eq!(ev(r#"{"event":"property-change","id":1,"name":"time-pos","data":12.5}"#), MpvEvent::Pos(12.5));
        assert_eq!(ev(r#"{"event":"property-change","id":2,"name":"pause","data":true}"#), MpvEvent::Paused(true));
        // Nothing loaded yet / not a property change / garbage: no position.
        assert_eq!(ev(r#"{"event":"property-change","id":1,"name":"time-pos"}"#), MpvEvent::Other);
        assert_eq!(ev(r#"{"event":"property-change","id":1,"name":"time-pos","data":-3}"#), MpvEvent::Other);
        assert_eq!(ev(r#"{"data":null,"request_id":0,"error":"success"}"#), MpvEvent::Other);
        assert_eq!(ev(r#"{"event":"end-file","reason":"eof"}"#), MpvEvent::End);
        assert_eq!(ev(r#"{"event":"property-change","id":5,"name":"current-tracks/sub"}"#), MpvEvent::Track { audio: false, now: serde_json::Value::Null });
        assert_eq!(ev(r#"{"request_id":0,"error":"error running command"}"#), MpvEvent::Refused("error running command".into()));
        assert_eq!(ev("not json"), MpvEvent::Other);
        assert_eq!(ev(r#"{"event":"property-change","id":3,"name":"duration","data":1320.0}"#), MpvEvent::Length(1320.0));
        assert_eq!(ev(r#"{"event":"property-change","id":3,"name":"duration"}"#), MpvEvent::Other);
        let end = super::watched_to_the_end;
        assert!(end(Some(1200.0), Some(1320.0)) && !end(Some(600.0), Some(1320.0)));
        assert!(!end(Some(1200.0), None) && !end(None, Some(1320.0)));
    }

    #[test]
    fn the_next_episode_is_the_one_after_it_in_its_show() {
        let (base, seen) = mock("127.0.0.1", |head| {
            let path = head.split(' ').nth(1).unwrap_or("");
            let ep = |id: &str, n: u32| format!(r#"{{"Id":"{id}","Name":"Part {n}","Type":"Episode","SeriesId":"show","SeriesName":"Show","ParentIndexNumber":2,"IndexNumber":{n}}}"#);
            let body = match path {
                p if p.contains("/Shows/show/Episodes") && p.contains("StartItemId=e1&") => format!(r#"{{"Items":[{},{}]}}"#, ep("e1", 1), ep("e2", 2)),
                p if p.contains("/Shows/show/Episodes") => format!(r#"{{"Items":[{}]}}"#, ep("e2", 2)),
                p if p.ends_with("/Items/film") => r#"{"Id":"film","Name":"Film","Type":"Movie"}"#.into(),
                p if p.ends_with("/Items/e1") => ep("e1", 1),
                _ => ep("e2", 2),
            };
            ("200 OK", String::new(), body)
        });
        let srv = JellyfinServer::new(&base, "tok", Some("u1".into())).unwrap();
        let next = |id| tauri::async_runtime::block_on(srv.next_episode(id)).unwrap();
        let e2 = next("e1").expect("there is one");
        assert_eq!((e2.id.as_str(), e2.season, e2.episode), ("e2", Some(2), Some(2)));
        assert!(next("e2").is_none(), "it was the last one");
        seen.lock().unwrap().clear();
        assert!(next("film").is_none());
        assert_eq!(seen.lock().unwrap().len(), 1, "a film asks nothing about a show");
    }

    #[test]
    fn report_body_carries_ticks_and_state() {
        let b = super::report_body("f1", "s", 2400.25, true, None);
        assert_eq!(b["ItemId"], "f1");
        assert_eq!(b["PositionTicks"], 24_002_500_000u64);
        assert_eq!(b["IsPaused"], true);
        assert_eq!(super::report_body("f1", "s", -1.0, false, None)["PositionTicks"], 0);
    }

    /// Two versions; the one that plays has the item's id. Its streams: one inside the file, four beside it.
    fn film_with_subtitles() -> serde_json::Value {
        serde_json::json!({ "Id": "f1", "MediaSources": [
            { "Id": "f1-4k", "MediaStreams": [{ "Type": "Subtitle", "Index": 9, "Codec": "subrip", "IsExternal": true }] },
            { "Id": "f1", "DefaultSubtitleStreamIndex": 3, "MediaStreams": [
                { "Type": "Video", "Index": 0, "Codec": "hevc", "IsExternal": false },
                { "Type": "Subtitle", "Index": 2, "Codec": "subrip", "IsExternal": false, "Language": "fre" },
                { "Type": "Subtitle", "Index": 3, "Codec": "subrip", "IsExternal": true, "Language": "eng", "DisplayTitle": "English - SUBRIP - External" },
                { "Type": "Subtitle", "Index": 4, "Codec": "ass", "IsExternal": true, "Language": "ger", "Title": "Signs", "DisplayTitle": "Signs - German - ASS - External" },
                { "Type": "Subtitle", "Index": 5, "Codec": "PGSSUB", "IsExternal": true, "Language": "eng" },
                { "Type": "Subtitle", "Index": 6, "Codec": "webvtt", "IsExternal": true },
            ] },
        ] })
    }

    /// The whole loop against a stand-in mpv socket and a server that keeps request bodies:
    /// start once the file plays, a progress report on pause, one on another track, one on the
    /// interval, and the last position when mpv goes away.
    #[test]
    fn a_playback_is_reported_from_start_to_stop() {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let got = Arc::new(Mutex::new(Vec::<(String, serde_json::Value)>::new()));
        let log = got.clone();
        std::thread::spawn(move || {
            for s in listener.incoming().flatten() {
                let mut r = BufReader::new(s);
                let (mut head, mut len) = (String::new(), 0usize);
                loop {
                    let mut l = String::new();
                    if r.read_line(&mut l).unwrap_or(0) == 0 || l == "\r\n" { break; }
                    if let Some(v) = l.to_lowercase().strip_prefix("content-length: ") { len = v.trim().parse().unwrap_or(0); }
                    if head.is_empty() { head = l.split(' ').nth(1).unwrap_or("").to_string(); }
                }
                let mut body = vec![0; len];
                let _ = r.read_exact(&mut body);
                if head == "/Users/u1/Items/f1" {
                    let item = film_with_subtitles().to_string();
                    let _ = write!(r.get_mut(), "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{item}", item.len());
                    continue;
                }
                log.lock().unwrap().push((head, serde_json::from_slice(&body).unwrap_or_default()));
                let _ = r.get_mut().write_all(b"HTTP/1.1 204 No Content\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
            }
        });
        let dir = std::env::temp_dir().join(format!("omnideck-report-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("mpv.sock");
        let _ = std::fs::remove_file(&sock);
        let mpv = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let srv = Arc::new(JellyfinServer::new(&base, "tok", Some("u1".into())).unwrap());
        srv.report_playback("f1".into(), None, sock.clone(), std::time::Duration::from_millis(300), |_| {});
        let (mut c, _) = mpv.accept().unwrap();
        let mut orders = BufReader::new(c.try_clone().unwrap()).lines().map_while(Result::ok);
        let asked = orders.next().unwrap();
        assert!(asked.contains("observe_property") && asked.contains("time-pos"), "{asked}");
        assert!(orders.next().unwrap().contains("pause") && orders.next().unwrap().contains("duration"));
        let say = |c: &mut std::os::unix::net::UnixStream, s: &str| { c.write_all(s.as_bytes()).unwrap(); c.flush().unwrap(); };
        say(&mut c, "{\"event\":\"property-change\",\"id\":1,\"name\":\"time-pos\",\"data\":null}\n");
        say(&mut c, "{\"event\":\"property-change\",\"id\":2,\"name\":\"pause\",\"data\":false}\n");
        say(&mut c, "{\"event\":\"property-change\",\"id\":1,\"name\":\"time-pos\",\"data\":1200.0}\n");
        // The film runs: now it gets its subtitle files, and is asked what plays.
        let mut order = || serde_json::from_str::<serde_json::Value>(&orders.next().unwrap()).unwrap()["command"].clone();
        assert_eq!(order(), serde_json::json!(["set_property", "sid", "no"]), "it had started without the server's answer");
        let url = format!("{base}/Videos/f1/f1/Subtitles/3/0/Stream.srt");
        assert_eq!(order(), serde_json::json!(["sub-add", url, "select", "English - SUBRIP - External", "eng"]));
        assert_eq!((order()[2].clone(), order()[2].clone()), ("auto".into(), "auto".into()));
        assert_eq!([order(), order(), order()].map(|o| o[0].clone()), ["observe_property"; 3]);
        // Where it started is no news. The French ones inside the file are, but not the end.
        let sub = |now: &str| format!("{{\"event\":\"property-change\",\"id\":5,\"name\":\"current-tracks/sub\",\"data\":{now}}}\n");
        say(&mut c, &sub(&format!("{{\"id\":2,\"external\":true,\"external-filename\":\"{url}\"}}")));
        say(&mut c, &sub("{\"id\":1,\"external\":false}"));
        std::thread::sleep(std::time::Duration::from_millis(150));
        // Half a line, a pause in the middle of it, then the rest: must still parse.
        say(&mut c, "{\"event\":\"property-change\",\"id\":1,\"name\":");
        std::thread::sleep(std::time::Duration::from_millis(1200));
        say(&mut c, "\"time-pos\",\"data\":1260.5}\n");
        say(&mut c, "{\"event\":\"property-change\",\"id\":2,\"name\":\"pause\",\"data\":true}\n");
        std::thread::sleep(std::time::Duration::from_millis(400));
        say(&mut c, "{\"event\":\"property-change\",\"id\":1,\"name\":\"time-pos\",\"data\":1261.0}\n");
        std::thread::sleep(std::time::Duration::from_millis(1300)); // paused: the interval still fires
        say(&mut c, &format!("{{\"event\":\"end-file\"}}\n{}", sub("null")));
        drop((c, orders)); // mpv quits
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !got.lock().unwrap().iter().any(|(p, _)| p.ends_with("/Stopped")) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let got = got.lock().unwrap().clone();
        let paths: Vec<&str> = got.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(paths.first(), Some(&"/Sessions/Playing"), "{paths:?}");
        assert_eq!(paths.last(), Some(&"/Sessions/Playing/Stopped"), "{paths:?}");
        assert_eq!(paths.iter().filter(|p| **p == "/Sessions/Playing").count(), 1, "{paths:?}");
        assert_eq!(got[0].1["PositionTicks"], 12_000_000_000u64); // the first real position, not null
        let pause = got.iter().find(|(p, b)| p.ends_with("/Progress") && b["IsPaused"] == true).expect("pause reported");
        assert_eq!(pause.1["PositionTicks"], 12_605_000_000u64); // the split line was parsed
        assert!(got[0].1["SubtitleStreamIndex"].is_null(), "the server's own choice is not reported back");
        let subs: Vec<_> = got.iter().filter(|(p, _)| p.ends_with("/Progress")).map(|(_, b)| b["SubtitleStreamIndex"].as_i64()).skip_while(Option::is_none).collect();
        assert!(subs.len() >= 3 && subs.iter().all(|s| *s == Some(2)), "{subs:?}");
        let stop = &got.last().unwrap().1;
        assert_eq!((stop["ItemId"].as_str(), stop["PositionTicks"].as_u64()), (Some("f1"), Some(12_610_000_000)));
        assert!(!sock.exists(), "the socket file is cleaned up");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An episode at its end asks for the next one, unless another film was picked before the answer came.
    #[test]
    fn a_late_answer_offers_nothing_behind_another_film() {
        use std::io::Write;
        for meanwhile in [false, true] {
            let (base, _) = mock("127.0.0.1", move |path| {
                let ep = |id: &str| format!(r#"{{"Id":"{id}","Name":"Part","Type":"Episode","SeriesId":"show"}}"#);
                let list = path.contains("/Shows/show/Episodes");
                if list && meanwhile { super::PICKED.fetch_add(1, super::Ordering::Relaxed); }
                ("200 OK", String::new(), if list { format!(r#"{{"Items":[{},{}]}}"#, ep("e1"), ep("e2")) } else { ep("e1") })
            });
            let sock = std::env::temp_dir().join(format!("omnideck-next-test-{}-{meanwhile}.sock", std::process::id()));
            let _ = std::fs::remove_file(&sock);
            let mpv = std::os::unix::net::UnixListener::bind(&sock).unwrap();
            let srv = Arc::new(JellyfinServer::new(&base, "tok", Some("u1".into())).unwrap());
            let (tell, offered) = std::sync::mpsc::channel();
            srv.report_playback("e1".into(), None, sock.clone(), std::time::Duration::from_secs(9), move |next| drop(tell.send(next.id)));
            let (mut c, _) = mpv.accept().unwrap();
            for (id, name, at) in [(3, "duration", 100.0), (1, "time-pos", 99.0)] {
                writeln!(c, r#"{{"event":"property-change","id":{id},"name":"{name}","data":{at}}}"#).unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(400));
            drop(c); // the film is over
            let offer = offered.recv_timeout(std::time::Duration::from_secs(5)).ok();
            assert_eq!(offer.as_deref(), if meanwhile { None } else { Some("e2") });
        }
    }

    /// These end up in a message on the TV: a reason, not a web address.
    #[test]
    fn errors_are_words_not_addresses() {
        let ask = |base: &str| {
            let srv = JellyfinServer::new(base, "tok", Some("u1".into())).unwrap();
            tauri::async_runtime::block_on(srv.browse("lib")).err().unwrap()
        };
        let off = ask("http://127.0.0.1:9");
        assert!(off.contains("can't connect"), "{off}");
        let (broken, _) = mock("127.0.0.1", |_| ("500 Internal Server Error", String::new(), String::new()));
        let broken = ask(&broken);
        assert!(broken.contains("HTTP 500"), "{broken}");
        for e in [off, broken] { assert!(!e.contains('/') && !e.contains("u1"), "{e}"); }
    }

    #[test]
    fn an_api_key_asks_for_the_user_and_then_works() {
        let (base, _) = jellyfin12("127.0.0.1");
        let bare = JellyfinServer::new(&base, "key", None).unwrap();
        let e = tauri::async_runtime::block_on(bare.sections()).err().unwrap();
        assert!(e.contains("API key") && e.contains("user_id"), "{e}");

        let with_user = JellyfinServer::new(&base, "key", Some("u1".into())).unwrap();
        let s = tauri::async_runtime::block_on(with_user.sections());
        assert_eq!(s.map(|s| s.libraries.len()), Ok(1));
    }

    #[test]
    fn follows_the_servers_own_redirect_with_login_and_verb() {
        let (real, seen) = jellyfin12("127.0.0.1");
        let to = real.clone();
        let (front, _) = mock("127.0.0.1", move |head| {
            let path = head.split(' ').nth(1).unwrap();
            ("301 Moved Permanently", format!("location: {to}{path}\r\n"), String::new())
        });
        let srv = JellyfinServer::new(&front, "tok", None).unwrap();
        assert!(srv.stream_url("f1").starts_with(&front));
        tauri::async_runtime::block_on(async {
            assert_eq!(srv.sections().await.map(|s| s.libraries.len()), Ok(1));
            srv.set_played("f1", true).await.unwrap();
        });
        // Not downgraded to a GET, which would have changed nothing.
        assert!(seen.lock().unwrap().iter().any(|h| h.starts_with("POST /Users/u1/PlayedItems/f1")));
        // mpv drops the login on a redirect, so it gets the address behind it.
        assert_eq!(srv.stream_url("f1"), format!("{real}/Videos/f1/stream?static=true"));
    }

    #[test]
    fn never_takes_the_login_to_another_host() {
        let (other, seen) = jellyfin12("127.0.0.2");
        let to = other.clone();
        let (front, _) = mock("127.0.0.1", move |_| {
            ("302 Found", format!("location: {to}/Users/Me\r\n"), String::new())
        });
        let srv = JellyfinServer::new(&front, "tok", None).unwrap();
        let e = tauri::async_runtime::block_on(srv.sections()).err().unwrap();
        assert!(e.contains(&other) && e.contains("[media_server] url"), "{e}");
        assert!(seen.lock().unwrap().is_empty(), "the other host must not be contacted");
    }

    #[test]
    fn mpv_reads_the_login_from_an_owner_only_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("omnideck-mpv-login-{}", std::process::id()));
        let path = dir.join("login.conf");
        std::fs::create_dir_all(&dir).unwrap();
        // Left readable by an earlier run or another program: tightened, not kept.
        std::fs::write(&path, "x").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let srv = JellyfinServer::new("http://jf", "tok", None).unwrap();
        srv.write_mpv_login(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.lines().any(|l| l == "http-header-fields=Authorization: MediaBrowser Token=\"tok\""), "{text}");
        assert!(text.contains("reconnect_delay_max"), "{text}");
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(!srv.stream_url("f1").contains("tok"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_plausible_token_becomes_a_header() {
        assert!(auth_header("0123456789abcdef0123456789abcdef").is_some());
        // A comma would split mpv's header list, a newline would add an mpv option.
        for bad in ["", "a,b", "a\"b", "a b", "a\nvo=null"] {
            assert!(auth_header(bad).is_none(), "{bad:?}");
        }
        assert!(!format!("{:?}", auth_header("secret").unwrap()).contains("secret"));
    }

    /// A server whose base points at a loopback port nothing listens on: any request that
    /// escapes a guard surfaces "can't connect" instead of the guard's message.
    fn srv(user: &str) -> JellyfinServer {
        JellyfinServer::new("http://127.0.0.1:9", "t", Some(user.into())).unwrap()
    }

    #[test]
    fn set_played_guards_reject_before_any_network_io() {
        let bad_id =
            tauri::async_runtime::block_on(srv("u1").set_played("../etc", true)).unwrap_err();
        assert_eq!(bad_id, "invalid item id");
        // The user id reaches the same path interpolation as the item id — same gate.
        let bad_user =
            tauri::async_runtime::block_on(srv("u1/../admin").set_played("abc", true)).unwrap_err();
        assert!(bad_user.contains("user id"), "{bad_user}");
    }

    #[test]
    fn containers_are_refused_a_watch_state_change() {
        // The server's own IsFolder wins in BOTH directions.
        assert!(is_container(&serde_json::json!({ "Type": "Series", "IsFolder": true })));
        assert!(!is_container(&serde_json::json!({ "Type": "Movie", "IsFolder": false })));
        // IsFolder:false beats a container-looking name — the fallback must not be ORed in,
        // or a stale list entry would override a server that explicitly said "playable".
        assert!(!is_container(&serde_json::json!({ "Type": "Playlist", "IsFolder": false })));

        // No IsFolder at all → fall back to the Type name.
        assert!(is_container(&serde_json::json!({ "Type": "Season" })));
        assert!(is_container(&serde_json::json!({ "Type": "BoxSet" })));
        assert!(!is_container(&serde_json::json!({ "Type": "Episode" })));
        assert!(!is_container(&serde_json::json!({ "Type": "Movie" })));

        // Neither field: unknown, and the old behaviour was to allow — stay there rather
        // than blocking a legitimate toggle on a server that answers with neither.
        assert!(!is_container(&serde_json::json!({})));
    }

    #[test]
    fn item_guards_reject_before_any_network_io() {
        // item() interpolates both ids into a path exactly like set_played does, and the CLI
        // hands it an id typed by a human — so it carries the same two gates.
        // `.err().expect()` rather than `unwrap_err()`: MediaItem has no Debug impl, and the
        // guard means the Ok arm is unreachable anyway.
        let bad_id = tauri::async_runtime::block_on(srv("u1").item("../../System/Info"))
            .err()
            .expect("path traversal must be rejected");
        assert_eq!(bad_id, "invalid item id");
        let bad_user = tauri::async_runtime::block_on(srv("u1/../admin").item("abc"))
            .err()
            .expect("an invalid user id must be rejected");
        assert!(bad_user.contains("user id"), "{bad_user}");
    }

    #[test]
    fn played_request_flips_only_the_verb() {
        // Same path both ways, and both verbs set an ABSOLUTE state — that's what makes the
        // transport's blind single retry safe, so pin it.
        let (set, set_path) = played_request("u1", "abc", true);
        let (clear, clear_path) = played_request("u1", "abc", false);
        assert_eq!(set, reqwest::Method::POST);
        assert_eq!(clear, reqwest::Method::DELETE);
        assert_eq!(set_path, "/Users/u1/PlayedItems/abc");
        assert_eq!(clear_path, set_path);
    }

    #[test]
    fn ticks_convert_to_whole_seconds() {
        assert_eq!(ticks_to_secs(0), 0);
        assert_eq!(ticks_to_secs(10_000_000), 1); // exactly 1 s
        assert_eq!(ticks_to_secs(9_999_999), 0); // sub-second rounds down
        assert_eq!(ticks_to_secs(28_500_000_000), 2850); // 47 min 30 s into a film
    }

    #[test]
    fn items_carry_the_resume_point_and_watched_flag() {
        let v = serde_json::json!([
            {
                "Id": "aaa", "Name": "Halfway Movie", "Type": "Movie",
                "RunTimeTicks": 72_000_000_000u64, // 2 h
                "UserData": {
                    "PlaybackPositionTicks": 36_000_000_000u64, // 1 h in
                    "PlayedPercentage": 50.0,
                    "Played": false
                }
            },
            {
                "Id": "bbb", "Name": "Finished Episode", "Type": "Episode",
                "SeriesName": "Some Show",
                "UserData": { "PlaybackPositionTicks": 0, "Played": true }
            },
            { "Id": "ccc", "Name": "Untouched", "Type": "Movie" },
            // Home videos and mixed libraries hold these too, and mpv cannot show them.
            { "Id": "eee", "Name": "Beach", "Type": "Photo", "IsFolder": false },
            { "Id": "fff", "Name": "A Novel", "Type": "Book", "IsFolder": false },
            {
                // A container kind the frontend's name list never heard of. The point of
                // carrying IsFolder is that this classifies correctly anyway.
                "Id": "ddd", "Name": "Some Album", "Type": "MusicAlbum", "IsFolder": true
            }
        ]);
        let items = items_of(&v);
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].position_secs, Some(3600));
        assert_eq!(items[0].runtime_mins, Some(120));
        assert_eq!(items[0].played, Some(false));
        // 0 ticks = never started, so there is nothing to seek to.
        assert_eq!(items[1].position_secs, None);
        assert_eq!(items[1].played, Some(true));
        // No UserData at all → every watch-state field stays None.
        assert_eq!(items[2].position_secs, None);
        assert_eq!(items[2].played, None);
        assert_eq!(items[2].played_pct, None);
        // A server that omits IsFolder leaves it None — the frontend then falls back to the
        // kind list rather than guessing "playable", so this must NOT default to false.
        assert_eq!(items[0].is_folder, None);
        assert_eq!(items[3].is_folder, Some(true));
    }

    #[test]
    fn valid_id_accepts_jellyfin_ids_and_rejects_injection() {
        assert!(valid_id("f137a2dd21bbc1b99aa5c0f6bf02a805")); // 32-char hex GUID
        assert!(valid_id("a1b2-c3d4")); // occasionally dashed
        assert!(!valid_id("")); // empty
        assert!(!valid_id("../../System/Info")); // path traversal
        assert!(!valid_id("id&EnableTranscoding=true")); // query injection
        assert!(!valid_id("id/Images/Primary")); // path injection
        assert!(!valid_id(&"a".repeat(65))); // over the length bound
    }

    #[test]
    fn auto_profiles_defaults_on_for_configs_that_dont_mention_it() {
        // Every pre-0.2.0 config.toml lacks the key; the serde(default) container
        // fallback must come from OUR Default impl (true), not the derive's false.
        let ms: MediaServerConfig = toml::from_str("").unwrap();
        assert!(ms.auto_profiles);
        assert!(MediaServerConfig::default().auto_profiles);

        let ms: MediaServerConfig = toml::from_str("auto_profiles = false").unwrap();
        assert!(!ms.auto_profiles);
    }

    #[test]
    fn audio_and_display_fps_default_off_and_parse() {
        // Absent → 0 = "leave it alone" (no forced samplerate, auto-detect the refresh).
        let ms: MediaServerConfig = toml::from_str("").unwrap();
        assert_eq!(ms.audio_samplerate, 0);
        assert_eq!(ms.display_fps, 0.0);

        let ms: MediaServerConfig =
            toml::from_str("audio_samplerate = 96000\ndisplay_fps = 165.08").unwrap();
        assert_eq!(ms.audio_samplerate, 96000);
        assert!((ms.display_fps - 165.08).abs() < 1e-9);
    }

    #[test]
    fn art_cache_mb_defaults_zero_and_parses() {
        // Absent → 0 = "use artwork_cache's 200 MB default".
        let ms: MediaServerConfig = toml::from_str("").unwrap();
        assert_eq!(ms.art_cache_mb, 0);
        let ms: MediaServerConfig = toml::from_str("art_cache_mb = 512").unwrap();
        assert_eq!(ms.art_cache_mb, 512);
    }
}
