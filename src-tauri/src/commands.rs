// OmniDeck — the Tauri IPC surface: every #[tauri::command] the frontend can invoke.
// Commands stay thin — they validate/dispatch into the domain modules (config, library,
// icons, mpris, watchdog, …). Typed mirrors live in src/lib/backend.ts.
use crate::{apps, capability, config, icons, library, mpris, steamgriddb, watchdog};

/// System power actions (logind handles auth for the active local session, no sudo needed).
#[tauri::command]
pub async fn power_action(action: String) -> Result<(), String> {
    let verb = match action.as_str() {
        "suspend" => "suspend",
        "reboot" => "reboot",
        "poweroff" => "poweroff",
        _ => return Err(format!("unknown power action: {action}")),
    };
    // `.status()` (not `.spawn()`): wait for systemctl's exit so a polkit denial — it execs,
    // prints to stderr, then exits non-zero *after* logind decides — surfaces as Err (the UI
    // toasts it) instead of resolving Ok the instant fork+exec succeeds. Started from a text
    // console it would ask for a password there, behind the picture, and wait for good.
    if verb != "suspend" && logind_allows(verb).await {
        blocking(watchdog::close_everything).await?;
    }
    let status = blocking(move || {
        std::process::Command::new("systemctl").args(["--no-ask-password", verb]).status()
    })
    .await?
    .map_err(|e| e.to_string())?;
    if status.success() {
        return Ok(());
    }
    let code = status.code().map(|c| c.to_string()).unwrap_or_else(|| "signal".into());
    Err(format!(
        "`systemctl {verb}` was denied (exit {code}). In a display-manager session this is \
         usually polkit: the session may not be an active local seat."
    ))
}

/// Would `systemctl reboot` / `systemctl poweroff` go through? If not, or if logind does not
/// answer, nothing may be closed for it.
async fn logind_allows(verb: &str) -> bool {
    let method = if verb == "reboot" { "CanReboot" } else { "CanPowerOff" };
    let ask = async {
        let reply = zbus::Connection::system().await?.call_method(
            Some("org.freedesktop.login1"), "/org/freedesktop/login1", Some("org.freedesktop.login1.Manager"), method, &(),
        ).await?;
        reply.body().deserialize::<String>()
    };
    let answer = tokio::time::timeout(std::time::Duration::from_secs(3), ask).await;
    tracing::info!("logind: {method}: {answer:?}");
    matches!(answer, Ok(Ok(a)) if a == "yes")
}

/// Run `f` on the blocking pool and await it. Every command whose body does real work
/// (X11 round-trips, process spawns, fsync) must route through this instead of running
/// inline on the main thread (sync commands do — that's the UI-freeze class bg_image and
/// media_play were converted to fix). One place owns the join-error policy.
async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())
}

/// Steam appids are decimal numbers. Everything that feeds one into a filesystem path
/// (the steamgriddb art cache joins `{appid}_box.jpg`) or the `steam://` URI dispatcher
/// validates here first, so a webview-supplied string can't traverse (`..`) out of the
/// cache dir or reshape the URI (`/`, `?`) into a different steam:// verb.
fn valid_appid(appid: &str) -> bool {
    !appid.is_empty() && appid.len() <= 12 && appid.bytes().all(|b| b.is_ascii_digit())
}

/// The component policy every backup path must satisfy: no `.`/`..`, and no hidden
/// (dot-prefixed) segment. Applied twice — once to the pathname the webview supplied, once
/// to the path with its real (symlink-resolved) ancestry — because a policy that only ever
/// sees the spelling of a path can be routed around by a link.
fn plain_visible_components(p: &std::path::Path, what: &str) -> Result<(), String> {
    use std::path::Component;
    for c in p.components() {
        match c {
            Component::ParentDir | Component::CurDir => {
                return Err(format!("{what} must not contain '.' or '..' components"))
            }
            Component::Normal(s) if s.to_string_lossy().starts_with('.') => {
                return Err(format!("{what} must not touch hidden files or directories"))
            }
            _ => {}
        }
    }
    Ok(())
}

/// `p`'s parent directory with every symlink in it resolved, keeping any trailing components
/// that don't exist yet (`backup_to` creates them). Only what already exists on disk can be
/// a link, so resolution stops at the nearest existing ancestor.
fn real_parent(p: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let parent = p.parent().ok_or("backup path has no parent directory")?;
    let mut missing: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = parent;
    while !cur.exists() {
        match (cur.file_name(), cur.parent()) {
            (Some(name), Some(up)) => {
                missing.push(name.to_owned());
                cur = up;
            }
            // Walked off the top without finding anything that exists.
            _ => return Err("backup path has no existing parent directory".into()),
        }
    }
    let mut real = std::fs::canonicalize(cur)
        .map_err(|e| format!("backup path's directory is unreadable: {e}"))?;
    for name in missing.iter().rev() {
        real.push(name);
    }
    Ok(real)
}

/// Path gate for config backup/restore — the only IPC surface that takes a caller-chosen
/// filesystem path. Absolute, no `.`/`..` components, no hidden (dot-prefixed) path
/// segments, and a `.toml` extension: a compromised webview must not be able to turn
/// "back up my config" into an arbitrary write (`~/.config/autostart`, `~/.ssh`) or use
/// the restore parse error as a dotfile-content oracle. Visible user folders (Documents,
/// a USB mount under /run/media) all pass.
///
/// **Symlinks.** Checking the supplied pathname alone was not enough: the writer resolves
/// the destination and deliberately writes through links, and restore read through them, so
/// a `Documents/backup.toml` symlink aimed at `~/.ssh/id_ed25519` satisfied every rule above
/// and then bypassed all of them. The policy is now *no links in backup IPC*, judged on the
/// real file rather than its spelling: a symlink at the final component is refused outright,
/// and the ancestry is re-checked after resolution so a symlinked *directory* cannot land the
/// write somewhere hidden either. Because a check like this is inherently racy against a link
/// planted a moment later, it is only the friendly half — `WriteMode::Sealed` and
/// `config::read_no_follow` enforce the same policy at rename/open time, where there is no
/// window to race.
fn valid_backup_path(p: &std::path::Path) -> Result<(), String> {
    if !p.is_absolute() {
        return Err("backup path must be absolute".into());
    }
    plain_visible_components(p, "backup path")?;
    if p.extension().and_then(|e| e.to_str()) != Some("toml") {
        return Err("backup path must end in .toml".into());
    }
    // A symlink AT the path: `symlink_metadata` deliberately does not follow it.
    if std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("backup path is a symlink — point it at the real file".into());
    }
    // A symlink ABOVE the path: re-run the component policy on the resolved ancestry, so
    // `Documents -> /home/u/.private` can't smuggle the write into a hidden directory.
    let real = real_parent(p)?;
    plain_visible_components(&real, "backup path's real location")?;
    Ok(())
}

#[tauri::command]
pub async fn get_capability() -> Result<capability::Capability, String> {
    blocking(capability::probe).await
}

#[tauri::command]
pub async fn get_library() -> Result<library::Library, String> {
    // blocking: reads every Steam manifest, a copy of Lutris's database and Heroic's JSON caches
    blocking(|| {
        let mut lib = library::scan();
        library::dedupe_against_apps(&mut lib.games, &config::load_or_create().apps);
        *crate::sync::lock_or_recover(&LIBRARY, "commands.LIBRARY") = lib.games.clone();
        lib
    })
    .await
}

/// The games the UI was last shown (`get_library`). `launch_library_game` resolves a tile id
/// against THIS list, so the webview only ever names a game — the argv is ours, built by the
/// importer from the launcher's own data, never sent back from the frontend.
static LIBRARY: std::sync::Mutex<Vec<library::Game>> = std::sync::Mutex::new(Vec::new());

/// Launch an imported game by its tile id (`lutris:5`). Steam games go through the Steam path
/// (`launch_game`) unchanged; other sources spawn their launcher's argv in their own process
/// group exactly like `launch_command`, and — when the launcher is already running and will
/// take the game over — follow the game by its env marker (`watchdog::watch_child`).
/// `launch_id` is the per-launch exit key (`<tile id>#<seq>`, src/lib/launchId.ts).
#[tauri::command]
pub async fn launch_library_game(
    app: tauri::AppHandle,
    id: String,
    name: Option<String>,
    launch_id: Option<String>,
) -> Result<(), String> {
    crate::switcher::cancel_home_guard().await;
    blocking(move || launch_library_game_now(app, id, name, launch_id)).await?
}

