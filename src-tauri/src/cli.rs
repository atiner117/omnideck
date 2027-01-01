// OmniDeck — headless CLI surface (debug/inspection helpers, no window opens).
// With no subcommand, OmniDeck launches its GUI. Parsed BEFORE the GPU re-exec so a CLI
// invocation never triggers it. clap gives --version/--help and rejects unknown flags.
use clap::Parser;

#[derive(Parser)]
#[command(name = "omnideck", version, about = "10-foot, controller-first media & game launcher for Linux")]
struct Cli {
    #[command(subcommand)]
    command: Option<CliCommand>,
}

#[derive(clap::Subcommand)]
pub enum CliCommand {
    /// Capability probe: tier + GPU/KMS/Vulkan detection (human-readable + JSON)
    Probe,
    /// Scan the Steam library
    Scan,
    /// Print the resolved config (path + settings + apps)
    Config,
    /// Fetch + cache SteamGridDB box art for an appid (needs steamgriddb_key in config)
    Gridart {
        /// Steam appid, e.g. 570
        appid: String,
    },
    /// List the bundled app/media catalog
    Catalog,
    /// Snapshot MPRIS players on the session bus (what Now Playing would show)
    Media,
    /// Probe the configured media server (sections + first library's items)
    Mediasrv,
    /// Mark a media-server item watched (or unwatched with --un) and read the result back —
    /// the headless equivalent of pressing West/W on the couch. Ids come from `mediasrv`.
    Watched {
        /// Jellyfin item id (the `id=` values printed by `omnideck mediasrv`)
        id: String,
        /// Clear the watched flag instead of setting it
        #[arg(long = "un")]
        un: bool,
    },
    /// What the TV in `[tv]` shows, and which tiles open there. --open and --back try it out
    Tv {
        /// Open this link on the TV, e.g. https://www.netflix.com/title
        #[arg(long, value_name = "LINK")]
        open: Option<String>,
        /// Switch the TV back to `[tv] input`
        #[arg(long, conflicts_with = "open")]
        back: bool,
    },
    /// Render + report the auto-generated mpv profile set (VapourSynth interpolation)
    Mpvprofiles,
    /// Downscale a wallpaper into the display-sized cache and report the result
    Bgprep {
        /// Path to the source image
        path: String,
    },
    /// Show the rotating log files and tail the newest one (session crashes land here —
    /// stderr is buried in the display manager's log)
    Logs {
        /// How many lines from the end of the newest log to print
        #[arg(short = 'n', long, default_value_t = 50)]
        lines: usize,
        /// Print only the newest log file's path (for `tail -f $(omnideck logs --path)`)
        #[arg(long)]
        path: bool,
    },
    /// One-shot support bundle: version, session, GPU/capability, config health,
    /// library/playback/controller status — paste this into a bug report
    Doctor {
        /// Delete the artwork disk cache before reporting (it refills from the media
        /// server on demand; use when posters look stale/corrupt or to reclaim disk)
        #[arg(long)]
        clear_art_cache: bool,
    },
}

async fn tv(open: Option<String>, back: bool) -> Result<(), String> {
    let mut cfg = crate::config::load_or_create();
    let tv = crate::tv::Tv::new(&cfg.tv)?;
    let print = |s: &crate::tv::Shows| println!("the TV is {}, app: {}", if s.on { "on" } else { "off" }, s.app.as_deref().unwrap_or("(not said)"));
    let before = tv.shows().await?;
    print(&before);
    if let Some(link) = open {
        tv.open_link(&link).await?;
    } else if back {
        println!("{}", if tv.to_our_input(&before).await? { "switched back" } else { "asked, but it still shows the same" });
    } else {
        println!("streaming_on_tv: {}", cfg.settings.streaming_on_tv);
        cfg.settings.streaming_on_tv = true;
        for a in &cfg.apps {
            if let Some(what) = crate::tv::for_tile(&cfg, &a.id, &a.exec) { println!("  · {} → {}", a.id, what.link()); }
        }
        return Ok(());
    }
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    print(&tv.shows().await?);
    Ok(())
}

