// OmniDeck — VRR follows the window in front, and idle power save lets the GPU clock down.
//
// Measured on the couch box (RTX 3090, gamescope 3.17.1 at 1080p288 with --adaptive-sync,
// 2026-12-18, NOTES-PERFORMANCE.md "Idle power"): with the deck on screen and nobody
// touching it the card sat in P0 with the memory clock pinned at 9751 MHz, ~119 W. Two
// things hold it there:
//   * VRR at a high refresh rate — with adaptive sync on, the driver keeps the memory clock
//     at max even when no frame is drawn (web process frozen: still 115 W, P0);
//   * the deck never stops painting — the Waves wallpaper and the screensaver drift are
//     infinite CSS animations, so the webview commits a frame every vblank and gamescope
//     composites it (even under the screensaver's black veil).
// VRR off alone reaches P5 (~49 W); paused animations alone change nothing; both together
// reach P8 (~27 W) with the screen still on.
//
// So there are two halves:
//   * **VRR only while a game is in front** (`[display] vrr_games_only`, default on): a
//     watcher thread wakes on gamescope's `GAMESCOPE_FOCUSED_WINDOW` root property and runs
//     `gamescopectl adaptive_sync 1` when a game is presented, `0` for the deck, Big Picture
//     and non-game apps (PWAs, mpv). A launcher UI gains nothing from VRR; a game does.
//   * **Idle power save** (`[screensaver] power_save`): from the screensaver's blank stage
//     the frontend pauses every animation and calls `set_power_save(true)`. With the policy
//     above VRR is already off on the deck; with `vrr_games_only = false` this is what turns
//     it off while idle, and the next input brings it back.
// The display is deliberately NOT blanked (gamescope's `drm_sleep_external_screen`): that
// saves only ~3 W more and would cut Sunshine's KMS capture, so a Moonlight client
// connecting to an idle box would stream a dead output.
//
// Guard rails:
//   * gamescope session only, and only when the gamescope hosting us was started with
//     `--adaptive-sync`: gamescopectl can set a convar but not read it back, so the command
//     line is the only honest answer to "what do we restore?". No flag → nothing to do;
//   * a window we cannot identify (no pid, a game a running Lutris took over, a namespaced
//     pid) counts as a game: VRR is never taken away from something that might need it;
//   * VRR is restored only if WE touched it, and on exit (lib.rs RunEvent::Exit). A
//     gamescopectl call that fails or times out leaves the state unknown, never assumed: the
//     next reconcile sends the wanted value again, and a failed restore is retried at once.
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// What gamescope is presenting, as far as VRR is concerned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Front {
    /// OmniDeck's own window.
    Deck,
    /// A game — or anything we cannot identify (see header).
    Game,
    /// A known non-game: Big Picture / the Steam client, a launched PWA or app, mpv.
    App,
}

/// The facts `switcher::front_kind` gathers about gamescope's focused window. Kept apart from
/// the X queries so the decision is unit-testable.
#[derive(Clone, Copy, Debug, Default)]
pub struct FrontFacts {
    /// `GAMESCOPE_FOCUSED_WINDOW` is set (we are under gamescope and something is focused).
    pub focused: bool,
    /// The focused window's `_NET_WM_PID`.
    pub pid: Option<u32>,
    /// Its `STEAM_GAME` value. 769 is Big Picture (and OmniDeck's own stamp); anything else
    /// is a Steam game's appid.
    pub steam_appid: Option<u32>,
    /// When the pid belongs to a group we launched: whether that launch was a game.
    pub owned_game: Option<bool>,
}

/// Steam's "main application" appid: Big Picture, and the stamp OmniDeck puts on itself.
const STEAM_MAIN_APPID: u32 = 769;

pub fn classify(f: FrontFacts, me: u32) -> Front {
    if !f.focused {
        return Front::Game; // nothing to go on: leave VRR as gamescope was started
    }
    if f.pid == Some(me) {
        return Front::Deck;
    }
    if let Some(appid) = f.steam_appid {
        return if appid == STEAM_MAIN_APPID { Front::App } else { Front::Game };
    }
    match f.owned_game {
        Some(false) => Front::App,
        _ => Front::Game,
    }
}

/// Should VRR be off for this front window? Pure.
fn want_off(front: Front, idle: bool, games_only: bool) -> bool {
    match front {
        Front::Game => false,
        Front::Deck => games_only || idle,
        Front::App => games_only,
    }
}