/// Is the Lutris or Heroic game with this mark running (then it is in front now), or still
/// starting? Its launcher would start it a second time.
fn already_there(marker: &watchdog::GameMarker, launch_id: Option<&str>) -> bool {
    watchdog::wait_while_closing(|| watchdog::is_closing(&marker.processes()));
    crate::switcher::show_library_game(&marker.processes()) || crate::switcher::tile_is_starting(launch_id)
}

fn launch_library_game_now(
    app: tauri::AppHandle,
    id: String,
    name: Option<String>,
    launch_id: Option<String>,
) -> Result<(), String> {
    let cached = crate::sync::lock_or_recover(&LIBRARY, "commands.LIBRARY").iter().find(|g| g.id == id).cloned();
    // Not listed yet (a launch before the UI's first get_library): one fresh scan.
    let game = cached
        .or_else(|| library::scan().games.into_iter().find(|g| g.id == id))
        .ok_or_else(|| format!("unknown game: {id}"))?;
    let name = name.unwrap_or_else(|| game.name.clone());
    match game.launch {
        library::LaunchSpec::Steam { appid } => launch_game_now(app, appid, Some(name), launch_id),
        library::LaunchSpec::Command { argv, marker } => {
            // Running behind Home: its tile brings it back, like the tile of any open app.
            if marker.as_ref().is_some_and(|m| already_there(m, launch_id.as_deref())) {
                tracing::info!("launch_library_game: '{name}' is running or starting already");
                end_repeat_card(app, launch_id);
                return Ok(());
            }
            // Overrides are keyed by the TILE id; the launch id carries a `#<seq>` suffix.
            let overrides = config::load_or_create().launch_overrides.get(&game.id).cloned();
            let mut exec = argv;
            if let Some(ov) = &overrides {
                exec.extend(ov.args.iter().cloned());
            }
            spawn_tracked(app, exec, overrides.as_ref(), name, launch_id, marker, true)
        }
    }
}

/// Read a local image file and return it as a data URL the webview can display.
/// (Still used for the custom background image; game art moved to the omnideck:// protocol.)
///
/// No path-root allowlist ON PURPOSE (audit follow-up): backgrounds legitimately live
/// anywhere (network photo mounts, external drives), and this surface only DISPLAYS the
/// image locally — the CSP allows no upload/exfil channel. What a crafted/imported config
/// must not be able to do is read a NON-image through it, so the gate is content-based:
/// extension AND magic bytes must both say image, the target must be a regular file
/// (canonicalized, so a symlink still lands on a sniffed real image), capped at 32 MiB.
#[tauri::command]
pub fn get_art(path: String) -> Option<String> {
    use base64::Engine;
    let lower = path.to_ascii_lowercase();
    let mime = if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else {
        return None;
    };
    let canonical = std::fs::canonicalize(&path).ok()?;
    let meta = std::fs::metadata(&canonical).ok()?;
    if !meta.is_file() || meta.len() > 32 * 1024 * 1024 {
        return None;
    }
    let bytes = std::fs::read(&canonical).ok()?;
    if !sniff_matches(mime, &bytes) {
        return None;
    }
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    Some(format!("data:{mime};base64,{b64}"))
}

/// True when `bytes` starts with the magic signature of the claimed image type.
fn sniff_matches(mime: &str, bytes: &[u8]) -> bool {
    match mime {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.starts_with(b"\xFF\xD8\xFF"),
        "image/webp" => bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        _ => false,
    }
}

/// Launch a Steam game by appid. In a gamescope session Steam stamps the game
/// window's STEAM_GAME atom so it foregrounds; the exit watchdog is M2.
///
/// Async on purpose. A launch is a deliberate move that must supersede the post-Home guard
/// and any Guide action in flight, and must be ordered after a reclaim already committing
/// (`switcher::cancel_home_guard`). That wait is awaited here, off the UI thread, never parked
/// on it.
#[tauri::command]
pub async fn launch_game(app: tauri::AppHandle, appid: String, name: Option<String>, id: Option<String>) -> Result<(), String> {
    crate::switcher::cancel_home_guard().await;
    // Running behind Home: its tile brings it back, like the tile of any open app.
    let running = appid.clone();
    let show = move || {
        watchdog::wait_while_closing(|| watchdog::steam_game_is_closing(&running));
        crate::switcher::show_steam_game(&running)
    };
    if blocking(show).await.unwrap_or(false) {
        end_repeat_card(app, id);
        return Ok(());
    }
    let ended = appid.clone();
    blocking(move || watchdog::wait_if_just_ended(&ended)).await?;
    launch_game_now(app, appid, name, id)
}

/// The page adds a "running" card for every launch. When the launch only brought an open app or
/// game to the front, end that card once the page has it; the card of the running one stays.
fn end_repeat_card(app: tauri::AppHandle, id: Option<String>) {
    let Some(id) = id else { return };
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(500));
        let _ = tauri::Emitter::emit(&app, "app-exited", id);
    });
}

fn launch_game_now(app: tauri::AppHandle, appid: String, name: Option<String>, id: Option<String>) -> Result<(), String> {
    use tauri::Emitter;
    if !valid_appid(&appid) {
        return Err("invalid appid".into());
    }
    let label = name.unwrap_or_else(|| format!("game {appid}"));
    // Already launching/running: don't ask Steam again (it would only pop "already
    // running" and re-raise the game mid-load). Re-emit app-launched so the UI lands on
    // "now playing" either way.
    let Some(guard) = watchdog::SteamWatchGuard::claim(&appid, &label, id.as_deref()) else {
        tracing::info!("launch_game: '{label}' already launching/running — ignoring repeat");
        let _ = app.emit("app-launched", label);
        end_repeat_card(app, id);
        return Ok(());
    };
    // Steam's URI handler returns immediately, so the running game has no child handle
    // here; watch_steam_game polls for the game's reaper process to detect start/exit.
    // When Steam isn't open yet, this very process becomes Steam.
    let mut steam = std::process::Command::new("steam");
    steam.arg(format!("steam://rungameid/{appid}"));
    crate::proc::spawn_and_forget(steam).map_err(|e| spawn_error("steam", &e))?;
    let _ = app.emit("app-launched", label.clone());
    watchdog::watch_steam_game(app, appid, label, id, guard);
    Ok(())
}

#[tauri::command]
pub async fn get_apps() -> Result<Vec<apps::App>, String> {
    blocking(apps::list).await
}

#[tauri::command]
pub async fn get_config() -> Result<config::Config, String> {
    blocking(|| for_ipc(config::load_or_create())).await
}

/// The config as the webview may see it — every credential masked, presence flags set.
/// Shared by `get_config` and `restore_config` so the two can't drift.
fn for_ipc(mut cfg: config::Config) -> config::Config {
    // The media-server token stays out of the webview: the frontend only needs to know
    // whether a server is configured (media_available covers that). Masked, not moved —
    // config.toml keeps the real value. Same for the phone-remote token (its ONE
    // deliberate exposure is the pairing URL from remote_status — see remote.rs).
    cfg.media_server.token.clear();
    // Same for the PIN hash: a 4–6 digit PIN is offline-crackable from its argon2 hash,
    // so the webview only gets presence (has_pin) — verification happens in verify_pin.
    cfg.has_pin = Some(!cfg.settings.pin_hash.is_empty());
    cfg.settings.pin_hash.clear();
    cfg.remote.token.clear();
    // And the SteamGridDB key: only the backend talks to SteamGridDB (grid_art*), so the
    // webview needs presence, not the key.
    cfg.has_steamgriddb_key = Some(!cfg.settings.steamgriddb_key.is_empty());
    cfg.settings.steamgriddb_key.clear();
    cfg
}

/// Back up config.toml to `dest` as a sanitized TOML snapshot (roadmap #5). Credentials
/// (media-server and phone-remote token, SteamGridDB key, PIN hash) are excluded unless
/// `include_credentials` — the backup is meant to travel (email, cloud drive), the secrets are not. Returns the path
/// written so the UI can toast it.
#[tauri::command]
pub async fn backup_config(dest: String, include_credentials: bool) -> Result<String, String> {
    valid_backup_path(std::path::Path::new(&dest))?;
    // blocking: write_atomic fsyncs the file and its directory.
    blocking(move || config::backup_to(std::path::Path::new(&dest), include_credentials)).await?
}