/// The `omnideck.<date>.log` files in the state dir, oldest → newest. The date-stamped
/// names sort chronologically, so a plain name sort is a time sort.
fn log_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut logs: Vec<std::path::PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("omnideck.") && n.ends_with(".log"))
        })
        .collect();
    logs.sort();
    logs
}

fn logs(lines: usize, path_only: bool) {
    let Some(dir) = crate::logging::state_dir() else {
        println!("logs: no state dir ($XDG_STATE_HOME and $HOME both unset)");
        return;
    };
    let files = log_files(&dir);
    let Some(newest) = files.last() else {
        println!("logs: no log files in {} (has OmniDeck run on this account?)", dir.display());
        return;
    };
    if path_only {
        println!("{}", newest.display());
        return;
    }
    println!("log dir: {}", dir.display());
    for f in &files {
        let size = std::fs::metadata(f).map(|m| m.len()).unwrap_or(0);
        println!("  {:>7} KiB  {}", size / 1024, f.display());
    }
    match std::fs::read_to_string(newest) {
        Ok(text) => {
            let all: Vec<&str> = text.lines().collect();
            let start = all.len().saturating_sub(lines);
            println!("\n--- last {} of {} line(s): {} ---", all.len() - start, all.len(), newest.display());
            for l in &all[start..] {
                println!("{l}");
            }
        }
        Err(e) => println!("logs: couldn't read {}: {e}", newest.display()),
    }
}

/// One line describing an item's watch state: what the ✓ marker and the resume sub-label on
/// a browse row are drawn from, so a mismatch between them is visible here.
fn watch_state(i: &crate::media_server::MediaItem) -> String {
    format!(
        "{} [{}] played={} resume={}",
        i.name,
        i.kind,
        match i.played {
            Some(p) => p.to_string(),
            None => "(none)".into(),
        },
        match i.position_secs {
            Some(s) => format!("{}m{:02}s", s / 60, s % 60),
            None => "-".into(),
        },
    )
}

/// `omnideck watched <id> [--un]` — the headless mirror of West/W on a browse row. Reads the
/// item, flips the flag through the same `PlayedItems` transport the couch uses, then reads it
/// back: the response body can claim success while a redirect downgraded the verb to a GET, so
/// only the re-read proves the change landed. Marking watched also clears the server-side
/// resume point (Jellyfin's behaviour), which is why both fields print.
fn watched(id: &str, un: bool) {
    let Some(srv) = crate::media_server::server() else {
        println!("no media server configured (config [media_server] or shim pairing)");
        return;
    };
    let played = !un;

    // Best-effort: a read failure here doesn't say anything about the write, and the write is
    // the point of the subcommand — report it and carry on.
    match tauri::async_runtime::block_on(srv.item(id)) {
        Ok(i) => println!("before: {}", watch_state(&i)),
        Err(e) => println!("before: unavailable ({e})"),
    }

    println!("{} {id} …", if played { "marking watched:" } else { "clearing watched:" });
    match tauri::async_runtime::block_on(srv.set_played(id, played)) {
        Ok(()) => println!("  set_played -> OK (server acknowledged)"),
        // Not an early return: the re-read below is exactly what distinguishes "refused, nothing
        // changed" from "errored after applying".
        Err(e) => println!("  set_played -> FAILED: {e}"),
    }

    match tauri::async_runtime::block_on(srv.item(id)) {
        Ok(i) => {
            println!("after:  {}", watch_state(&i));
            match i.played {
                Some(got) if got == played => println!("VERIFIED: server reports played={got}"),
                Some(got) => println!("MISMATCH: server reports played={got}, expected {played}"),
                None => println!("UNKNOWN: server returned no watch state for this item"),
            }
        }
        Err(e) => println!("after:  unavailable ({e}) — could not verify"),
    }
}

