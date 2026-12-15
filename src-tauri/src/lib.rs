// OmniDeck — backend entrypoint: CLI dispatch, GPU env re-exec, and the Tauri builder.
//
// Module map:
//   commands   — the #[tauri::command] IPC surface (mirrored by src/lib/backend.ts)
//   gamepad    — gilrs input thread (evdev → typed Tauri events)
//   watchdog   — launch/exit tracking + gamescope focus return (STEAM_GAME atom)
//   gpu        — NVIDIA/WebKitGTK env re-exec (session-specific workarounds)
//   cli        — headless debug subcommands (probe/scan/config/gridart/catalog/media)
//   mpris      — event-driven Now Playing over the session bus
//   asset      — the omnideck:// protocol serving on-disk art
//   apps, capability, config, http, icons, library, steamgriddb — domain modules
mod apps;
mod artwork_cache;
mod asset;
mod audio;
mod background;
mod capability;
mod cef_pumpfix;
mod cli;
mod commands;
mod config;
mod gamepad;
mod gpu;
mod hotkey;
mod http;
mod icons;
mod library;
mod logging;
mod media_profiles;
mod media_server;
mod mpris;
mod navpad;
mod pin;
mod proc;
mod remote;
mod session;
mod signals;
mod sleep_timer;
mod steamgriddb;
mod switcher;
mod sync;
mod testhook;
mod update;
mod watchdog;

/// Start Steam early in the console session so Steam Input has created its virtual controller
/// before the first game process enumerates XInput slot 0. A cold `steam://rungameid` launch can
/// start the game before that device exists, leaving single-player games keyboard-only until
/// they are restarted. `-silent` initializes the client without replacing OmniDeck's UI.
fn warm_steam_if_session() {
    if !crate::session::in_session() {
        return;
    }
    std::thread::spawn(
        || match std::process::Command::new("steam").arg("-silent").spawn() {
            Ok(mut child) => {
                tracing::info!(
                    pid = child.id(),
                    "started Steam silently for session input readiness"
                );
                let _ = child.wait();
            }
            Err(error) => tracing::warn!(%error, "could not start Steam silently"),
        },
    );
}