/// Restore config.toml from a backup file. The contents pass through the same
/// `Settings::normalize` gates as a hand-edited config, and credential fields left empty in
/// the backup keep their current values. Returns the freshly loaded config (token masked,
/// same as `get_config`) so the UI can re-render without a restart.
#[tauri::command]
pub async fn restore_config(src: String) -> Result<config::Config, String> {
    valid_backup_path(std::path::Path::new(&src))?;
    // blocking: fsync via write_atomic, and SAVE_LOCK can wait behind another saver.
    let cfg: config::Config = blocking(move || {
        // Same masking as get_config (this path used to hand the webview the PIN hash and
        // the SteamGridDB key).
        config::restore_from(std::path::Path::new(&src)).map(for_ipc)
    })
    .await??;
    if !cfg.settings.fetch_remote_icons {
        icons::revoke_network(); // the restored config has site-icon fetching off
    }
    Ok(cfg)
}

/// Check GitHub for a newer release (roadmap #4, check-only — acting on it is per-distro
/// follow-up). Result is cached for the process lifetime (unauthed GitHub API = 60 req/hr);
/// `force` bypasses the cache for a manual "Check now". Nothing in the frontend calls this
/// yet; an automatic call must be gated on `settings.check_updates` (default false).
#[tauri::command]
pub async fn check_update(force: bool) -> Result<crate::update::UpdateInfo, String> {
    crate::update::check(force).await
}

/// An error of the page that nothing caught (src/lib/pageErrors.ts).
#[tauri::command]
pub fn page_error(message: String) {
    tracing::error!("page: {}", message.chars().take(1500).collect::<String>());
}

/// Prepare the custom wallpaper: a display-sized, cached copy served over `omnideck://`
/// (the frontend wraps the returned path in its `artUrl`). Returns None when the source is
/// unreadable/undecodable — the frontend then falls back to the full-image `get_art` path,
/// so a failure is never worse than before, just not faster. See background.rs for why.
#[tauri::command]
pub async fn bg_image(path: String) -> Option<String> {
    // blocking: the first run decodes + re-encodes a full-resolution photo (hundreds of
    // ms) — as a sync command this ran inline on the main thread and froze the UI at
    // startup, the exact stall background.rs exists to remove.
    blocking(move || {
        let display = crate::gpu::session_display_mode().map(|(w, h, _)| (w, h));
        let out = crate::background::prepared(&path, display)?;
        Some(out.to_string_lossy().into_owned())
    })
    .await
    .ok()
    .flatten()
}

/// True when a media server is reachable-by-configuration (config or adopted shim pairing).
#[tauri::command]
pub fn media_available() -> bool {
    crate::media_server::server().is_some()
}

/// Landing sections for the media library modal (Continue Watching / Latest / libraries).
#[tauri::command]
pub async fn media_sections() -> Result<crate::media_server::MediaSections, String> {
    let srv = crate::media_server::server().ok_or("no media server configured")?;
    let sections = srv.sections().await?;
    // Warm the rail art in the background (bounded workers, artwork_cache::prefetch):
    // fresh entries cost a stat(), so repeat calls are ~free; on a cold cache this is
    // what turns the rail's poster pop-in into disk hits.
    srv.prefetch_posters(
        sections.resume.iter().chain(sections.latest.iter()).map(|i| i.id.clone()),
    );
    Ok(sections)
}

/// Children of a library / series / season — every drill-down level is the same call.
#[tauri::command]
pub async fn media_browse(parent: String) -> Result<Vec<crate::media_server::MediaItem>, String> {
    crate::media_server::server().ok_or("no media server configured")?.browse(&parent).await
}

/// Toggle an item's server-side watched flag from the media modal (West on the pad).
#[tauri::command]
pub async fn media_set_played(id: String, played: bool) -> Result<(), String> {
    crate::media_server::server()
        .ok_or("no media server configured")?
        .set_played(&id, played)
        .await
}

/// Fetch+cache an item's poster; returns the on-disk path for an omnideck:// URL.
#[tauri::command]
pub async fn media_poster(id: String) -> Option<String> {
    let path = crate::media_server::server()?.poster(&id).await?;
    Some(path.to_string_lossy().into_owned())
}

/// Disk-cached local file for an arbitrary artwork URL (backdrops, episode thumbs — any
/// image the media server exposes beyond the primary poster media_poster covers). The URL
/// must sit under the configured server's base: this command authenticates the fetch with
/// the server token, so an unrestricted URL would be an open proxy that sprays the token
/// at whatever host a compromised webview names (artwork_cache::url_within_base).
#[tauri::command]
pub async fn get_artwork(url: String) -> Option<String> {
    let srv = crate::media_server::server()?;
    if !crate::artwork_cache::url_within_base(&url, srv.base()) {
        tracing::warn!("get_artwork: refusing URL outside the configured media server");
        return None;
    }
    let path = crate::artwork_cache::get(&url, Some(srv.auth())).await?;
    Some(path.to_string_lossy().into_owned())
}

/// What a film from the Media Library needs whatever the user's own mpv.conf says. They come before
/// `mpv_args`, which can say otherwise.
fn film_flags(in_session: bool) -> &'static [&'static str] {
    // At its end Home comes back and the next episode is offered. With keep-open or idle, handy on a
    // desktop, the last picture stayed instead.
    //
    // gamescope leaves a window at the size it asks for and stretches it to the screen, and mpv asks for
    // the size of the film: its own scaling had nothing to do, and subtitles were as coarse as the film.
    let flags = &["--keep-open=no", "--idle=no", "--fullscreen"];
    if in_session { flags } else { &flags[..2] }
}

/// The mpv flag for a resume position, or None when playback should start from the top.
/// Rejects non-finite and sub-second values: a NaN would render as `--start=NaN` and abort
/// the launch, and a NEGATIVE `--start` is end-relative in mpv — passing one through would
/// silently seek near the end of the film instead of the beginning.
fn mpv_start_flag(start_secs: Option<f64>) -> Option<String> {
    let s = start_secs.filter(|s| s.is_finite() && *s >= 1.0)?;
    Some(format!("--start={}", s.floor() as u64))
}

/// Play a media item: mpv direct-stream by default (real 4K hwdec), the Jellyfin desktop
/// client when installed and preferred. The stream URL is built server-side from the item
/// id — the frontend never supplies a URL, so there's nothing to validate away.
///
/// `start_secs` is the item's Jellyfin resume point (`MediaItem::position_secs`): mpv gets
/// `--start=<secs>`. The desktop-client path ignores it on purpose — jellyfinmediaplayer
/// reads resume points off the server itself.
#[tauri::command]
pub async fn media_play(
    app: tauri::AppHandle,
    id: String,
    name: String,
    start_secs: Option<f64>,
) -> Result<String, String> {
    // blocking: the body does an X11/RandR probe, the (first-play) mpv capability probe,
    // and profile-template I/O — as a sync command all of that ran inline on the main
    // thread, freezing the UI and every other IPC call for the duration.
    blocking(move || media_play_blocking(app, id, name, start_secs)).await?
}