/// The `doctor` support bundle. Offline on purpose (no update check, no media-server
/// round-trips — `omnideck mediasrv` covers those): a bug reporter shouldn't need working
/// networking to produce the bundle. Secrets never print — the config section reports
/// key/token PRESENCE, not values.
fn doctor(clear_art_cache: bool) {
    println!("OmniDeck doctor — v{}", env!("CARGO_PKG_VERSION"));
    println!();

    if clear_art_cache {
        match crate::artwork_cache::clear() {
            Ok(()) => println!("art cache cleared (refills from the media server on demand)\n"),
            Err(e) => println!("art cache clear FAILED: {e}\n"),
        }
    }

    // Session: the single biggest behavior fork in the app (fullscreen, hotkeys, navpad).
    println!("[session]");
    println!("  gamescope session: {}", crate::session::in_session());
    println!("  DISPLAY:           {}", std::env::var("DISPLAY").unwrap_or_else(|_| "(unset)".into()));
    println!("  XDG_SESSION_TYPE:  {}", std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "(unset)".into()));
    match crate::gpu::session_display_mode() {
        Some((w, h, hz)) => println!("  display mode:      {w}x{h} @ {hz:.1} Hz"),
        None => println!("  display mode:      unknown (RandR probe only works in-session)"),
    }
    println!();

    println!("[capability]");
    print!("{}", crate::capability::report(&crate::capability::probe()));
    println!();

    // Config health: path + parse state + a few load-bearing facts. Presence-only for
    // credentials — a doctor bundle gets pasted into public issues.
    let cfg = crate::config::load_or_create();
    println!("[config]");
    println!("  path:         {}", cfg.config_path);
    match &cfg.config_error {
        Some(e) => println!("  state:        BROKEN — {e}"),
        None => println!("  state:        ok"),
    }
    println!("  apps:         {} tile(s)", cfg.apps.len());
    println!("  favorites:    {}", cfg.favorites.len());
    println!("  steamgriddb:  {}", if cfg.settings.steamgriddb_key.is_empty() { "no key" } else { "key set" });
    println!(
        "  media server: {}",
        if crate::media_server::server().is_some() {
            "configured (config or adopted shim pairing)"
        } else {
            "not configured"
        }
    );
    println!();

    println!("[library]");
    let lib = crate::library::scan();
    let count = |src| lib.games.iter().filter(|g| g.source == src).count();
    println!("  steam games:  {}", count(crate::library::GameSource::Steam));
    println!("  lutris games: {}", count(crate::library::GameSource::Lutris));
    println!(
        "  heroic games: {} (epic {}, gog {}, amazon {})",
        count(crate::library::GameSource::Epic) + count(crate::library::GameSource::Gog) + count(crate::library::GameSource::Amazon),
        count(crate::library::GameSource::Epic),
        count(crate::library::GameSource::Gog),
        count(crate::library::GameSource::Amazon)
    );
    for problem in &lib.errors {
        println!("  problem:      {problem}");
    }
    println!();

    // Artwork disk cache (artwork_cache.rs): posters served from disk across boots.
    let art = crate::artwork_cache::stats();
    println!("[art cache]");
    match &art.dir {
        Some(d) => println!("  dir:     {}", d.display()),
        None => println!("  dir:     unavailable ($XDG_CACHE_HOME and $HOME both unset)"),
    }
    println!(
        "  size:    {} entries, {:.1} MB of {} MB budget (art_cache_mb)",
        art.entries,
        art.bytes as f64 / (1024.0 * 1024.0),
        art.budget_bytes / (1024 * 1024),
    );
    println!();

    // Playback stack: mpv presence decides direct-play; VapourSynth decides interpolation.
    println!("[playback]");
    println!(
        "  mpv:                 {}",
        if crate::apps::has_bin("mpv") { "found" } else { "MISSING — media tiles fall back to jellyfinmediaplayer" }
    );
    println!(
        "  jellyfinmediaplayer: {}",
        if crate::apps::has_bin("jellyfinmediaplayer") { "found" } else { "not installed" }
    );
    println!(
        "  mpv VapourSynth:     {}",
        if crate::media_profiles::vapoursynth_available() {
            "yes (auto-profiles eligible)"
        } else {
            "no (bare launch; install a VapourSynth-enabled mpv for interpolation)"
        }
    );
    // Optional GPU engines for F4 `ai` (interpolate-rife.vpy falls back to CPU without them).
    for line in crate::media_profiles::interp_plugins_lines() {
        println!("    {line}");
    }
    println!();

    // Controllers, through the same gilrs path the app uses (evdev, no window needed).
    println!("[controllers]");
    match gilrs::Gilrs::new() {
        Ok(g) => {
            let pads: Vec<String> = g.gamepads().map(|(_, p)| p.name().to_string()).collect();
            if pads.is_empty() {
                println!("  none detected (check /dev/input permissions — user in `input` group?)");
            } else {
                for p in &pads {
                    println!("  · {p}");
                }
            }
        }
        Err(e) => println!("  gilrs init FAILED: {e}"),
    }
    println!();
    println!("(network probes are separate on purpose: `omnideck mediasrv` tests the media server)");
}