/// The Chromium (CEF) webview runtime. Spike: `OMNIDECK_CEF_DEVTOOLS_PORT=<port>` opens the
/// DevTools protocol on localhost so the frame-rate harness can drive and sample the real UI.
/// Unauthenticated and machine-wide, so it is never on unless that variable names a port.
///
/// Spike-only diagnostics, both off by default: `OMNIDECK_CEF_SWITCHES="k=v,flag"` passes
/// Chromium switches through the builder (our own clap parser rejects them on argv), and
/// `OMNIDECK_CEF_NO_SANDBOX=1` drops Chromium's sandbox to isolate sandbox failures.
fn cef_runtime() -> tauri_runtime_cef::Cef {
    // Chromium's cookie-encryption key (os_crypt) otherwise comes from the desktop keyring. On
    // Plasma that is Secret Service -> ksecretd, which answers `Unlock` with a KWallet password
    // prompt; Chromium waits on it, so the first navigation never completes (seen 2026-12-15 on
    // r2d2: page stuck on the initial-load placeholder, DevTools eval timing out, fine on a fresh
    // private bus). Nobody can answer that prompt from the couch, and the only web origin here is
    // our own tauri.localhost — secrets live on the Rust side — so use Chromium's basic store.
    let mut cef = tauri_runtime_cef::Cef::default()
        .command_line_arg("password-store".to_string(), Some("basic".to_string()));
    if let Ok(switches) = std::env::var("OMNIDECK_CEF_SWITCHES") {
        for switch in switches.split(',').filter(|s| !s.is_empty()) {
            let (key, value) = match switch.split_once('=') {
                Some((k, v)) => (k.to_string(), Some(v.to_string())),
                None => (switch.to_string(), None),
            };
            tracing::warn!(%key, ?value, "CEF switch from OMNIDECK_CEF_SWITCHES (spike)");
            cef = cef.command_line_arg(key, value);
        }
    }
    if std::env::var_os("OMNIDECK_CEF_NO_SANDBOX").is_some() {
        tracing::warn!("Chromium sandbox DISABLED via OMNIDECK_CEF_NO_SANDBOX (spike)");
        cef = cef.sandbox(tauri_runtime_cef::SandboxPolicy::Disabled);
    }
    match std::env::var("OMNIDECK_CEF_DEVTOOLS_PORT").ok().and_then(|p| p.parse::<u16>().ok()) {
        Some(port) => {
            tracing::warn!(port, "CEF DevTools protocol listening on localhost (spike harness)");
            cef.remote_debugging(tauri_runtime_cef::RemoteDebugging::Port { port, allowed_origins: vec![] })
        }
        None => cef,
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Logging before anything that can warn (config parse errors surface in CLI runs too):
    // stderr + a rotating file under XDG_STATE_HOME — see logging.rs.
    logging::init();

    // Headless subcommands (parsed before the GPU re-exec); no subcommand = launch the GUI.
    if cli::handle() {
        return;
    }
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "OmniDeck starting");

    // Re-exec once with GPU-appropriate webview env (NVIDIA needs workarounds; Mesa doesn't).
    gpu::ensure_gpu_env();

    // Session teardown (gamescope SIGTERMs its client) must not strand switcher-frozen apps:
    // the RunEvent::Exit hook below never runs for a signal death. See signals.rs.
    signals::install(|sig| {
        tracing::info!(sig, "termination signal — thawing frozen app groups before exit");
        switcher::resume_stopped_groups();
    });

    tauri::Builder::default()
        .runtime(cef_runtime())
        // omnideck:// serves on-disk art files (Steam librarycache + our art cache) as URLs
        // instead of base64 data URLs pinned in reactive state — see asset.rs / NOTES-PERFORMANCE.
        .register_asynchronous_uri_scheme_protocol("omnideck", |_ctx, request, responder| {
            let path = request.uri().path().to_string();
            // blocking pool (reused threads) — a fast scroll fires dozens of these at once
            drop(tauri::async_runtime::spawn_blocking(move || responder.respond(asset::respond(&path))));
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_capability,
            commands::get_library,
            commands::get_art,
            commands::launch_game,
            commands::get_apps,
            commands::get_config,
            commands::save_settings,
            commands::save_appearance,
            commands::launch_command,
            commands::grid_art,
            commands::get_catalog,
            commands::save_apps,
            commands::save_favorites,
            commands::save_recent_apps,
            commands::backup_config,
            commands::restore_config,
            commands::game_properties,
            commands::media_now_playing,
            commands::media_control,
            commands::quit,
            commands::close_current_app,
            commands::switch_app,
            commands::in_gamescope_session,
            commands::power_action,
            commands::app_icon,
            commands::media_available,
            commands::media_sections,
            commands::media_browse,
            commands::media_poster,
            commands::media_set_played,
            commands::get_artwork,
            commands::media_play,
            commands::bg_image,
            commands::deck_open,
            commands::deck_list,
            commands::deck_show,
            commands::deck_close,
            commands::deck_cancel,
            commands::deck_home,
            audio::audio_outputs,
            audio::audio_set_output,
            gamepad::notify_activity,
            pin::set_pin,
            pin::verify_pin,
            pin::set_locked_categories,
            commands::check_update,
            commands::set_sleep_timer,
            commands::cancel_sleep_timer,
            commands::get_sleep_timer,
            remote::remote_status,
            remote::set_remote_enabled
        ])
        .setup(|app| {
            cef_pumpfix::install();
            warm_steam_if_session();
            let handle = app.handle().clone();
            std::thread::spawn(move || gamepad::gamepad_loop(handle));
            // Event-driven Now Playing: one session-bus watcher pushes `media-changed` events.
            tauri::async_runtime::spawn(mpris::watch(app.handle().clone()));
            // Session-only: global Ctrl+Alt+Home returns home while a launched app has focus.
            hotkey::spawn_if_session(app.handle().clone());
            // Phone remote: inert unless `[remote] enabled = true` (off by default).
            remote::spawn_if_enabled(app.handle().clone());
            // Session-only: record the real output mode (the fps meter can't prove it).
            gpu::log_session_display_mode();
            // Test-only FIFO control channel — inert without OMNIDECK_TEST_CONTROL.
            testhook::spawn_if_enabled(app.handle().clone());
            watchdog::set_steam_game_atom_if_gamescope();
            // In a gamescope session take the whole output: a windowed (e.g. 1280x720)
            // toplevel gets scaled/letterboxed by gamescope, so request real fullscreen
            // and let the webview render at the monitor's native resolution. On the
            // desktop we stay windowed (this only triggers inside gamescope).
            if crate::session::in_session() {
                use tauri::Manager;
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.set_fullscreen(true);
                }
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while running tauri application")
        .run(|_app, event| {
            // However the process ends (Quit button, window close, session teardown):
            // switcher-frozen app groups must not outlive us — SIGTERM can't wake a
            // SIGSTOPped process, so exiting without a CONT strands them stopped forever.
            if let tauri::RunEvent::Exit = event {
                switcher::resume_stopped_groups();
            }
        })
}