fn media_play_blocking(
    app: tauri::AppHandle,
    id: String,
    name: String,
    start_secs: Option<f64>,
) -> Result<String, String> {
    if !crate::media_server::valid_id(&id) {
        return Err("invalid media id".into());
    }
    // One film at a time: the same one picked again has to find the first. Until it has started,
    // which takes some seconds with a slow server, nothing else knows of it.
    static STARTING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _starting = crate::sync::lock_or_recover(&STARTING, "commands.STARTING");
    let tile = format!("media-{id}");
    if let Some(open) = crate::switcher::show_film(&tile) {
        tracing::info!("media: {tile} is already open; showing it");
        return Ok(open);
    }
    let srv = crate::media_server::server().ok_or("no media server configured")?;
    let ms = config::load_or_create().media_server;
    let prefer_mpv = ms.kind.is_empty() || ms.prefer_mpv; // adopted-pairing default: mpv
    let has_mpv = apps::has_bin("mpv");
    let has_client = apps::has_bin("jellyfinmediaplayer");
    // Per-LAUNCH number, not per item (same fix launchTile got): replaying an item while
    // an earlier instance is still alive (on a desktop) must not share an exit key or a control socket.
    static MEDIA_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = MEDIA_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let use_mpv = has_mpv && (prefer_mpv || !has_client);
    // jellyfinmediaplayer is a Jellyfin client and reports for itself; only mpv needs us.
    let report_sock = if use_mpv { crate::media_server::mpv_ipc_path(seq) } else { None };
    let mut film = None;
    let exec: Vec<String> = if use_mpv {
        let mut exec = vec!["mpv".to_string()];
        exec.extend(film_flags(crate::session::in_session()).iter().map(|f| f.to_string()));
        // Resolve the session's real refresh rate once and reuse it for both the CLI
        // override and the auto-profile tier (avoids a second X11/RandR round-trip).
        let display = crate::gpu::session_display_mode();
        // Injected FIRST so any explicit flag later on the line wins (mpv: last occurrence
        // rules). The VapourSynth interpolation profiles read mpv's display_fps at filter
        // init — usually before mpv has detected the panel — and silently fall back to 60
        // without this. The explicit `[media_server] display_fps` config value wins over the
        // session probe (it's how daily use outside the session gets the real rate); floor at
        // 30, matching the .vpy scripts — a rate they treat as "unknown" (<=30) must not be
        // forced as the pacing target either.
        let fps_override = if ms.display_fps > 30.0 {
            ms.display_fps
        } else {
            display.map(|(_, _, hz)| hz).unwrap_or(0.0)
        };
        if fps_override > 30.0 {
            exec.push(format!("--display-fps-override={fps_override:.3}"));
        }
        if !ms.mpv_args.is_empty() {
            // User-supplied config (e.g. --include of a shim profile set): its hwdec
            // choice must rule — VapourSynth filters need auto-copy, and a CLI --hwdec
            // here would silently override the config and disable the whole vf chain.
            exec.extend(ms.mpv_args.iter().cloned());
        } else {
            let auto = if ms.auto_profiles {
                crate::media_profiles::auto_include(display, ms.display_fps, ms.audio_samplerate)
            } else {
                None
            };
            match auto {
                // OmniDeck's generated display-aware profile set (F-keys switch
                // interpolation/denoise); hwdec=auto-copy comes from the included conf.
                Some(conf) => exec.push(format!("--include={}", conf.display())),
                // Bare launch: non-copy hardware decode is the fastest correct default.
                None => exec.push("--hwdec=auto-safe".into()),
            }
        }
        exec.push("--force-window=immediate".into());
        exec.push(format!("--force-media-title={name}"));
        // Resume point, pushed LATE so it wins over anything in `mpv_args`/the profile
        // include (mpv: last occurrence rules) — the position is a per-launch intent, the
        // config is only a default. Seeking here happens before the first frame renders.
        exec.extend(mpv_start_flag(start_secs));
        // Always: mpv's own watch-later state (e.g. save-position-on-quit in the user's mpv.conf)
        // is applied at file load, AFTER argv — a stale local position, track or filter would
        // silently beat the server's.
        exec.push("--no-resume-playback".into());
        // The audio track, subtitles and picture options to start with. They are pushed late for
        // the same reason as the position. A slow server costs the start no more than this; the
        // answer is used while the film runs then.
        let patience = std::time::Duration::from_secs(2);
        match tauri::async_runtime::block_on(async { tokio::time::timeout(patience, srv.film(&id)).await }) {
            Ok(Ok(f)) => film = Some(f),
            Ok(Err(e)) => tracing::warn!("media: no answer about the tracks of {id}: {e}"),
            Err(_) => tracing::info!("media: the server takes its time; {id} starts with mpv's own choice of tracks"),
        }
        exec.extend(film.iter().flat_map(|f| f.flags()));
        // The login is in a private file, not in the URL or on this command line.
        exec.push(format!("--include={}", srv.mpv_login_file()?.display()));
        // The control socket the playback reporter reads the position from (Jellyfin keeps a
        // resume point only from what a client reports). After every config include, so a
        // profile's own `input-ipc-server` can't take it away.
        if let Some(sock) = &report_sock {
            exec.push(format!("--input-ipc-server={}", sock.display()));
        }
        exec.push(srv.stream_url(&id));
        exec
    } else if has_client {
        vec!["jellyfinmediaplayer".into()]
    } else {
        return Err("neither mpv nor jellyfinmediaplayer is installed".into());
    };
    // The exit key shares the launch number, or the first exit of two plays of one item
    // clears the survivor's Now Playing card. Returned so the frontend keys its card identically.
    let key = format!("{tile}#{seq}");
    // Through the normal launch path: own process group + watch_child, so the Guide
    // button, the switcher, and the Now Playing card treat playback like any launched app.
    let player = app.clone();
    launch_command_blocking(app, exec, Some(name), Some(key.clone()))?;
    if let Some(sock) = report_sock {
        srv.report_playback(id, film, sock, crate::media_server::PROGRESS_EVERY, move |next| {
            // A slow server answers when another film has been picked: no question behind that one.
            if MEDIA_SEQ.load(std::sync::atomic::Ordering::Relaxed) == seq + 1 {
                let _ = tauri::Emitter::emit(&player, "media-next", next);
            }
        });
    }
    Ok(key)
}

/// The save commands each carry ONE change, never a whole section: the page read its copy at
/// start, so sending that back would undo whatever the user edited in the file since.
///
/// They fsync the config file AND its directory (write_atomic) — that's disk I/O that must not
/// run inline on the main thread, so they ride the blocking pool like every other I/O command.
/// add_recent_app fires on every app launch.
#[tauri::command]
pub async fn save_settings(
    patch: serde_json::Map<String, serde_json::Value>,
) -> Result<(), String> {
    let icons_off = patch.get("fetch_remote_icons").is_some_and(|v| v == false);
    let saved = blocking(move || config::save_settings(patch)).await?;
    // After the write (see icons::network_ticket for why the order matters), and even if it
    // failed: the user asked for off, so stop any icon lookup still running.
    if icons_off {
        icons::revoke_network();
    }
    saved
}

#[tauri::command]
pub async fn save_appearance(appearance: config::Appearance) -> Result<(), String> {
    blocking(move || config::save_appearance(appearance)).await?
}

// --- Deck switcher (iOS-style app cards) ---
//
// The frontend owns the overlay UI + card navigation; these four commands are the window/
// process actions behind it. Opening the deck hides every app so OmniDeck's overlay is what
// shows; picking a card maps that one app; the close card SIGTERMs its group.

/// Open the deck: hide all launched apps (so the overlay is visible) and return the live-app
/// cards. An empty list means nothing is running — the frontend can skip showing the deck.
/// Async: hide_all's unmap-verify loop can sleep ~400 ms and the freeze policy shells out
/// to pactl — none of that may run inline on the main thread (sync commands do).
#[tauri::command]
pub async fn deck_open() -> Result<Vec<watchdog::LiveApp>, String> {
    blocking(|| {
        if !crate::switcher::session_ok() {
            return Err("task overview requires a gamescope session".to_string());
        }
        if !crate::switcher::hide_all() {
            return Err("could not bring OmniDeck to the foreground".to_string());
        }
        Ok(crate::switcher::recent_apps())
    })
    .await?
}

/// Deck dismissed without picking a card (second Guide tap, B, Escape, scrim): restore what
/// deck_open hid — re-show + SIGCONT — so the tap-tap round trip lands back in the app.
#[tauri::command]
pub async fn deck_cancel() -> bool {
    tracing::info!("overview: dismissed, back to what was in front");
    blocking(crate::switcher::deck_cancel).await.unwrap_or(false)
}

/// Current live-app cards without touching window state (e.g. refreshing after one closes).
/// Async: finding the Steam games among them scans /proc and waits for the X lock.
#[tauri::command]
pub async fn deck_list() -> Result<Vec<watchdog::LiveApp>, String> {
    blocking(crate::switcher::recent_apps).await
}

/// Choose Home instead of cancelling the overview back to the foreground app.
#[tauri::command]
pub fn deck_home() {
    tracing::info!("overview: Home chosen");
    crate::switcher::deck_home();
}

