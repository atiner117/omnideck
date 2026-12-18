// OmniDeck — idle power save: let the GPU clock down while nobody is on the couch.
//
// Measured on the couch box (RTX 3090, gamescope 3.17.1 at 1080p288 with --adaptive-sync,
// 2026-12-18, NOTES-PERFORMANCE.md "Idle power"): with the deck on screen and nobody
// touching it the card sat in P0 with the memory clock pinned at 9751 MHz, ~119 W. Two
// things hold it there, and BOTH have to go:
//   * the deck never stops painting — the Waves wallpaper and the screensaver drift are
//     infinite CSS animations, so the webview commits a frame every vblank and gamescope
//     composites it (even under the screensaver's black veil);
//   * VRR at a high refresh rate — with adaptive sync on, the driver keeps the memory clock
//     at max even when no frame is drawn (web process frozen: still 115 W, P0).
// VRR off alone reaches P5 (~49 W); paused animations alone change nothing; both together
// reach P8 (~27 W) with the screen still on.
//
// So power save is a pair: the frontend pauses every animation (ScreensaverOverlay, at the
// blank stage) and asks the backend, through `set_power_save`, to turn gamescope's
// adaptive sync off; the next input turns it back on. The display is deliberately NOT
// blanked (gamescope's `drm_sleep_external_screen`): that saves only ~3 W more and would
// cut Sunshine's KMS capture, so a Moonlight client connecting to an idle box would stream
// a dead output.
//
// Guard rails:
//   * gamescope session only, and only when OmniDeck is the window gamescope presents — a
//     game or app in front keeps its VRR untouched (the frontend can't see input that goes
//     to a launched app, so its idle timer may expire mid-game);
//   * only when the gamescope hosting us was started with `--adaptive-sync`: gamescopectl
//     can set a convar but not read it back, so the command line is the only honest answer
//     to "what do we restore?". No flag → nothing to turn off, nothing to restore;
//   * VRR is restored only if WE turned it off, and on exit (see lib.rs RunEvent::Exit).
use std::process::Command;
use std::sync::Mutex;
use std::time::Duration;

/// True while VRR is off because of us (so the restore is ours to do).
static ENGAGED: Mutex<bool> = Mutex::new(false);

/// gamescopectl talks to gamescope over its private Wayland socket; a wedged compositor must
/// not hang the IPC thread.
const CTL_TIMEOUT: Duration = Duration::from_secs(2);

/// Does this gamescope command line enable adaptive sync? Pure, so it is unit-testable.
fn has_adaptive_sync_flag<S: AsRef<str>>(args: &[S]) -> bool {
    // Everything after `--` belongs to the client command line, not to gamescope.
    args.iter().map(AsRef::as_ref).take_while(|a| *a != "--").any(|a| a == "--adaptive-sync")
}

/// Is this argv gamescope itself? By argv[0]'s basename: the process `comm` is
/// `gamescope-wl` on 3.17 (the couch box), and `gamescopereaper` must not match.
fn is_gamescope<S: AsRef<str>>(args: &[S]) -> bool {
    args.first().and_then(|a0| std::path::Path::new(a0.as_ref()).file_name()).is_some_and(|n| n == "gamescope")
}

/// argv of `pid` from /proc, split on NULs.
fn cmdline(pid: u32) -> Option<Vec<String>> {
    let raw = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    Some(raw.split(|&b| b == 0).filter(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned()).collect())
}

fn parent_pid(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // `pid (comm) state ppid …` — comm may contain spaces/parens, so split after the last ')'.
    stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
}

/// The command line of the nearest `gamescope` ancestor (gamescope → gamescopereaper →
/// [session child] → omnideck). None when we are not under gamescope.
fn gamescope_cmdline() -> Option<Vec<String>> {
    let mut pid = parent_pid(std::process::id())?;
    for _ in 0..16 {
        if pid <= 1 {
            return None;
        }
        if let Some(args) = cmdline(pid).filter(|a| is_gamescope(a)) {
            return Some(args);
        }
        pid = parent_pid(pid)?;
    }
    None
}

fn set_adaptive_sync(on: bool) -> bool {
    let mut cmd = Command::new("gamescopectl");
    cmd.args(["adaptive_sync", if on { "1" } else { "0" }]);
    match crate::proc::output_with_timeout(cmd, CTL_TIMEOUT) {
        Some(out) if out.status.success() => true,
        Some(out) => {
            tracing::warn!("power save: gamescopectl adaptive_sync exited {}", out.status);
            false
        }
        None => {
            tracing::warn!("power save: gamescopectl unavailable or timed out");
            false
        }
    }
}

/// Engage (`on`) or release power save. Returns whether VRR is now off because of us.
/// Idempotent: the frontend may repeat either call.
pub fn set(on: bool) -> bool {
    let mut engaged = crate::sync::lock_or_recover(&ENGAGED, "power_save.engaged");
    if !on {
        if *engaged {
            // Clear the flag even if the restore fails: a later retry has nothing better to
            // go on, and gamescope exits with the session anyway.
            *engaged = false;
            if set_adaptive_sync(true) {
                tracing::info!("power save: input — adaptive sync restored");
            }
        }
        return false;
    }
    if *engaged {
        return true;
    }
    if !crate::session::in_session() || !crate::switcher::omnideck_in_front() {
        return false;
    }
    if !gamescope_cmdline().is_some_and(|args| has_adaptive_sync_flag(&args)) {
        // Once per process: the frontend re-asks every 30 s while idle.
        static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
            tracing::info!("power save: gamescope runs without --adaptive-sync — nothing to turn off");
        }
        return false;
    }
    if set_adaptive_sync(false) {
        *engaged = true;
        tracing::info!("power save: idle — adaptive sync off until the next input");
    }
    *engaged
}

/// Frontend entry point (ScreensaverOverlay). Runs off the IPC thread: it shells out.
#[tauri::command]
pub async fn set_power_save(on: bool) -> bool {
    tauri::async_runtime::spawn_blocking(move || set(on)).await.unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::{has_adaptive_sync_flag, is_gamescope};

    #[test]
    fn gamescope_is_found_by_argv0_not_comm() {
        assert!(is_gamescope(&["gamescope", "-f"]));
        assert!(is_gamescope(&["/usr/bin/gamescope", "-f"]));
        assert!(!is_gamescope(&["gamescopereaper", "--", "omnideck"]));
        assert!(!is_gamescope(&["bash", "/usr/local/bin/omnideck-session"]));
        assert!(!is_gamescope::<&str>(&[]));
    }

    #[test]
    fn adaptive_sync_flag_is_read_from_gamescope_args_only() {
        let session = ["gamescope", "-f", "--adaptive-sync", "-r", "288", "--", "omnideck"];
        assert!(has_adaptive_sync_flag(&session));
        let without = ["gamescope", "-f", "-r", "120", "--", "omnideck"];
        assert!(!has_adaptive_sync_flag(&without));
        // The flag in the CLIENT's command line (after `--`) is not gamescope's.
        let client_only = ["gamescope", "-f", "--", "sh", "-c", "x --adaptive-sync"];
        assert!(!has_adaptive_sync_flag(&client_only));
        let client_arg = ["gamescope", "--", "app", "--adaptive-sync"];
        assert!(!has_adaptive_sync_flag(&client_arg));
    }

    #[test]
    fn releasing_without_engaging_is_a_no_op() {
        // Never touches gamescope: nothing was engaged by this process.
        assert!(!super::set(false));
    }
}