/// gamescope's adaptive sync as far as we know. The convar cannot be read back, so this is what
/// the last `gamescopectl` call confirmed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Vrr {
    /// On: as gamescope was started, or restored by us.
    On,
    /// Off because of us (so the restore is ours to do).
    Off,
    /// The last call failed or timed out; it may or may not have taken effect.
    Unknown,
}

struct State {
    vrr: Vrr,
    /// The frontend reported the blank stage (idle power save).
    idle: bool,
    /// Exit has run: never turn VRR off again.
    exiting: bool,
}

static STATE: Mutex<State> = Mutex::new(State { vrr: Vrr::On, idle: false, exiting: false });

/// `[display] vrr_games_only`, read once when the watcher starts (a relaunch applies changes,
/// like `[input]`). True only while the watcher runs, so otherwise only idle power save acts.
static GAMES_ONLY: AtomicBool = AtomicBool::new(false);

/// gamescopectl talks to gamescope over its private Wayland socket; a wedged compositor must
/// not hang the IPC thread.
const CTL_TIMEOUT: Duration = Duration::from_secs(2);

/// Focus flips several times while the switcher hides/shows windows; act once it settles.
const SETTLE: Duration = Duration::from_millis(250);

/// ...but never wait longer than this. With a game in front gamescope 3.17 rewrites both focus
/// properties on every frame (60 times a second, same values), so it never goes quiet, and
/// waiting for quiet alone left VRR off for the whole game.
const MAX_SETTLE: Duration = Duration::from_secs(1);

/// A failed restore would leave a game without VRR until the next focus change: try again.
const RESTORE_RETRIES: u32 = 3;
const RETRY_DELAY: Duration = Duration::from_secs(1);

/// Longest pause between attempts to reconnect the focus watcher.
const MAX_RECONNECT: Duration = Duration::from_secs(60);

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

/// Can we manage VRR at all? Session + a gamescope started with `--adaptive-sync`. The
/// ancestor's argv cannot change under us (a gamescope restart restarts us), so it is read once.
fn controllable() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    crate::session::in_session()
        && *FLAG.get_or_init(|| {
            let on = gamescope_cmdline().is_some_and(|args| has_adaptive_sync_flag(&args));
            if !on {
                tracing::info!("vrr: gamescope runs without --adaptive-sync — nothing to manage");
            }
            on
        })
}

fn set_adaptive_sync(on: bool) -> bool {
    let mut cmd = Command::new("gamescopectl");
    cmd.args(["adaptive_sync", if on { "1" } else { "0" }]);
    match crate::proc::output_with_timeout(cmd, CTL_TIMEOUT) {
        Some(out) if out.status.success() => true,
        Some(out) => {
            tracing::warn!("vrr: gamescopectl adaptive_sync exited {}", out.status);
            false
        }
        None => {
            tracing::warn!("vrr: gamescopectl unavailable or timed out");
            false
        }
    }
}

/// Send the wanted VRR state unless gamescope already confirmed it. Returns whether a call was
/// made and succeeded. `send` is `set_adaptive_sync`, injected so the state logic is testable.
fn apply(st: &mut State, off: bool, send: impl FnOnce(bool) -> bool) -> bool {
    let want = if off { Vrr::Off } else { Vrr::On };
    if st.vrr == want {
        return false;
    }
    let ok = send(!off);
    st.vrr = if ok { want } else { Vrr::Unknown };
    ok
}

/// Bring gamescope's VRR in line with the front window and the idle state. Returns false when
/// VRR should be on but gamescope did not confirm it, i.e. the caller should try again.
fn reconcile(st: &mut State, why: &str) -> bool {
    if st.exiting || !controllable() {
        return true;
    }
    let front = crate::switcher::front_kind();
    let off = want_off(front, st.idle, GAMES_ONLY.load(Ordering::Relaxed));
    if apply(st, off, set_adaptive_sync) {
        tracing::info!("vrr: {} ({front:?} in front, {why})", if off { "off" } else { "on" });
    }
    off || st.vrr == Vrr::On
}

/// Reconcile, retrying a failed restore. The lock is dropped between tries and the front window
/// is read afresh each time, so a retry follows whatever is in front by then.
fn settle(why: &str) {
    for attempt in 0..=RESTORE_RETRIES {
        if attempt > 0 {
            std::thread::sleep(RETRY_DELAY);
        }
        if reconcile(&mut crate::sync::lock_or_recover(&STATE, "power_save.state"), why) {
            return;
        }
    }
    tracing::warn!("vrr: could not turn adaptive sync back on; trying again at the next focus change");
}