/// Only group ids the watchdog is actually tracking (or a running Steam game's launch wrapper,
/// which its card carries) may reach `kill`: the id comes from the
/// webview, and an arbitrary u32 (or a stale id from a recycled pgid) must not signal
/// unrelated processes — `kill -TERM -1` would TERM the user's entire session.
fn known_group(group: u32) -> Result<(), String> {
    if watchdog::live_groups().contains(&group) || watchdog::steam_game_of(group).is_some() {
        Ok(())
    } else {
        Err("unknown app group".into())
    }
}

fn of_window(window: Option<u32>) -> String {
    window.map(|w| format!(", window {w:#x}")).unwrap_or_default()
}

/// Bring one app group to the front (deck card selected).
#[tauri::command]
pub async fn deck_show(group: u32, window: Option<u32>) -> Result<(), String> {
    tracing::info!("overview: opening app {group}{}", of_window(window));
    known_group(group)?;
    let ok = blocking(move || crate::switcher::show_card(group, window)).await.unwrap_or(false);
    if ok { Ok(()) } else { Err("could not show that app".into()) }
}

/// Close one app group (deck card's close affordance / Select).
#[tauri::command]
pub async fn deck_close(group: u32, window: Option<u32>) -> Result<(), String> {
    tracing::info!("overview: closing app {group}{}", of_window(window));
    known_group(group)?;
    let ok = blocking(move || crate::switcher::close_card(group, window)).await.unwrap_or(false);
    if ok { Ok(()) } else { Err("could not close that app".into()) }
}

/// Map a spawn failure to a message the UI can toast. Custom-launcher input arrives as a
/// raw argv vector, so a typo'd binary otherwise surfaces as an opaque "No such file or
/// directory". Mapping the error at the spawn (instead of pre-flighting PATH ourselves)
/// can never disagree with execvp's real resolution — permission bits, ACLs, and the
/// unset-PATH default search all stay the kernel's/libc's call.
fn spawn_error(cmd: &str, e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => {
            format!("command not found: {cmd} (not an executable on PATH)")
        }
        std::io::ErrorKind::PermissionDenied => format!("cannot run {cmd}: permission denied"),
        _ => format!("failed to launch {cmd}: {e}"),
    }
}

/// Start `exec` for a tile, or bring it to the front if it is already open — the shared tail
/// of `launch_command` and `launch_library_game`.
fn spawn_tracked(
    app: tauri::AppHandle,
    exec: Vec<String>,
    overrides: Option<&config::LaunchOverride>,
    name: String,
    id: Option<String>,
    marker: Option<watchdog::GameMarker>,
    game: bool,
) -> Result<(), String> {
    if let crate::switcher::Open::Start(thawed) = crate::switcher::show_if_open(id.as_deref(), &exec, true) {
        let group = spawn_new(app, exec, overrides, name, id, marker, game)?;
        crate::switcher::freeze_again(thawed, group);
        return Ok(());
    }
    end_repeat_card(app, id);
    Ok(())
}

/// True if `arg` is safe to pass to a browser after the BROWSER token: an http(s) URL, or
/// our `--app=<http(s) URL>` PWA form. Rejects flags so a crafted `search_provider` or a
/// hand-edited config can't inject e.g. Chromium's `--renderer-cmd-prefix` (arbitrary exec).
fn is_safe_browser_arg(arg: &str) -> bool {
    let u = arg.strip_prefix("--app=").unwrap_or(arg);
    u.starts_with("https://") || u.starts_with("http://")
}

/// Launch an arbitrary app/media command (argv form). A leading "BROWSER" token is
/// resolved to the host's browser (Chromium-family `--app=` PWA mode; Firefox opens
/// the URL directly since it lacks `--app`).
///
/// Async for the same reason as `launch_game`: the guard cancellation is awaited, not waited
/// for on the UI thread. The launch itself runs on the blocking pool: it
/// reads the config, and an enhanced tile also probes gamescope.
#[tauri::command]
pub async fn launch_command(app: tauri::AppHandle, exec: Vec<String>, name: Option<String>, id: Option<String>) -> Result<(), String> {
    crate::switcher::cancel_home_guard().await;
    blocking(move || launch_command_now(app, exec, name, id)).await?
}

/// `launch_command` for callers already off the UI thread (a blocking worker, the test
/// hook's thread): the same guard cancellation, waited for in place.
pub(crate) fn launch_command_blocking(app: tauri::AppHandle, exec: Vec<String>, name: Option<String>, id: Option<String>) -> Result<(), String> {
    crate::switcher::cancel_home_guard_blocking();
    launch_command_now(app, exec, name, id)
}

/// The appid of the Steam game that `exec` starts, if that is all it does. Not a "non-Steam game":
/// its number is longer, and Steam's launch wrapper does not carry it.
fn steam_game_in(exec: &[String]) -> Option<&str> {
    let [cmd, uri] = exec else { return None };
    let appid = uri.strip_prefix("steam://rungameid/")?;
    (cmd.rsplit('/').next() == Some("steam") && valid_appid(appid)).then_some(appid)
}

fn launch_command_now(app: tauri::AppHandle, exec: Vec<String>, name: Option<String>, id: Option<String>) -> Result<(), String> {
    // A hand-made tile for a Lutris or Heroic game: the same game the import would start.
    let marker = library::marker_of(&exec);
    if marker.as_ref().is_some_and(|m| already_there(m, id.as_deref())) {
        end_repeat_card(app, id);
        return Ok(());
    }
    let mut exec = exec;
    // Per-tile `[launch_overrides]` (config.rs): extra argv is appended BEFORE the BROWSER
    // token is processed, so override args on a browser tile go through the same URL-only
    // guard as everything else; env is applied at spawn below.
    let cfg = id.as_ref().map(|_| config::load_or_create());
    let overrides = id.as_deref().and_then(|i| cfg.as_ref()?.launch_override(i).cloned());
    // A tile in the `games` category keeps VRR while in front (power_save.rs). The id may be
    // a per-launch key (`<tile id>#<seq>`, src/lib/launchId.ts); the tile id is before the `#`.
    let tile_id = id.as_deref().and_then(|i| i.split('#').next());
    let tile = tile_id.and_then(|t| cfg.as_ref()?.apps.iter().find(|a| a.id == t));
    let game = tile.is_some_and(|a| apps::is_game_tile(a, apps::catalog));
    // A hand-made tile for a Steam game: that game, as if it came from the library.
    if let Some(appid) = steam_game_in(&exec).filter(|_| overrides.is_none()).map(str::to_string) {
        watchdog::wait_while_closing(|| watchdog::steam_game_is_closing(&appid));
        if crate::switcher::show_steam_game(&appid) {
            end_repeat_card(app, id);
            return Ok(());
        }
        watchdog::wait_if_just_ended(&appid);
        return launch_game_now(app, appid, name, id);
    }
    let name = name.unwrap_or_default();
    // Pressed again because it takes long to come up. The page lets a second press through after 1.5 s.
    if crate::switcher::app_is_starting(id.as_deref()) {
        tracing::info!("launch: '{name}' is starting already");
        end_repeat_card(app, id);
        return Ok(());
    }
    if let Some(ov) = &overrides {
        exec.extend(ov.args.iter().cloned());
        if !ov.args.is_empty() || !ov.env.is_empty() {
            tracing::info!(
                "launch_overrides[{}]: +{} arg(s), {} env var(s)",
                id.as_deref().unwrap_or(""),
                ov.args.len(),
                ov.env.len()
            );
        }
    }
    if exec.first().map(|s| s == "BROWSER").unwrap_or(false) {
        // Only URLs may follow the BROWSER token (flag-injection guard — see is_safe_browser_arg).
        for a in &exec[1..] {
            if !is_safe_browser_arg(a) {
                return Err(format!("refusing unsafe browser argument: {a}"));
            }
        }
        let browser = apps::detect_browser().ok_or("no browser found")?;
        let is_firefox = browser.contains("firefox");
        let urls = exec[1..].to_vec();
        if is_firefox {
            for a in exec.iter_mut() {
                if let Some(url) = a.strip_prefix("--app=") {
                    *a = url.to_string();
                }
            }
        }
        exec[0] = browser.clone();
        // Inside a gamescope session a browser PWA opens windowed and doesn't fill the
        // screen; ask it to start fullscreen (Firefox uses --kiosk, Chromium --start-fullscreen).
        if crate::session::in_session() {
            exec.insert(1, if is_firefox { "--kiosk".into() } else { "--start-fullscreen".into() });
            if !is_firefox {
                // Pin Chromium-family to Xwayland: gamescope exports a Wayland socket, and a
                // browser that picks it puts its window where NONE of our machinery can reach
                // it — the switcher/watchdog manage windows through X (_NET_WM_PID, unmap/map),
                // and the navpad's virtual keyboard is delivered via Xwayland focus. (Firefox
                // is already pinned by the GDK_BACKEND=x11 we inherit from gpu.rs.)
                exec.insert(2, "--ozone-platform=x11".into());
                // Pin the device scale to 1: under Xwayland at 2560x1440 Chromium can
                // auto-detect a 2x HiDPI scale and render the page into the top-left
                // quarter/half of the output (the couch-test "PWA on the left half"). We
                // drive one known display; force 1:1 so the page fills it.
                exec.insert(3, "--force-device-scale-factor=1".into());
            }
        }
        // Opt-in per tile. A web search has no tile, so it can never get here.
        let mode = tile.map(|t| crate::enhance::for_tile(t, game)).unwrap_or_default();
        if let Some(tile) = tile.filter(|_| mode != crate::enhance::Enhancement::Off) {
            let normal = Launch { exec: exec.clone(), overrides: overrides.clone(), name: name.clone(), id: id.clone() };
            match launch_enhanced(&app, mode, &tile.id, &browser, &urls, normal)? {
                None => return Ok(()),
                Some(why) => launch_note(&app, &tile.id, &why),
            }
        }
    }
    spawn_tracked(app, exec, overrides.as_ref(), name, id, marker, game)
}

