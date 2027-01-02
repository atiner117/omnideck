// OmniDeck — backend entrypoint: CLI dispatch, GPU env re-exec, and the Tauri builder.
//
// Module map:
//   commands   — the #[tauri::command] IPC surface (mirrored by src/lib/backend.ts)
//   gamepad    — gilrs input thread (evdev → typed Tauri events)
//   pad_style  — whose button names the on-screen hints use
//   watchdog   — launch/exit tracking + gamescope focus return (STEAM_GAME atom)
//   gpu        — NVIDIA/WebKitGTK env re-exec (session-specific workarounds)
//   cli        — headless debug subcommands (probe/scan/config/gridart/catalog/media)
//   mpris      — event-driven Now Playing over the session bus
//   aside      — other windows stand aside while a Windows game comes back
//   asset      — the omnideck:// protocol serving on-disk art
//   apps, capability, config, http, icons, library, steamgriddb — domain modules
mod apps;
mod artwork_cache;
mod aside;
mod asset;
mod audio;
mod background;
mod capability;
mod cli;
mod commands;
mod config;
mod config_edit;
mod enhance;
#[cfg(test)]
mod docs_check;
mod film;
mod gamepad;
mod gpu;
mod heroic;
mod hotkey;
mod http;
mod icons;
mod keyboard;
mod library;
mod links;
mod logging;
mod lutris;
mod media_profiles;
mod media_server;
mod mpris;
mod navpad;
mod pad_style;
mod pause;
mod pin;
mod power_save;
mod proc;
mod remote;
mod session;
mod signals;
mod sleep_timer;
mod steamgriddb;
mod switcher;
mod sync;
mod testhook;
mod tracks;
mod update;
mod watchdog;
mod webview;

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
                proc::give_way(child.id());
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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Headless subcommands (parsed before the GPU re-exec); no subcommand = launch the GUI.
    let command = cli::parse();
    // Logging before anything that can warn: stderr, and for the GUI a rotating file under
    // XDG_STATE_HOME — see logging.rs.
    logging::init(command.is_none());
    if let Some(command) = command {
        return cli::run(command);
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
            commands::launch_library_game,
            commands::get_apps,
            commands::get_config,
            commands::save_settings,
            commands::save_appearance,
            commands::launch_command,
            commands::grid_art,
            commands::grid_art_for,
            commands::get_catalog,
            commands::add_app,
            commands::remove_app,
            commands::set_enhancement,
            commands::enhancement_blocker,
            commands::set_favorite,
            commands::add_recent_app,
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
            commands::open_cards,
            commands::deck_show,
            commands::deck_close,
            commands::deck_cancel,
            commands::deck_home,
            audio::audio_outputs,
            audio::audio_set_output,
            gamepad::notify_activity,
            pad_style::pad_style,
            pin::set_pin,
            pin::verify_pin,
            pin::set_locked_categories,
            power_save::set_power_save,
            commands::check_update,
            commands::page_error,
            commands::set_sleep_timer,
            commands::cancel_sleep_timer,
            commands::get_sleep_timer,
            remote::remote_status,
            remote::set_remote_enabled,
            keyboard::keyboard_pictures
        ])
        .setup(|app| {
            signals::outlive_the_session_bus();
            warm_steam_if_session();
            keyboard::init(app.handle().clone());
            let handle = app.handle().clone();
            std::thread::spawn(move || proc::keep_running("gamepad", || gamepad::gamepad_loop(handle.clone())));
            // Event-driven Now Playing: one session-bus watcher pushes `media-changed` events.
            tauri::async_runtime::spawn(mpris::watch(app.handle().clone()));
            // Session-only: global Ctrl+Alt+Home returns home while a launched app has focus.
            hotkey::spawn_if_session(app.handle().clone());
            // Phone remote: inert unless `[remote] enabled = true` (off by default).
            remote::spawn_if_enabled(app.handle().clone());
            // Session-only: record the real output mode (the fps meter can't prove it).
            gpu::log_session_display_mode();
            webview::watch(app.handle());
            // Test-only FIFO control channel — inert without OMNIDECK_TEST_CONTROL.
            testhook::spawn_if_enabled(app.handle().clone());
            watchdog::set_steam_game_atom_if_gamescope();
            // Session-only: adaptive sync only while a game is in front ([display]).
            power_save::spawn_if_session();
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
            match event {
                tauri::RunEvent::Exit => {
                    switcher::resume_stopped_groups();
                    // Hand VRR back if we turned it off (a no-op otherwise).
                    power_save::restore_on_exit();
                }
                tauri::RunEvent::WindowEvent { event: tauri::WindowEvent::Focused(focused), .. } => {
                    switcher::note_focus(focused);
                }
                _ => {}
            }
        })
}