/// The headless subcommand in argv; None launches the GUI.
pub fn parse() -> Option<CliCommand> {
    Cli::parse().command
}

pub fn run(command: CliCommand) {
    match command {
        CliCommand::Probe => {
            let cap = crate::capability::probe();
            print!("{}", crate::capability::report(&cap));
            println!(
                "\n--- json ---\n{}",
                serde_json::to_string_pretty(&cap).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
            );
        }
        CliCommand::Scan => {
            let lib = crate::library::scan();
            print!("{}", crate::library::report(&lib));
            // What the UI will actually show: imports a hand-made [[apps]] tile already covers
            // are dropped (library::dedupe_against_apps).
            let mut shown = lib.games.clone();
            crate::library::dedupe_against_apps(&mut shown, &crate::config::load_or_create().apps);
            let covered: Vec<&str> = lib
                .games
                .iter()
                .filter(|g| !shown.iter().any(|s| s.id == g.id))
                .map(|g| g.id.as_str())
                .collect();
            if !covered.is_empty() {
                println!("  covered by a launcher tile in config.toml (not shown twice): {}", covered.join(", "));
            }
        }
        CliCommand::Config => {
            let cfg = crate::config::load_or_create();
            print!("{}", crate::config::report(&cfg));
        }
        CliCommand::Gridart { appid } => {
            let key = crate::config::load_or_create().settings.steamgriddb_key;
            if key.is_empty() {
                println!("gridart: no steamgriddb_key set in config.toml [settings]");
            } else {
                let got =
                    tauri::async_runtime::block_on(crate::steamgriddb::box_art(&appid, &key)).is_some();
                println!(
                    "gridart {appid}: {}",
                    if got { "OK (box art cached)" } else { "no result / network error" }
                );
            }
        }
        CliCommand::Catalog => {
            for a in crate::apps::catalog() {
                println!("{} {}  [{}]", a.icon, a.name, a.exec.join(" "));
            }
        }
        CliCommand::Media => {
            print!("{}", tauri::async_runtime::block_on(crate::mpris::report()));
        }
        CliCommand::Mpvprofiles => {
            print!("{}", crate::media_profiles::report());
        }
        CliCommand::Bgprep { path } => {
            let src = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            match crate::background::prepared(&path, None) {
                Some(out) => {
                    let dst = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
                    println!(
                        "bgprep OK: {} ({} KiB) -> {} ({} KiB)",
                        path, src / 1024, out.display(), dst / 1024
                    );
                }
                None => println!("bgprep FAILED for {path} (unreadable or undecodable)"),
            }
        }
        CliCommand::Logs { lines, path } => logs(lines, path),
        CliCommand::Watched { id, un } => watched(&id, un),
        CliCommand::Doctor { clear_art_cache } => doctor(clear_art_cache),
        CliCommand::Tv { open, back } => {
            if let Err(e) = tauri::async_runtime::block_on(tv(open, back)) {
                println!("tv: {e}");
                std::process::exit(1);
            }
        }
        CliCommand::Mediasrv => {
            let Some(srv) = crate::media_server::server() else {
                println!("no media server configured (config [media_server] or shim pairing)");
                return;
            };
            match tauri::async_runtime::block_on(srv.sections()) {
                Err(e) => println!("sections FAILED: {e}"),
                Ok(s) => {
                    println!("server: {}", s.server_name);
                    println!("resume: {} item(s)", s.resume.len());
                    for i in s.resume.iter().take(3) {
                        println!("  · {} [{}] {:.0}%", i.name, i.kind, i.played_pct.unwrap_or(0.0));
                    }
                    println!("latest: {} item(s)", s.latest.len());
                    for i in s.latest.iter().take(3) {
                        println!("  · {} [{}]", i.name, i.kind);
                    }
                    println!("libraries:");
                    for l in &s.libraries {
                        println!("  · {} ({}) id={}", l.name, l.kind, l.id);
                    }
                    if let Some(l) = s.libraries.first() {
                        match tauri::async_runtime::block_on(srv.browse(&l.id)) {
                            Err(e) => println!("browse({}) FAILED: {e}", l.name),
                            Ok(items) => {
                                println!("{}: {} item(s), first 5:", l.name, items.len());
                                for i in items.iter().take(5) {
                                    println!("  · {} [{}] {} min", i.name, i.kind, i.runtime_mins.unwrap_or(0));
                                }
                                if let Some(first) = items.first() {
                                    let p = tauri::async_runtime::block_on(srv.poster(&first.id));
                                    println!("poster({}) -> {:?}", first.name, p);
                                    // One byte of the direct stream proves the play path
                                    // without downloading a movie. stream_url() carries no
                                    // credential — the login is the same header mpv sends.
                                    let status = tauri::async_runtime::block_on(async {
                                        use reqwest::header::{HeaderMap, HeaderValue, RANGE};
                                        let range = HeaderValue::from_static("bytes=0-0");
                                        crate::http::server_send(
                                            reqwest::Method::GET,
                                            &srv.stream_url(&first.id),
                                            srv.auth(),
                                            HeaderMap::from_iter([(RANGE, range)]),
                                        )
                                        .await
                                        .map(|r| r.status().to_string())
                                    });
                                    println!("stream({}) -> {:?}", first.name, status);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Cli, CliCommand};
    use clap::Parser;

    #[test]
    fn watched_parses_the_id_and_the_un_flag() {
        // The argv shape is the whole contract of a debug subcommand — pin it so a rename
        // can't silently make the couch-test recipe in CLAUDE.md wrong.
        let set = Cli::try_parse_from(["omnideck", "watched", "abc123"]).expect("id-only form");
        assert!(matches!(set.command, Some(CliCommand::Watched { ref id, un: false }) if id == "abc123"));

        let clear = Cli::try_parse_from(["omnideck", "watched", "abc123", "--un"]).expect("--un form");
        assert!(matches!(clear.command, Some(CliCommand::Watched { un: true, .. })));

        // The id is positional and required: a bare `watched` is a usage error, never a
        // mutating call with an empty id.
        assert!(Cli::try_parse_from(["omnideck", "watched"]).is_err());
    }

    #[test]
    fn watch_state_reports_missing_fields_without_guessing() {
        // An item the server has no UserData for must not read as "unwatched" — the CLI is a
        // verification tool, so "the server didn't say" prints as its own thing.
        let bare = crate::media_server::MediaItem {
            id: "x".into(),
            name: "Untouched".into(),
            kind: "Movie".into(),
            // #88 made this field required; this literal was written before it existed.
            is_folder: None,
            overview: None,
            played_pct: None,
            runtime_mins: None,
            series: None,
            position_secs: None,
            played: None,
            season: None,
            episode: None,
        };
        let line = super::watch_state(&bare);
        assert!(line.contains("played=(none)"), "{line}");
        assert!(line.contains("resume=-"), "{line}");

        let watched = crate::media_server::MediaItem {
            played: Some(true),
            position_secs: Some(3661),
            ..bare
        };
        let line = super::watch_state(&watched);
        assert!(line.contains("played=true"), "{line}");
        assert!(line.contains("resume=61m01s"), "{line}");
    }
}