/// A normal launch, kept to fall back on.
struct Launch {
    exec: Vec<String>,
    overrides: Option<config::LaunchOverride>,
    name: String,
    id: Option<String>,
}

/// Tell the user why a tile set to enhance opened without it. An event, because gamescope can
/// also give up after the launch command has returned.
fn launch_note(app: &tauri::AppHandle, tile: &str, why: &crate::enhance::Skip) {
    tracing::info!("enhance: '{tile}' opens without enhancement: {why:?}");
    let _ = tauri::Emitter::emit(app, "launch-note", format!("Opened without enhancement: {}", why.reason()));
}

fn plan_enhanced(app: &tauri::AppHandle, mode: crate::enhance::Enhancement, browser: &str) -> Result<crate::enhance::Plan, crate::enhance::Skip> {
    // Only Chromium-family browsers have app mode and `--user-data-dir`.
    if browser.contains("firefox") {
        return Err(crate::enhance::Skip::Browser);
    }
    crate::enhance::plan(mode, display_size(app))
}

/// Why a web tile set to `mode` would open normally on this machine right now, if it would. The
/// info sheet says so before the launch: afterwards the app covers the message.
#[tauri::command]
pub async fn enhancement_blocker(app: tauri::AppHandle, mode: crate::enhance::Enhancement) -> Option<String> {
    if mode == crate::enhance::Enhancement::Off {
        return None;
    }
    blocking(move || plan_enhanced(&app, mode, &apps::detect_browser()?).err().map(|why| why.reason())).await.ok()?
}

/// Launch a browser tile inside its own upscaling gamescope (enhance.rs), or bring it forward if
/// it is already open. `urls` must already have passed `is_safe_browser_arg`. The nested
/// gamescope leads the process group, and its window is the only one the session sees, so the
/// watchdog, switcher and navpad treat it like any launched app.
///
/// `Some(why)`: not possible here, the caller launches the tile the normal way. Err only when
/// the tile is open but can't be brought forward.
fn launch_enhanced(
    app: &tauri::AppHandle,
    mode: crate::enhance::Enhancement,
    tile: &str,
    browser: &str,
    urls: &[String],
    normal: Launch,
) -> Result<Option<crate::enhance::Skip>, String> {
    use crate::enhance::{self, Skip};
    // Open already, enhanced or not (the choice may have changed since)? Its own browser is about
    // to start, so the one of the other web tiles may stay asleep.
    if let crate::switcher::Open::Shown = crate::switcher::show_if_open(normal.id.as_deref(), &normal.exec, false) {
        end_repeat_card(app.clone(), normal.id);
        return Ok(None);
    }
    let Some(profile) = enhance::profile_dir(tile) else {
        return Ok(Some(Skip::Profile));
    };
    // Still starting, on the desktop, or opened before the tile's address was changed.
    if let Some(live) = enhance::running_instance(&profile) {
        if crate::switcher::show_group(live.group) {
            end_repeat_card(app.clone(), normal.id);
            return Ok(None);
        }
        return Err(format!("{} is already open", live.name));
    }
    let plan = match plan_enhanced(app, mode, browser) {
        Ok(p) => p,
        Err(why) => return Ok(Some(why)),
    };
    if let Err(e) = enhance::create_profile(&profile) {
        tracing::warn!("enhance: can't create {}: {e}", profile.display());
        return Ok(Some(Skip::Profile));
    }
    let argv = plan.argv(browser, &profile, urls);
    let mut command = build_command(&argv, normal.overrides.as_ref())?;
    plan.apply_env(&mut command); // last: window tracking depends on it
    let child = match crate::proc::spawn_lasting(command) {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("enhance: {}", spawn_error("gamescope", &e));
            return Ok(Some(Skip::GamescopeFailed));
        }
    };
    tracing::info!("enhance: '{tile}' started with {plan:?}");
    let name = if normal.name.is_empty() { browser.to_string() } else { normal.name.clone() };
    let id = normal.id.clone();
    let (gen, tile, handle) = (crate::switcher::generation(), tile.to_string(), app.clone());
    // gamescope can also give up seconds after it started (no Vulkan device, a driver error).
    let rescue: watchdog::Rescue = Box::new(move || {
        if crate::switcher::generation() != gen {
            tracing::warn!("enhance: gamescope for '{tile}' failed; not reopened, the user has moved on");
            return false;
        }
        let Launch { exec, overrides, name, id } = normal;
        if let Err(e) = spawn_tracked(handle.clone(), exec, overrides.as_ref(), name, id, None, false) {
            tracing::warn!("enhance: '{tile}' did not open normally either: {e}");
            return false;
        }
        launch_note(&handle, &tile, &Skip::GamescopeFailed);
        true
    });
    watchdog::watch_child(app.clone(), child, argv, name, id, None, false, Some(rescue));
    Ok(None)
}

/// The real output size: gamescope's own mode in a session, else the monitor OmniDeck is on.
/// Off the main thread only (the monitor lookup is answered by the UI thread).
fn display_size(app: &tauri::AppHandle) -> Option<(u32, u32)> {
    use tauri::Manager as _;
    if crate::session::in_session() {
        return crate::gpu::session_display_mode().map(|(w, h, _)| (w, h));
    }
    let monitor = app.get_webview_window("main")?.current_monitor().ok()??;
    Some((monitor.size().width, monitor.size().height))
}

/// Spawn `exec` as its own process-group leader and hand it to the watchdog. `name` empty →
/// the command name. Returns the group.
fn spawn_new(
    app: tauri::AppHandle,
    exec: Vec<String>,
    overrides: Option<&config::LaunchOverride>,
    name: String,
    id: Option<String>,
    marker: Option<watchdog::GameMarker>,
    game: bool,
) -> Result<u32, String> {
    let command = build_command(&exec, overrides)?;
    let cmd = &exec[0]; // build_command refuses an empty argv
    let name = if name.is_empty() { cmd.clone() } else { name };
    // Looked at before the start: afterwards the new one is running too.
    let imported = marker.map(|marker| watchdog::Imported { handed_over: marker.launcher_running(), marker });
    if imported.as_ref().is_some_and(|i| i.handed_over) {
        tracing::info!("launch: '{name}' goes to a launcher that is already running, following the handoff");
    }
    // Before the start: it can hand over to a running browser and exit at once.
    let web = crate::switcher::note_web_tile(id.as_deref(), &name, &exec);
    let child = crate::proc::spawn_lasting(command).map_err(|e| {
        if web { crate::switcher::forget_web_tile(id.as_deref()); }
        spawn_error(cmd, &e)
    })?;
    let group = child.id();
    let followed = web.then(|| (app.clone(), id.clone(), exec.clone()));
    watchdog::watch_child(app, child, exec, name, id, imported, game, None);
    if let Some((app, id, exec)) = followed {
        crate::switcher::follow_web_tile(id.clone(), group, exec, move || {
            if let Some(id) = id { let _ = tauri::Emitter::emit(&app, "app-exited", id); }
        });
    }
    Ok(group)
}