/// Idle power save from the frontend: `on` at the blank stage, `off` on input. Idempotent:
/// the frontend may repeat either call. Returns whether VRR is now off because of us.
pub fn set(on: bool) -> bool {
    crate::sync::lock_or_recover(&STATE, "power_save.state").idle = on;
    settle(if on { "idle" } else { "input" });
    crate::sync::lock_or_recover(&STATE, "power_save.state").vrr == Vrr::Off
}

/// Exit: hand VRR back if we took it (or may have), and never take it again.
pub fn restore_on_exit() {
    let mut st = crate::sync::lock_or_recover(&STATE, "power_save.state");
    st.exiting = true;
    if apply(&mut st, false, set_adaptive_sync) {
        tracing::info!("vrr: on (exit)");
    }
}

/// Frontend entry point (ScreensaverOverlay). Runs off the IPC thread: it shells out.
#[tauri::command]
pub async fn set_power_save(on: bool) -> bool {
    tauri::async_runtime::spawn_blocking(move || set(on)).await.unwrap_or(false)
}

/// Session-only: start the focus watcher when `[display] vrr_games_only` is on and the
/// hosting gamescope runs with `--adaptive-sync`.
pub fn spawn_if_session() {
    if !crate::session::in_session() {
        return;
    }
    if !crate::config::load_or_create().display.vrr_games_only {
        tracing::info!("vrr: [display] vrr_games_only = false — VRR left as gamescope was started");
        return;
    }
    let spawned = std::thread::Builder::new().name("vrr-focus".into()).spawn(|| {
        if !controllable() {
            return;
        }
        let mut delay = Duration::from_secs(1);
        loop {
            let started = Instant::now();
            GAMES_ONLY.store(true, Ordering::Relaxed);
            if let Err(e) = watch() {
                tracing::warn!("vrr: focus watcher stopped: {e}");
            }
            // Blind to focus changes, nothing would turn VRR back on for a game: suspend the
            // policy (which restores VRR) until the watcher is back.
            GAMES_ONLY.store(false, Ordering::Relaxed);
            settle("focus watcher stopped");
            delay = if started.elapsed() > MAX_RECONNECT { Duration::from_secs(1) } else { (delay * 2).min(MAX_RECONNECT) };
            std::thread::sleep(delay);
        }
    });
    if let Err(e) = spawned {
        tracing::warn!("vrr: could not start the focus watcher: {e}");
    }
}

/// Wait until `changed` has reported nothing for `quiet`, or until `max` has passed. `changed`
/// drains the pending events and says whether focus was among them.
fn wait_for_settle<E>(quiet: Duration, max: Duration, mut changed: impl FnMut() -> Result<bool, E>) -> Result<(), E> {
    let start = Instant::now();
    let mut last = start;
    while last.elapsed() < quiet && start.elapsed() < max {
        std::thread::sleep(Duration::from_millis(50));
        if changed()? {
            last = Instant::now();
        }
    }
    Ok(())
}

/// Park on gamescope's root focus properties and reconcile after each change settles (or after
/// `MAX_SETTLE`, when they never stop; reconciling an unchanged state sends nothing). Two
/// atoms: `GAMESCOPE_FOCUSED_WINDOW` (another window in front) and `GAMESCOPE_FOCUSABLE_APPS`
/// (a window's STEAM_GAME appid changed — Steam can stamp a window after it is focused; on
/// 3.17.1 gamescope also rewrites FOCUSED_WINDOW then, but nothing promises that). Its own X
/// connection: it blocks in `wait_for_event`, which would wedge the switcher's shared one
/// (same reason as hotkey.rs).
fn watch() -> Result<(), Box<dyn std::error::Error>> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ChangeWindowAttributesAux, ConnectionExt, EventMask};
    use x11rb::protocol::Event;

    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let focused = conn.intern_atom(false, b"GAMESCOPE_FOCUSED_WINDOW")?.reply()?.atom;
    let apps = conn.intern_atom(false, b"GAMESCOPE_FOCUSABLE_APPS")?.reply()?.atom;
    conn.change_window_attributes(root, &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE))?;
    conn.flush()?;
    let is_focus = |ev: &Event| matches!(ev, Event::PropertyNotify(p) if p.atom == focused || p.atom == apps);

    settle("start");
    tracing::info!("vrr: following the focused window (adaptive sync only while a game is in front)");
    loop {
        if !is_focus(&conn.wait_for_event()?) {
            continue;
        }
        wait_for_settle(SETTLE, MAX_SETTLE, || {
            let mut any = false;
            while let Some(ev) = conn.poll_for_event()? {
                any |= is_focus(&ev);
            }
            Ok::<_, x11rb::errors::ConnectionError>(any)
        })?;
        settle("focus");
    }
}