/// `exec` as a command in its own process group, with the session defaults and the tile's env.
fn build_command(
    exec: &[String],
    overrides: Option<&config::LaunchOverride>,
) -> Result<std::process::Command, String> {
    let (cmd, args) = exec.split_first().ok_or("empty command")?;
    use std::os::unix::process::CommandExt;
    let mut command = std::process::Command::new(cmd);
    command
        .args(args)
        // Own process group so return_home() can SIGTERM the whole group (browsers fork
        // helpers/persistent processes that would otherwise survive a single-pid kill).
        .process_group(0);
    // Inside the gamescope session there's no desktop environment, so Qt/KDE apps (System
    // Settings, Dolphin, …) load no platform theme and ignore the user's KDE color scheme —
    // they come up light in a 10-foot dark UI. Claim KDE for launched children so Qt loads
    // plasma-integration and reads ~/.config/kdeglobals (the user's real theme, dark included).
    // Harmless on non-KDE hosts: without the plugin Qt just falls back to its default theme.
    if crate::session::in_session() {
        if std::env::var_os("XDG_CURRENT_DESKTOP").is_none() {
            command.env("XDG_CURRENT_DESKTOP", "KDE");
        }
        if std::env::var_os("QT_QPA_PLATFORMTHEME").is_none() {
            command.env("QT_QPA_PLATFORMTHEME", "kde");
        }
        // Not on a desktop: there it is also the browser for everything else.
        command.args(apps::one_page_plays(cmd, args));
    }
    if let Some(real) = crate::gpu::vsscript_for(cmd) {
        command.env("VSSCRIPT_PATH", real);
    }
    // Per-tile env AFTER the session defaults above, so an override can also retarget
    // XDG_CURRENT_DESKTOP/QT_QPA_PLATFORMTHEME for a stubborn app.
    if let Some(ov) = overrides {
        for (k, v) in &ov.env {
            command.env(k, v);
        }
    }
    Ok(command)
}

#[tauri::command]
pub async fn get_catalog() -> Result<Vec<apps::App>, String> {
    blocking(apps::catalog).await
}

#[tauri::command]
pub async fn add_app(app: apps::App) -> Result<Vec<apps::App>, String> {
    blocking(move || config::add_app(app)).await?
}

#[tauri::command]
pub async fn remove_app(id: String) -> Result<Vec<apps::App>, String> {
    blocking(move || config::remove_app(&id)).await?
}

#[tauri::command]
pub async fn set_enhancement(id: String, mode: crate::enhance::Enhancement) -> Result<Vec<apps::App>, String> {
    blocking(move || config::set_enhancement(&id, mode)).await?
}

#[tauri::command]
pub async fn set_favorite(id: String, on: bool) -> Result<(), String> {
    blocking(move || config::set_favorite(id, on)).await?
}

#[tauri::command]
pub async fn add_recent_app(id: String) -> Result<(), String> {
    blocking(move || config::add_recent_app(id)).await?
}

/// Open Steam's per-game Properties dialog for the focused game.
#[tauri::command]
pub fn game_properties(appid: String) -> Result<(), String> {
    if !valid_appid(&appid) {
        return Err("invalid appid".into());
    }
    let mut steam = std::process::Command::new("steam");
    steam.arg(format!("steam://gameproperties/{appid}"));
    crate::proc::spawn_and_forget(steam)
        .map(|_| ())
        .map_err(|e| spawn_error("steam", &e))
}

/// Current media snapshot from the MPRIS watcher's state. The frontend calls this
/// once at mount — before its `media-changed` listener attaches — then relies on events.
/// Not on the main thread: which app a player belongs to can take a question to X11.
#[tauri::command(async)]
pub fn media_now_playing() -> Vec<mpris::MediaInfo> {
    mpris::players()
}

/// Control the MPRIS player `bus` (play-pause / next / previous) over the session bus.
#[tauri::command]
pub async fn media_control(action: String, bus: Option<String>) -> Result<(), String> {
    mpris::control(&action, bus.as_deref()).await
}

/// Quit the launcher. In a gamescope session this exits CLIENTCMD, which ends the
/// session and returns to the display manager. What is open is closed first.
#[tauri::command]
pub async fn quit(app: tauri::AppHandle) {
    let _ = blocking(watchdog::close_everything).await;
    app.exit(0);
}

/// Explicitly close OmniDeck-launched app groups and return to OmniDeck (UI / Ctrl+Alt+End).
/// The gamepad Guide button NEVER closes apps: tap switches, hold opens the overview.
/// Returns true if a signal reached a tracked app.
#[tauri::command]
pub fn close_current_app() -> bool {
    tracing::info!("closing every app OmniDeck started (Close & return)");
    watchdog::return_home()
}

/// Switch between Home and the last running owned app without closing it. With a launch
/// `id` (a Now Playing card's entry), bring THAT app's group forward like a deck card.
/// A stale id must never fall through to a different app.
#[tauri::command]
pub async fn switch_app(id: Option<String>) -> crate::switcher::SwitchResult {
    use crate::switcher::SwitchResult;
    blocking(move || match id.as_deref() {
        // A web tile's window can be in the browser that another tile started.
        Some(key) if crate::switcher::recent_apps().iter().find(|a| a.id.as_deref() == Some(key))
            .is_some_and(|a| crate::switcher::show_card(a.group, a.window)) => SwitchResult::App,
        Some(_) => SwitchResult::Unchanged,
        None => crate::switcher::home_toggle(),
    })
    .await
    .unwrap_or(SwitchResult::Unchanged)
}

/// True when OmniDeck is running as a gamescope session (vs. a window on the desktop). Lets
/// the UI relabel "Exit OmniDeck" as "Log out" — in a session, quitting returns to the greeter.
#[tauri::command]
pub fn in_gamescope_session() -> bool {
    crate::session::in_session()
}

/// Fetch missing vertical box art from SteamGridDB (no-op without a configured key). Cached.
#[tauri::command]
pub async fn grid_art(appid: String) -> Option<String> {
    if !valid_appid(&appid) {
        return None;
    }
    let key = config::load_or_create().settings.steamgriddb_key;
    steamgriddb::box_art(&appid, &key).await
}

/// SteamGridDB box art for an imported NON-Steam game that has no local art, looked up by its
/// title (exact normalised-title match only — see `steamgriddb::pick_match`). Takes the tile id
/// and resolves the title from the last library scan, so the webview can't turn this into an
/// arbitrary search proxy; the key never leaves the backend.
#[tauri::command]
pub async fn grid_art_for(id: String) -> Option<String> {
    let game = crate::sync::lock_or_recover(&LIBRARY, "commands.LIBRARY").iter().find(|g| g.id == id).cloned()?;
    if game.source == library::GameSource::Steam || game.art_box.is_some() {
        return None; // Steam has its appid path (grid_art); local art always wins
    }
    let stem = format!("{}_{}", game.source.as_str(), game.source_id);
    if !stem.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) {
        return None; // the stem becomes a cache file name
    }
    let key = config::load_or_create().settings.steamgriddb_key;
    steamgriddb::box_art_by_name(&stem, &game.name, &key).await
}

/// Fetch a web/streaming tile's site icon as a data URL (cached). `url` may be a bare
/// URL or our `--app=<url>` exec token; returns None for non-web entries. Network lookups
/// only happen when the user opted in (`settings.fetch_remote_icons`); otherwise only the
/// on-disk cache answers.
#[tauri::command]
pub async fn app_icon(url: String) -> Option<String> {
    // Ticket first, then the setting: a save that turns fetching off between the two still
    // stops this lookup (icons::network_ticket). Turning it off later cancels it mid-flight.
    let ticket = icons::network_ticket();
    let allow_network = config::load_or_create().settings.fetch_remote_icons;
    icons::favicon(&url, allow_network.then_some(ticket)).await
}

// --- Sleep timer (sleep_timer.rs) ---

/// Arm the sleep timer: pause playback in `minutes`. Re-setting REPLACES a running timer.
/// Deliberately not persisted across restarts (see sleep_timer.rs). Returns the initial
/// status so the UI can render the countdown without a second round-trip.
#[tauri::command]
pub fn set_sleep_timer(app: tauri::AppHandle, minutes: u32) -> Result<crate::sleep_timer::SleepTimerStatus, String> {
    crate::sleep_timer::set(app, minutes)
}

/// Cancel the sleep timer; false when none was armed (idempotent).
#[tauri::command]
pub fn cancel_sleep_timer() -> bool {
    crate::sleep_timer::cancel()
}

/// Remaining/total seconds of the armed timer, or None. The frontend calls this once at
/// mount (before its `sleep-timer-tick` listener attaches), then relies on events.
#[tauri::command]
pub fn get_sleep_timer() -> Option<crate::sleep_timer::SleepTimerStatus> {
    crate::sleep_timer::get()
}

#[cfg(test)]
mod tests {
    use super::{for_ipc, is_safe_browser_arg, mpv_start_flag, spawn_error, valid_backup_path};

    #[test]
    fn a_tile_of_ones_own_for_a_steam_game_is_that_game() {
        let of = |exec: &[&str]| super::steam_game_in(&exec.iter().map(|a| a.to_string()).collect::<Vec<_>>()).map(str::to_string);
        assert_eq!(of(&["steam", "steam://rungameid/570"]).as_deref(), Some("570"));
        assert_eq!(of(&["/usr/bin/steam", "steam://rungameid/570"]).as_deref(), Some("570"));
        for other in [
            &["steam"][..],
            &["steam", "steam://open/bigpicture"],
            &["steam", "-silent", "steam://rungameid/570"],
            &["steam", "steam://rungameid/570/../open"],
            &["steam", "steam://rungameid/9876543210987654321"], // a non-Steam game
            &["xdg-open", "steam://rungameid/570"],
        ] {
            assert_eq!(of(other), None, "{other:?}");
        }
    }

    /// Nothing secret crosses IPC: tokens, the PIN hash and the SteamGridDB key are masked,
    /// and the UI gets presence flags instead.
    #[test]
    fn ipc_config_masks_every_credential() {
        let mut cfg = crate::config::Config::default();
        cfg.settings.steamgriddb_key = "sgdb-secret".into();
        cfg.settings.pin_hash = "$argon2id$hash".into();
        cfg.media_server.token = "jf-secret".into();
        cfg.remote.token = "remote-secret".into();
        let out = for_ipc(cfg);
        assert_eq!(out.settings.steamgriddb_key, "");
        assert_eq!(out.settings.pin_hash, "");
        assert_eq!(out.media_server.token, "");
        assert_eq!(out.remote.token, "");
        assert_eq!((out.has_steamgriddb_key, out.has_pin), (Some(true), Some(true)));
        let json = serde_json::to_string(&out).unwrap();
        assert!(!json.contains("secret") && !json.contains("argon2"), "{json}");
        assert_eq!(for_ipc(crate::config::Config::default()).has_steamgriddb_key, Some(false));
    }

    /// Regression (review 2026-09-10, finding 2): the gate used to judge only the SPELLING of
    /// the path, while the writer resolved symlinks and wrote through them and restore read
    /// through them. Every rule below could therefore be satisfied by a link whose target
    /// broke all of them. These cases pin the "no links in backup IPC" policy on the real
    /// file and its real ancestry.
    #[test]
    fn backup_gate_refuses_symlinked_files_and_ancestors() {
        let dir = std::env::temp_dir().join(format!("omnideck-gate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // The pre-existing spelling rules still hold.
        assert!(valid_backup_path(std::path::Path::new("relative/backup.toml")).is_err());
        assert!(valid_backup_path(&dir.join("../backup.toml")).is_err());
        assert!(valid_backup_path(&dir.join(".hidden.toml")).is_err());
        assert!(valid_backup_path(&dir.join("backup.txt")).is_err());
        // ...and an ordinary visible destination in a real folder still passes.
        assert!(valid_backup_path(&dir.join("backup.toml")).is_ok());
        // A folder `backup_to` will create on the way is legitimate — only what already
        // exists can be a symlink.
        assert!(valid_backup_path(&dir.join("not-yet/backup.toml")).is_ok());

        // 1. A symlink AT the destination — the exact bypass: visible, .toml, non-hidden
        //    spelling, hidden non-TOML target.
        std::fs::create_dir_all(dir.join(".private")).unwrap();
        let secret = dir.join(".private/not-toml");
        std::fs::write(&secret, b"SECRET").unwrap();
        let link = dir.join("backup.toml");
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        assert!(valid_backup_path(&link).is_err(), "symlinked backup path was accepted");
        std::fs::remove_file(&link).unwrap();

        // 2. A symlink ABOVE the destination — same escape, one level up.
        let linked_dir = dir.join("Documents");
        std::os::unix::fs::symlink(dir.join(".private"), &linked_dir).unwrap();
        assert!(
            valid_backup_path(&linked_dir.join("backup.toml")).is_err(),
            "symlinked ancestor into a hidden directory was accepted"
        );
        std::fs::remove_file(&linked_dir).unwrap();

        // 3. A symlinked ancestor that resolves somewhere perfectly ordinary is still fine —
        //    the policy is about where the write LANDS, not about links as such.
        std::fs::create_dir_all(dir.join("real-folder")).unwrap();
        let ok_link = dir.join("Documents");
        std::os::unix::fs::symlink(dir.join("real-folder"), &ok_link).unwrap();
        assert!(valid_backup_path(&ok_link.join("backup.toml")).is_ok());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// On a 4K screen a 720p film had a window of 1280x720, and gamescope stretched it. And with
    /// keep-open in the user's mpv.conf the last picture stayed: no Home, no next episode.
    #[test]
    fn a_film_fills_the_screen_and_ends() {
        assert_eq!(super::film_flags(true), ["--keep-open=no", "--idle=no", "--fullscreen"]);
        assert_eq!(super::film_flags(false), ["--keep-open=no", "--idle=no"], "a window on the desktop");
    }

    #[test]
    fn start_flag_only_for_real_positive_positions() {
        assert_eq!(mpv_start_flag(None), None); // plain play, no resume point
        assert_eq!(mpv_start_flag(Some(0.0)), None); // "from the top" needs no flag
        assert_eq!(mpv_start_flag(Some(0.4)), None); // sub-second resume is noise
        assert_eq!(mpv_start_flag(Some(-30.0)), None); // negative is END-relative in mpv
        assert_eq!(mpv_start_flag(Some(f64::NAN)), None); // would render "--start=NaN"
        assert_eq!(mpv_start_flag(Some(f64::INFINITY)), None);
        assert_eq!(mpv_start_flag(Some(1.0)), Some("--start=1".into()));
        assert_eq!(mpv_start_flag(Some(2850.9)), Some("--start=2850".into())); // floors
    }

    #[test]
    fn spawn_errors_map_to_clear_messages() {
        // Drive real spawns so the io::Error kinds are the ones execvp actually produces.
        let cmd = "omnideck-test-no-such-binary";
        let e = std::process::Command::new(cmd).spawn().unwrap_err();
        assert_eq!(
            spawn_error(cmd, &e),
            format!("command not found: {cmd} (not an executable on PATH)")
        );

        // A file that exists but isn't executable -> permission denied, not "not found".
        let plain = std::env::temp_dir()
            .join(format!("omnideck-test-notexec-{}", std::process::id()));
        std::fs::write(&plain, "data").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o644)).unwrap();
        let cmd = plain.to_string_lossy();
        let e = std::process::Command::new(plain.as_os_str()).spawn().unwrap_err();
        assert_eq!(spawn_error(&cmd, &e), format!("cannot run {cmd}: permission denied"));
        let _ = std::fs::remove_file(&plain);
    }

    #[test]
    fn rejects_unsafe_browser_args() {
        assert!(is_safe_browser_arg("https://duckduckgo.com/?q=cats"));
        assert!(is_safe_browser_arg("--app=https://www.netflix.com"));
        assert!(is_safe_browser_arg("http://192.168.1.5:8080")); // local SearXNG over http
        assert!(!is_safe_browser_arg("--renderer-cmd-prefix=/bin/sh -c id")); // RCE flag
        assert!(!is_safe_browser_arg("--no-sandbox"));
        assert!(!is_safe_browser_arg("--app=file:///etc/passwd")); // non-http scheme
    }
}