#[cfg(test)]
mod tests {
    use super::{apply, classify, has_adaptive_sync_flag, is_gamescope, wait_for_settle, want_off, Front, FrontFacts, State, Vrr};
    use std::time::{Duration, Instant};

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
    fn front_window_classification() {
        let me = 100;
        let f = |pid, steam_appid, owned_game| FrontFacts { focused: true, pid, steam_appid, owned_game };
        // Our own window — even though it carries the 769 stamp.
        assert_eq!(classify(f(Some(me), Some(769), None), me), Front::Deck);
        // Big Picture / Steam client vs a Steam game.
        assert_eq!(classify(f(Some(7), Some(769), None), me), Front::App);
        assert_eq!(classify(f(Some(7), Some(1_245_620), None), me), Front::Game);
        // Launched by us: the launch says whether it is a game.
        assert_eq!(classify(f(Some(7), None, Some(false)), me), Front::App);
        assert_eq!(classify(f(Some(7), None, Some(true)), me), Front::Game);
        // Unknown owner, no pid, or no focus property: never strip VRR.
        assert_eq!(classify(f(Some(7), None, None), me), Front::Game);
        assert_eq!(classify(f(None, None, None), me), Front::Game);
        assert_eq!(classify(FrontFacts::default(), me), Front::Game);
    }

    #[test]
    fn vrr_policy() {
        // A game always keeps VRR, idle or not.
        assert!(!want_off(Front::Game, false, true));
        assert!(!want_off(Front::Game, true, true));
        // Games-only: the deck and apps drop it.
        assert!(want_off(Front::Deck, false, true));
        assert!(want_off(Front::App, false, true));
        // Policy off: only the idle deck drops it (an app's idle is invisible to us).
        assert!(!want_off(Front::Deck, false, false));
        assert!(want_off(Front::Deck, true, false));
        assert!(!want_off(Front::App, true, false));
    }

    #[test]
    fn a_failed_call_is_sent_again_instead_of_being_assumed_done() {
        let mut st = State { vrr: Vrr::On, idle: false, exiting: false };
        assert!(!apply(&mut st, false, |_| panic!("already on: nothing to send")));
        assert!(apply(&mut st, true, |on| !on));
        assert_eq!(st.vrr, Vrr::Off);
        assert!(!apply(&mut st, true, |_| panic!("already off: nothing to send")));
        // The restore fails: unknown, so the next try sends it again.
        assert!(!apply(&mut st, false, |_| false));
        assert_eq!(st.vrr, Vrr::Unknown);
        assert!(apply(&mut st, false, |on| on));
        assert_eq!(st.vrr, Vrr::On);
        // An "off" that timed out may still have landed: a game must get an explicit "on".
        assert!(!apply(&mut st, true, |_| false));
        assert!(apply(&mut st, false, |on| on));
        assert_eq!(st.vrr, Vrr::On);
    }

    #[test]
    fn a_focus_property_that_never_goes_quiet_is_still_acted_on() {
        let ms = Duration::from_millis;
        // A game in front: gamescope rewrites the property on every frame.
        let start = Instant::now();
        wait_for_settle(ms(200), ms(400), || Ok::<_, ()>(true)).unwrap();
        assert!(start.elapsed() >= ms(400), "acted before the limit");
        assert!(start.elapsed() < ms(2000), "never stopped waiting");
        // A few flips, then quiet: acts once the quiet period is over, long before the limit.
        let (start, mut flips) = (Instant::now(), 2);
        wait_for_settle(ms(200), ms(30_000), || {
            flips -= 1;
            Ok::<_, ()>(flips >= 0)
        })
        .unwrap();
        assert!(start.elapsed() >= ms(300) && start.elapsed() < ms(5000));
        // Losing the X connection still ends the watcher.
        assert_eq!(wait_for_settle(ms(200), ms(400), || Err("gone")), Err("gone"));
    }

    #[test]
    fn releasing_without_engaging_is_a_no_op() {
        // Outside a session nothing is controllable, so gamescope is never touched.
        assert!(!super::set(false));
    }
}
