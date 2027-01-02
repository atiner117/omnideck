// OmniDeck — launch/exit tracking + focus return.
// Everything about knowing what the user launched and getting back to OmniDeck afterwards:
// the "current child" (PWAs/native apps we spawned), the Steam exit watchdog (Steam's URI
// handler returns immediately, so we poll registry.vdf), and the STEAM_GAME atom that drives
// gamescope's focus-return path.
use crate::switcher::Closing;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use tauri::Emitter;

/// A still-running launched app: its process-group leader pid (each launch is its own group
/// leader via process_group(0)) plus the label/id the deck switcher shows on its card.
#[derive(Clone, serde::Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct LiveApp {
    pub group: u32,
    pub name: String,
    #[cfg_attr(test, ts(optional = nullable))]
    pub id: Option<String>,
    /// Kernel start time of the group leader at launch (/proc/<pid>/stat field 22) — the
    /// identity every later signal is verified against, so a recycled pid/pgid can never
    /// be signalled (see group_verified). Internal bookkeeping: not part of the IPC shape.
    #[serde(skip)]
    #[cfg_attr(test, ts(skip))]
    pub starttime: u64,
    /// Launched as a game (an imported library game, or a tile in the `games` category): the
    /// VRR policy keeps adaptive sync on while its window is in front (power_save.rs).
    #[serde(skip)]
    #[cfg_attr(test, ts(skip))]
    pub game: bool,
    /// Empty while the launched process lives. Once it has exited: the group's surviving
    /// processes with their start times, which then prove the group is still ours.
    #[serde(skip)]
    #[cfg_attr(test, ts(skip))]
    pub survivors: Vec<(u32, u64)>,
    /// The command it was launched with. Kept, because /proc does not show it reliably: in a
    /// session with a D-Bus bus, Chromium replaces its arguments by one string with spaces.
    #[serde(skip)]
    #[cfg_attr(test, ts(skip))]
    pub exec: Vec<String>,
    /// We told it to close: however it then ends, that is not a failed start.
    #[serde(skip)]
    #[cfg_attr(test, ts(skip))]
    pub closing: bool,
    /// It has shown a window. One that has none now did not just start: it closed to the tray.
    #[serde(skip)]
    #[cfg_attr(test, ts(skip))]
    pub had_window: bool,
    /// Set on the cards of a browser that several tiles share (`switcher::split_by_window`): the
    /// X window of this one. The group is the whole browser's.
    #[cfg_attr(test, ts(optional = nullable))]
    pub window: Option<u32>,
}

/// ALL still-running launched apps. The switcher matches session windows to these groups
/// (via the pids) to know which windows belong to launched apps (vs OmniDeck itself or
/// gamescope's own), the deck switcher lists them as cards, and `return_home` signals every
/// one. Inside gamescope a launched window stacks on top of us with no other way back;
/// Steam games use a separate path (gamescope refocuses us when the game exits).
static LIVE_GROUPS: Mutex<Vec<LiveApp>> = Mutex::new(Vec::new());

/// Process-group ids of the launched apps still alive (switcher window-ownership matching).
pub fn live_groups() -> Vec<u32> {
    crate::sync::lock_or_recover(&LIVE_GROUPS, "watchdog.LIVE_GROUPS")
        .iter()
        .map(|a| a.group)
        .collect()
}

/// Full snapshot of the live launched apps (the deck switcher's cards).
pub fn live_apps() -> Vec<LiveApp> {
    crate::sync::lock_or_recover(&LIVE_GROUPS, "watchdog.LIVE_GROUPS").clone()
}

/// Close EVERY still-running launched app so gamescope refocuses OmniDeck. Deliberate
/// semantics: "close" is the console-style escape hatch — the user wants their launcher
/// back, and with app B stacked over a still-running app A, closing only the newest (the
/// old most-recent-child behavior) left A holding the screen with the button apparently
/// dead. The switcher is the tool for keeping apps alive; close closes.
///
/// Best-effort SIGTERM per group; each child's `watch_child` thread reaps its own exit and
/// emits `app-exited`. Returns true if a signal reached anything.
pub fn return_home() -> bool {
    close_all(live_groups())
}

fn close_all(groups: Vec<u32>) -> bool {
    let mut any = false;
    for pid in groups {
        any |= close_app(pid);
    }
    // ...and then the apps LIVE_GROUPS can no longer see. A process group outlives its leader,
    // so a frozen app whose leader has been reaped is absent from the loop above while its
    // members are still SIGSTOPped behind an unmapped window — the loop "closed everything"
    // and reached nobody. The switcher holds the per-member identity records that make
    // signalling those survivors verified rather than blind.
    any |= crate::switcher::close_stopped_groups();
    // ...and a running Steam game OmniDeck launched. Steam launches are never in LIVE_GROUPS
    // (the `steam steam://rungameid/…` leader exits at once; the game lives under Steam's own
    // reaper), so without this the explicit close reached every owned app except the one the
    // couch launches most. Policy switch: see CLOSE_ALL_ENDS_STEAM_GAMES.
    if CLOSE_ALL_ENDS_STEAM_GAMES {
        any |= close_steam_games();
        // Same policy for a Lutris/Heroic game OmniDeck launched that the launcher took over from
        // an already-running instance: it is not in LIVE_GROUPS either (see `watch_child`).
        any |= close_handoff_games();
    }
    any |= crate::pause::end_orphans(|key| {
        live_groups().contains(&key) || steam_game_of(key).is_some() || handed_off_game(key).is_some()
    });
    // Only report success if a signal actually reached something — otherwise the caller would
    // emit "app-closed" while the window is still on screen.
    any
}

/// How long the end of the session waits for what is open: a game that does not answer gets its
/// SIGTERM after `CLOSE_GRACE`, and a few seconds to act on that.
const CLOSE_ALL_WITHIN: std::time::Duration = std::time::Duration::from_secs(10);

/// The session is about to end: close what is open first, and wait until it is gone. Without this
/// a game only gets the SIGTERM of gamescope or systemd, and Wine ends a Windows game on that
/// before it can save.
///
/// On a desktop nothing is closed: what was started from OmniDeck there goes on without it.
///
/// `still_saving` gets the names of what is left, once, when a save makes this take longer than
/// usual. [`stop_waiting`] ends the wait.
pub(crate) fn close_everything(still_saving: impl Fn(Vec<String>)) {
    if crate::switcher::session_ok() { close_and_wait(steam_games(), CLOSE_ALL_WITHIN, still_saving); }
}

/// "Don't wait" was chosen in the page.
static DONT_WAIT: AtomicBool = AtomicBool::new(false);

pub(crate) fn stop_waiting() {
    DONT_WAIT.store(true, Ordering::Relaxed);
}

/// `games`: the Steam games to close, also those that were started in Steam itself.
fn close_and_wait(games: Vec<SteamGame>, limit: std::time::Duration, still_saving: impl Fn(Vec<String>)) {
    let begun = std::time::Instant::now();
    DONT_WAIT.store(false, Ordering::Relaxed);
    let mut writes = Writes::default();
    let mut told = false;
    let left = |later: &[u32]| {
        let apps = live_apps().into_iter().filter(|a| !later.contains(&a.group));
        let games = games.iter().filter(|g| !steam_app_process_tree(&g.appid).is_empty()).map(steam_card);
        apps.chain(games).map(|a| a.name).collect()
    };
    // `later`: groups that have not been asked yet.
    let mut gone = |procs: &[(u32, u64)], later: &[u32]| {
        while procs.iter().any(|&(pid, st)| proc_start_time(pid) == Some(st)) {
            if DONT_WAIT.load(Ordering::Relaxed) { return false; }
            let saving = begun.elapsed() + SAVE_PAUSE >= limit && writes.look(procs);
            if begun.elapsed() >= limit {
                if !saving || begun.elapsed() >= SAVING_WITHIN { return false; }
                if !told { still_saving(left(later)); }
                told = true;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        true
    };
    // A Close from a moment ago must not make this the second one, which kills.
    crate::sync::lock_or_recover(&TOLD, "watchdog.TOLD").clear();
    // Steam goes last, or it takes its games with it.
    let (steam, others): (Vec<u32>, Vec<u32>) = live_groups().into_iter().partition(|&g| runs_program(g, &["steam"]));
    crate::switcher::thaw_hidden(&steam);
    let mut open = crate::switcher::leaderless_members();
    for &group in &others {
        open.extend(crate::switcher::group_members(group));
        open.extend(outside_the_group(group));
    }
    for (_, marker) in crate::sync::lock_or_recover(&HANDOFF, "watchdog.HANDOFF").iter() {
        open.extend(marker_processes(marker));
    }
    for game in &games {
        open.extend(steam_app_process_tree(&game.appid));
        // The others are closed with everything else.
        let watched = STEAM_WATCHED.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&game.appid);
        if !watched { close_steam_game(&game.appid); }
    }
    close_all(others);
    let mut closed = gone(&open, &steam);
    for &group in &steam {
        let members = crate::switcher::group_members(group);
        close_app(group);
        closed &= gone(&members, &[]);
    }
    if !closed { tracing::warn!("watchdog: not everything has closed; the session ends anyway"); }
}

/// Policy (maintainer decision D1, 2026-11-14): does the explicit close-all — `Ctrl+Alt+End` and the
/// UI's "Close & return", the only callers of [`return_home`] — also end a running Steam game
/// that OmniDeck launched? The Guide button never reaches this path (tap switches, hold opens
/// the overview), so this is never a side effect of a gamepad gesture.
///
/// To revert to "close never touches Steam", set this to `false`. Nothing else changes:
/// [`close_steam_games`] and its tests stay, only `return_home` stops calling it.
pub(crate) const CLOSE_ALL_ENDS_STEAM_GAMES: bool = true;

/// Close a single launched app group (the deck switcher's per-card close). Same CONT-then-
/// TERM discipline as return_home; the child's watch_child thread reaps + emits app-exited.
pub fn close_group(group: u32) -> bool {
    if let Some(game) = steam_game_of(group) {
        return close_steam_game(&game.appid);
    }
    let ok = close_app(group);
    // The group is going away — its pgid must not linger in the switcher's freeze list,
    // where the exit hook's blanket SIGCONT could later hit a recycled pgid.
    crate::switcher::forget_stopped(group);
    ok
}

/// Kernel start time (clock ticks since boot) of `pid` from /proc/<pid>/stat field 22.
/// None when the process is gone or unreadable.
pub(crate) fn proc_start_time(pid: u32) -> Option<u64> {
    let stat = crate::proc::read_proc(pid, "stat")?;
    // comm (field 2) can contain spaces/parens — parse after the LAST ')'. The remaining
    // whitespace fields start at state (field 3), so starttime (field 22) is index 19.
    let rest = stat.rsplit_once(')')?.1;
    rest.split_whitespace().nth(19)?.parse().ok()
}

/// How long a game may take from its first process to its first window before pressing its tile
/// again starts it again.
const STARTING: std::time::Duration = std::time::Duration::from_secs(60);

/// The same for an app. Shorter, because one that starts in the tray shows no window at all, and
/// pressing its tile again is how it opens.
pub(crate) const APP_STARTING: std::time::Duration = std::time::Duration::from_secs(15);

/// Is a process with this kernel start time (`proc_start_time`) younger than [`STARTING`]?
pub(crate) fn just_started(start: u64) -> bool {
    younger_than(start, STARTING)
}

pub(crate) fn younger_than(start: u64, age: std::time::Duration) -> bool {
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64;
    let up = std::fs::read_to_string("/proc/uptime").ok()
        .and_then(|t| t.split_whitespace().next()?.parse::<f64>().ok());
    up.is_some_and(|up| up - (start as f64 / ticks) < age.as_secs_f64())
}

/// True while `group` is still the process group we launched: it is in LIVE_GROUPS and the
/// leader's kernel start time matches the one recorded at launch. This is the pid-recycling
/// guard — a window's stale _NET_WM_PID or a check-then-signal gap must never end in a
/// signal to a recycled pgid (that freezes/kills an unrelated process).
fn group_verified(group: u32) -> bool {
    if group == 0 {
        return false; // pgid 0 means "our own group" to kill(2) — never a valid target
    }
    let Some((recorded, survivors)) = crate::sync::lock_or_recover(&LIVE_GROUPS, "watchdog.LIVE_GROUPS")
        .iter()
        .find(|a| a.group == group)
        .map(|a| (a.starttime, a.survivors.clone()))
    else {
        return false;
    };
    // The leader has exited and others carry on (`follow_survivors`). The kernel does not hand
    // out a number that is still in use as a group id, so one recorded process that is alive
    // and still in the group proves that the group is the one we launched.
    if survivors.iter().any(|&(p, st)| proc_start_time(p) == Some(st) && crate::switcher::pgid_of(p) == group) {
        return true;
    }
    match proc_start_time(group) {
        // 0 = start time was unreadable at launch (the leader raced away between spawn and the
        // /proc read). This one case degrades to a liveness check, so it is NOT recycle-proof;
        // the alternative — refusing every later signal — would leave that app un-closable by
        // the Guide button. Rare and deliberately chosen, not a gap the rest of the path shares.
        Some(now) => recorded == 0 || now == recorded,
        None => false, // leader gone: the group is dead (or the pid recycled) — never signal blind
    }
}

/// Signal ONE recorded process, verified against the kernel start time captured when we last
/// saw it. This is the per-member counterpart to `signal_group_verified`, and it exists for a
/// lifecycle the group-level check cannot serve: a process group outlives its leader. If the
/// switcher froze a group and the leader then exited and was reaped, `group_verified` fails
/// (no LIVE_GROUPS record, no readable leader) and every surviving member stays SIGSTOPped
/// forever — the launcher's own space-heater fix, stranded.
///
/// `(pid, starttime)` pairs recorded at freeze time are exactly as trustworthy as the leader's:
/// a recycled pid gets a different start time and is refused here, so this is a verified
/// signal, never a blind one.
pub(crate) fn signal_pid_verified(pid: u32, starttime: u64, sig: i32) -> bool {
    if pid <= 1 {
        return false; // 0 = our own group to kill(2), 1 = init — never valid targets
    }
    if proc_start_time(pid) != Some(starttime) {
        return false; // gone, or a different process wearing the same pid
    }
    unsafe { libc::kill(pid as i32, sig) == 0 }
}

/// Send `sig` to the whole process group iff it still verifies as ours. Direct kill(2) —
/// no fork+exec (this runs on the Guide-button path, which must not jank) — and
/// errno-accurate: only actual delivery counts as success (ESRCH = already gone,
/// EPERM = not ours; both report false).
pub(crate) fn signal_group_verified(group: u32, sig: i32) -> bool {
    if !group_verified(group) {
        return false;
    }
    // The verify-to-kill window is now microseconds and crosses no await/lock. Closing it
    // completely needs pidfd_send_signal, which has no process-GROUP form — accepted.
    unsafe { libc::kill(-(group as i32), sig) == 0 }
}

/// SIGTERM a whole process group (CONT first so a switcher-frozen group can act on it).
/// Browsers fork a persistent main process, so signalling the GROUP (-pid) reaches every
/// helper — and the leader IS the group (spawns use process_group(0)), so no bare-pid
/// fallback is needed. Both signals are identity-verified against the launch start time.
fn signal_group(pid: u32) -> bool {
    if let Some(app) = crate::sync::lock_or_recover(&LIVE_GROUPS, "watchdog.LIVE_GROUPS").iter_mut().find(|a| a.group == pid) {
        app.closing = true;
    }
    crate::pause::resume(pid);
    let _ = signal_group_verified(pid, libc::SIGCONT);
    signal_group_verified(pid, libc::SIGTERM)
}

/// How long a game that was asked to close may take before its processes are ended.
const CLOSE_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// A game was asked to close: `end` it if it is still `running` after `CLOSE_GRACE`.
///
/// Games are asked first because Wine ends a Windows game on SIGTERM without the game hearing of
/// it, so nothing would be saved. The request is what Alt+F4 does. A game that hangs, or wants to
/// know if you are sure, gets the SIGTERM after all.
fn end_after_grace(running: impl Fn() -> bool + Send + 'static, end: impl FnOnce() -> bool + Send + 'static) {
    std::thread::spawn(move || {
        if !wait_for_close(running) { end(); }
    });
}

/// The same for a game whose processes are `procs`, but one that is still writing its save is left
/// to finish it, for `SAVING_WITHIN` at most: Wine ends a Windows game in the middle on SIGTERM.
/// `ids` are what it is known by (`asked_already`).
fn end_once_saved(
    ids: Vec<(u32, u64)>,
    running: impl Fn() -> bool + Send + 'static,
    procs: impl Fn() -> Vec<(u32, u64)> + Send + 'static,
    end: impl FnOnce() -> bool + Send + 'static,
) {
    let asked = Asked::note(ids);
    std::thread::spawn(move || {
        if !wait_until_saved(running, procs) { end(); }
        drop(asked);
    });
}

/// The games that were asked to close and are waited for.
static ASKED: Mutex<Vec<(u32, u64)>> = Mutex::new(Vec::new());

/// One of them, for as long as somebody waits.
struct Asked(Vec<(u32, u64)>);

impl Asked {
    fn note(ids: Vec<(u32, u64)>) -> Self {
        crate::sync::lock_or_recover(&ASKED, "watchdog.ASKED").extend(&ids);
        Self(ids)
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        let mut all = crate::sync::lock_or_recover(&ASKED, "watchdog.ASKED");
        for id in &self.0 {
            if let Some(at) = all.iter().position(|a| a == id) { all.swap_remove(at); }
        }
    }
}

/// Was one of `procs` asked to close, and is it waited for? Many games put their window away first and
/// save then. There is none to ask at the next Close, or when the session ends, and the SIGTERM for a
/// game without a window ended them in the middle of the save.
fn asked_already(procs: &[(u32, u64)]) -> bool {
    crate::sync::lock_or_recover(&ASKED, "watchdog.ASKED").iter().any(|id| procs.contains(id))
}

/// How long a game may write its save after a Close, a big world on a slow disk.
const SAVING_WITHIN: std::time::Duration = std::time::Duration::from_secs(60);

/// A game that has not written for this long has finished its save, or never had one.
const SAVE_PAUSE: std::time::Duration = std::time::Duration::from_secs(2);

/// Did it stop `running` within `CLOSE_GRACE`, or while it was still saving?
fn wait_until_saved(running: impl Fn() -> bool, procs: impl Fn() -> Vec<(u32, u64)>) -> bool {
    let asked = std::time::Instant::now();
    let mut writes = Writes::default();
    let mut told = false;
    while running() {
        if asked.elapsed() + SAVE_PAUSE >= CLOSE_GRACE {
            let procs = procs();
            let saving = writes.look(&procs);
            if asked.elapsed() >= CLOSE_GRACE {
                if !saving || asked.elapsed() >= SAVING_WITHIN { return false; }
                if !told { tracing::info!("watchdog: it is still saving; it may finish that"); }
                told = true;
                still_closing(&procs);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    true
}

/// What some processes write to the disk, looked at several times a second.
#[derive(Default)]
struct Writes {
    /// Bytes, as of the last look that found more.
    written: Option<u64>,
    /// Looks in a row at which one of them waited for the disk.
    waited: u32,
    last: Option<std::time::Instant>,
}

impl Writes {
    /// Have `procs` written within `SAVE_PAUSE`?
    fn look(&mut self, procs: &[(u32, u64)]) -> bool {
        let written = procs.iter().filter_map(|&(pid, _)| {
            crate::proc::read_proc(pid, "io")?.lines().find_map(|l| l.strip_prefix("write_bytes: ")?.trim().parse::<u64>().ok())
        }).sum();
        let waits = procs.iter().any(|&(pid, _)| {
            std::fs::read_dir(format!("/proc/{pid}/task")).into_iter().flatten().flatten().any(|thread| {
                std::fs::read_to_string(thread.path().join("stat")).is_ok_and(|s| s.rsplit_once(')').is_some_and(|(_, r)| r.starts_with(" D")))
            })
        });
        self.note(std::time::Instant::now(), written, waits)
    }

    /// A log line or a setting is no save: that takes 64 KiB. What was written goes to a slow disk
    /// all at once at the end, and then a thread waits there for seconds.
    fn note(&mut self, now: std::time::Instant, written: u64, waits: bool) -> bool {
        self.waited = if waits { self.waited + 1 } else { 0 };
        let more = self.written.is_some_and(|before| written >= before + 64 * 1024);
        if more || self.waited >= 3 { self.last = Some(now); }
        // Less, when one of them has ended.
        if more || self.written.is_none_or(|before| written < before) { self.written = Some(written); }
        self.last.is_some_and(|last| now.duration_since(last) < SAVE_PAUSE)
    }
}

/// Did it stop `running` within `CLOSE_GRACE`?
fn wait_for_close(running: impl Fn() -> bool) -> bool {
    let deadline = std::time::Instant::now() + CLOSE_GRACE;
    while running() {
        if std::time::Instant::now() >= deadline { return false; }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    true
}

/// A Close later than this after the last one is a new wish.
const SECOND_CLOSE_WITHIN: std::time::Duration = std::time::Duration::from_secs(60);

/// What was told to close, and when: the same `(pid, start time)` identities as everywhere.
static TOLD: Mutex<Vec<((u32, u64), std::time::Instant)>> = Mutex::new(Vec::new());

/// Was one of `procs` told to close some time ago, and is still here? Then this is the user's
/// second Close, and the only way left to end what hangs or does not listen. A quick second press
/// is not: the app gets the time a first one gives it, and a second more. Nor is one a while later:
/// a game may have asked "quit?", heard no, and been played on. It is asked again.
fn told_before(procs: &[(u32, u64)]) -> bool {
    let mut told = crate::sync::lock_or_recover(&TOLD, "watchdog.TOLD");
    told.retain(|&((pid, st), when)| when.elapsed() < SECOND_CLOSE_WITHIN && proc_start_time(pid) == Some(st));
    if told.iter().any(|(id, when)| procs.contains(id) && when.elapsed() > CLOSE_GRACE + std::time::Duration::from_secs(1)) {
        return true;
    }
    for &id in procs {
        if !told.iter().any(|(t, _)| *t == id) { told.push((id, std::time::Instant::now())); }
    }
    false
}

/// `procs` were told to close and are saving: they stay on their way out (`is_closing`), and another
/// Close meanwhile does not count as the second one, which kills.
fn still_closing(procs: &[(u32, u64)]) {
    let Some(when) = std::time::Instant::now().checked_sub(CLOSE_GRACE) else { return };
    for (id, told) in crate::sync::lock_or_recover(&TOLD, "watchdog.TOLD").iter_mut() {
        if procs.contains(id) { *told = when; }
    }
}

/// Did OmniDeck tell process `pid`, which has ended by now, to close?
fn told(pid: u32) -> bool {
    crate::sync::lock_or_recover(&TOLD, "watchdog.TOLD").iter().any(|((told, _), _)| *told == pid)
}

/// How long after a Close an app counts as on its way out: `CLOSE_GRACE`, then the time its
/// SIGTERM may take. One that is still here after that did not listen, and can be shown again.
const CLOSING_FOR: std::time::Duration = std::time::Duration::from_secs(8);

/// Was one of `procs` told to close a moment ago, and is still on its way out? Going back to it,
/// or pressing its tile, must not bring it to the front: it would be ended there seconds later.
pub(crate) fn is_closing(procs: &[(u32, u64)]) -> bool {
    crate::sync::lock_or_recover(&TOLD, "watchdog.TOLD").iter()
        .any(|&((pid, st), when)| when.elapsed() < CLOSING_FOR && procs.contains(&(pid, st)) && proc_start_time(pid) == Some(st))
}

/// `is_closing` for a launched app, a Steam game's launch wrapper, or the process that stands for
/// a handed-off game.
pub(crate) fn group_is_closing(group: u32) -> bool {
    let mut procs = crate::switcher::group_members(group);
    procs.extend(proc_start_time(group).map(|st| (group, st)));
    is_closing(&procs)
}

/// A game is started again right after it was closed: wait for the old one to go (`CLOSING_FOR` at
/// most). Not on the UI thread.
pub(crate) fn wait_while_closing(closing: impl Fn() -> bool) {
    if !closing() { return; }
    tracing::info!("watchdog: it is still closing; starting it again once it has gone");
    while closing() { std::thread::sleep(std::time::Duration::from_millis(100)); }
}

/// The Steam game `appid` is still closing.
pub(crate) fn steam_game_is_closing(appid: &str) -> bool {
    steam_games().iter().any(|g| g.appid == appid && is_closing(&[(g.reaper, g.starttime)]))
}

/// `sig` ends them: a paused game goes on first, or it would not act on it.
fn signal_all(procs: &[(u32, u64)], sig: i32) -> bool {
    crate::pause::resume_any_of(procs);
    procs.iter().fold(false, |any, &(pid, st)| signal_pid_verified(pid, st, sig) | any)
}

/// The processes of `group` that are in another process group: umu gives a Windows game a session
/// of its own, and a signal to the group does not reach it. Not the Steam client, nor the games it
/// runs: those are closed by their own cards.
fn outside_the_group(group: u32) -> Vec<(u32, u64)> {
    let steam: Vec<u32> = steam_games().iter().map(|g| g.reaper).collect();
    let procs = proc_pids()
        .filter(|&pid| crate::switcher::pgid_of(pid) != group && !never_close_as_steam_game(pid))
        .filter(|&pid| crate::switcher::owning_group(pid, &steam).is_none())
        .filter_map(|pid| {
            let st = proc_start_time(pid)?;
            (crate::switcher::owning_group(pid, &[group]) == Some(group) && proc_start_time(pid) == Some(st)).then_some((pid, st))
        })
        .collect();
    // Looked at afterwards: then none of them was found under another program that has the number by now.
    if number_is_anothers(group) { Vec::new() } else { procs }
}

/// Has another process the number of launch `group` by now? Not while only its first process has ended:
/// the kernel does not hand out a number that is still in use as a group id.
fn number_is_anothers(group: u32) -> bool {
    let launched = crate::sync::lock_or_recover(&LIVE_GROUPS, "watchdog.LIVE_GROUPS").iter().find(|a| a.group == group).map(|a| a.starttime);
    launched.zip(proc_start_time(group)).is_some_and(|(then, now)| then != 0 && then != now)
}

/// Is one of `programs` running in process group `group`?
fn runs_program(group: u32, programs: &[&str]) -> bool {
    crate::switcher::group_members(group).iter().any(|&(pid, _)| {
        std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|name| programs.contains(&name.trim_end()))
    })
}

/// Does launched app `group` run a game, to be paused while Home is in front? Not Steam (its games
/// have their own way), nor a client that shows a game running somewhere else: that one goes on
/// without it, and the connection would be lost. Nor a web page, a launcher without a game.
pub(crate) fn runs_a_game(group: u32) -> bool {
    const CLIENTS: [&str; 5] = ["steam", "moonlight", "moonlight-qt", "steamlink", "chiaki"];
    let tile = live_apps().iter().any(|a| a.group == group && a.game);
    if !tile && !needs_mouse(group) { return false; }
    if runs_program(group, &CLIENTS) { return false; }
    (tile && !needs_mouse(group)) || !launcher_games(group).is_empty()
}

/// Home is in front of launched app `group`: pause it if it runs a game. All of it, the launcher
/// and what has a session of its own too.
pub(crate) fn pause_launched_game(group: u32) {
    if runs_a_game(group) { pause_group(group); }
}

/// `pause_launched_game` for a group that is known to run a game.
pub(crate) fn pause_group(group: u32) {
    crate::pause::pause_soon(group, move || {
        if !group_verified(group) { return Vec::new(); }
        let mut procs = crate::switcher::group_members(group);
        procs.extend(outside_the_group(group));
        procs
    });
}

/// Home is in front of a Steam game: pause everything below Steam's launch wrapper. The wrapper
/// runs on, Steam talks to it.
pub(crate) fn pause_steam_game(game: &SteamGame) {
    let appid = game.appid.clone();
    crate::pause::pause_soon(game.reaper, move || {
        let mut procs = steam_app_process_tree(&appid);
        procs.retain(|&(pid, _)| steam_game_of(pid).is_none());
        procs
    });
}

/// The handed-off game that process `pid` belongs to.
fn handed_off_game(pid: u32) -> Option<GameMarker> {
    let markers: Vec<GameMarker> =
        crate::sync::lock_or_recover(&HANDOFF, "watchdog.HANDOFF").iter().map(|(_, m)| m.clone()).collect();
    markers.into_iter().find(|m| marker_processes(m).iter().any(|&(p, _)| p == pid))
}

/// The processes of the handed-off game that process `pid` belongs to.
pub(crate) fn handed_off_processes(pid: u32) -> Option<Vec<(u32, u64)>> {
    handed_off_game(pid).map(|m| marker_processes(&m))
}

/// Home is in front of a window of process `pid`: pause the game if it is one that a running
/// Lutris or Heroic took over. Returns what `pause` knows it by.
pub(crate) fn pause_handed_off_game(pid: u32) -> Option<u32> {
    let marker = handed_off_game(pid)?;
    crate::pause::pause_soon(pid, move || marker_processes(&marker));
    Some(pid)
}

/// Home stayed in front of game `key` (`Foreign::game`): pause it again.
pub(crate) fn pause_foreign_game(key: u32) {
    match steam_game_of(key) {
        Some(game) => pause_steam_game(&game),
        None => { pause_handed_off_game(key); }
    }
}

/// Close one launched app: a game is asked first (`end_once_saved`), anything else gets SIGTERM
/// at once, which browsers and desktop apps take as a request to quit. What is still there when
/// the user closes it once more is killed.
fn close_app(group: u32) -> bool {
    // Paused behind Home it hears nothing. And what is still recorded as paused gets a SIGTERM
    // from the switcher right after this one: Chromium quits cleanly on the first and dies on the
    // second, before it has saved.
    crate::switcher::thaw_hidden(&[group]);
    // Nor does a game of this Lutris or Heroic that is paused by itself (`pause_hidden_games`).
    crate::pause::resume_any_of(&launcher_games(group));
    let Some(app) = live_apps().into_iter().find(|a| a.group == group) else { return signal_group(group) };
    // All of it: its first process may have ended since, and left the one that hangs.
    if told_before(&crate::switcher::group_members(group)) {
        tracing::warn!("watchdog: group {group} is closed for the second time and still here; killing it");
        let rest = outside_the_group(group);
        return signal_group_verified(group, libc::SIGKILL) | signal_all(&rest, libc::SIGKILL);
    }
    if app.game {
        // By all of its processes: its first one may have ended since.
        let apart = outside_the_group(group);
        let mut ids = crate::switcher::group_members(group);
        ids.extend(&apart);
        if !crate::switcher::ask_to_close(&Closing::Group(group)) { return asked_already(&ids) || end_game_group(group); }
        tracing::info!("watchdog: asked game group {group} to close");
        // What has a session of its own too: it can be the last to go.
        told_before(&apart);
        if let Some(app) = crate::sync::lock_or_recover(&LIVE_GROUPS, "watchdog.LIVE_GROUPS").iter_mut().find(|a| a.group == group) {
            app.closing = true;
        }
        // Its launcher or helpers can outlive the game's window; they are ended with the rest then.
        let same_launch = move || live_apps().iter().any(|a| a.group == group && a.starttime == app.starttime);
        let procs = move || { let mut all = crate::switcher::group_members(group); all.extend(outside_the_group(group)); all };
        end_once_saved(ids, same_launch, procs, move || end_game_group(group));
        return true;
    }
    // Lutris or Heroic itself, with a game running that was started in it.
    let games = launcher_games(group);
    if games.is_empty() {
        // A wrapper can give its program a session of its own (`setsid app`): the group's signal does
        // not reach that, and it would run on without its wrapper, its window put away for good.
        // Only its first process, which ends the others itself: VS Code waits for ever for children
        // that were ended under it. What that one leaves behind is told when it has gone.
        let apart = outside_the_group(group);
        if apart.is_empty() { return signal_group(group); }
        told_before(&apart);
        let parents: std::collections::HashMap<u32, u32> = apart.iter()
            .map(|&(pid, _)| (pid, proc_ppid_and_start(pid).map_or(0, |(parent, _)| parent))).collect();
        let first_of = |mut pid: u32| {
            while let Some(&parent) = parents.get(&pid).filter(|p| parents.contains_key(p)) { pid = parent; }
            pid
        };
        let first: Vec<(u32, u64)> = apart.iter().copied().filter(|&(pid, _)| first_of(pid) == pid).collect();
        let any = signal_group(group) | signal_all(&first, libc::SIGTERM);
        // Each by itself: one that saves for long, or does not listen, says nothing about the others.
        for (root, start) in first {
            let its: Vec<(u32, u64)> = apart.iter().copied().filter(|&(pid, _)| first_of(pid) == root).collect();
            std::thread::spawn(move || {
                if wait_for_close(|| proc_start_time(root) == Some(start)) { signal_all(&its, libc::SIGTERM); }
            });
        }
        return any;
    }
    if !crate::switcher::ask_to_close(&Closing::Processes(&games)) {
        if asked_already(&games) { return true; }
        // No window that can be asked. A game with a session of its own does not get the group's
        // signal, and would run on unseen; the others get only that one.
        let apart: Vec<(u32, u64)> = games.into_iter().filter(|&(pid, _)| crate::switcher::pgid_of(pid) != group).collect();
        return signal_group(group) | signal_all(&apart, libc::SIGTERM);
    }
    tracing::info!("watchdog: asked the game in group {group} to close");
    let asked = Asked::note(games.clone());
    std::thread::spawn(move || {
        told_before(&games); // they have a while to save, see `is_closing`
        if !wait_until_saved(|| games.iter().any(|&(pid, st)| proc_start_time(pid) == Some(st)), || games.clone()) {
            signal_all(&games, libc::SIGTERM);
        }
        drop(asked);
        // The launcher goes too, whether or not its game did what it was asked.
        signal_group(group);
    });
    true
}

/// SIGTERM a launched game with everything it runs.
fn end_game_group(group: u32) -> bool {
    let rest = outside_the_group(group);
    signal_group(group) | signal_all(&rest, libc::SIGTERM)
}

/// Test-only stand-ins for the two halves of `watch_child`'s bookkeeping — registering a
/// launched group, and the reaper thread dropping it once the leader exits. They let the
/// freeze/thaw lifecycle be exercised against real processes without a `tauri::AppHandle`.
#[cfg(test)]
pub(crate) fn track_group_for_test(group: u32) {
    track_launch_for_test(group, &[]);
}
#[cfg(test)]
pub(crate) fn set_launch_id_for_test(group: u32, id: &str) {
    crate::sync::lock_or_recover(&LIVE_GROUPS, "watchdog.LIVE_GROUPS").iter_mut()
        .filter(|a| a.group == group).for_each(|a| a.id = Some(id.into()));
}

#[cfg(test)]
pub(crate) fn track_launch_for_test(group: u32, exec: &[&str]) {
    crate::sync::lock_or_recover(&LIVE_GROUPS, "watchdog.LIVE_GROUPS").push(LiveApp {
        group,
        name: "test".into(),
        id: None,
        starttime: proc_start_time(group).unwrap_or(0),
        game: false,
        survivors: Vec::new(),
        exec: exec.iter().map(|a| a.to_string()).collect(),
        closing: false,
        had_window: false,
        window: None,
    });
}

#[cfg(test)]
pub(crate) fn forget_group_for_test(group: u32) {
    crate::sync::lock_or_recover(&LIVE_GROUPS, "watchdog.LIVE_GROUPS").retain(|a| a.group != group);
}

/// Test-only: held by EVERY test, in any module, that puts a real process where close-all can
/// reach it (`LIVE_GROUPS`, the switcher's `STOPPED`/`LEADERLESS`, `STEAM_WATCHED`) or that
/// calls `return_home`/`close_steam_games`. Cargo runs tests as threads in ONE process and
/// those registries are process-wide, so without one shared lock a close-all in one test
/// SIGTERMs another test's stand-in out from under it (2026-11-14: the switcher's close-all
/// tests killed the Steam-close test's `sh` — `cargo test` 137/138 on every full-stack run).
#[cfg(test)]
pub(crate) static TEST_REGISTRIES: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// What to do instead when a launch fails to start (see [`failed_start`]). Returns whether the
/// app carries on under the same launch id; if not, its card ends.
pub type Rescue = Box<dyn FnOnce() -> bool + Send>;

/// A launch that dies this soon never really started.
const START_WINDOW: std::time::Duration = std::time::Duration::from_secs(20);

/// Did `child`, which has just exited, fail to start? It ended with an error, soon after launch,
/// and not because we closed it. Quitting an app is a clean exit.
fn failed_start(child: &mut std::process::Child, ran: std::time::Duration, closing: bool) -> bool {
    !closing && ran < START_WINDOW && matches!(child.try_wait(), Ok(Some(status)) if !status.success())
}

/// Emit a launched event, then watch the child and emit an exited event when it ends.
/// (Lets the UI show a "now playing" state and know when focus returns.)
///
/// `imported` is for a game that Lutris or Heroic starts. If the launcher was open before
/// (`handed_over`: `lutris lutris:rungameid/N` → the running Lutris over D-Bus), the child exits
/// at once and the game lives outside our process group. When the child then exits within
/// [`HANDOFF_WINDOW`], the game is followed by its env marker instead — `app-exited` waits until
/// the marked processes are gone, and close-all reaches them through [`close_handoff_games`]. A
/// cold launcher stays the game's parent in our group (full ownership), and a game that crashes
/// on start must not be held open for the appear window.
/// `rescue` runs when the launch fails to start.
#[allow(clippy::too_many_arguments)] // two callers, and each argument is a separate fact about the launch
pub fn watch_child(
    app: tauri::AppHandle,
    mut child: std::process::Child,
    exec: Vec<String>,
    name: String,
    id: Option<String>,
    imported: Option<Imported>,
    game: bool,
    rescue: Option<Rescue>,
) {
    let pid = child.id();
    let spawned = std::time::Instant::now();
    let copy_open = crate::switcher::other_copy_open(pid, &exec);
    crate::sync::lock_or_recover(&LIVE_GROUPS, "watchdog.LIVE_GROUPS").push(LiveApp {
        group: pid,
        name: name.clone(),
        id: id.clone(),
        // Recorded before the child can exit-and-recycle: the identity every later
        // STOP/CONT/TERM is checked against (group_verified).
        starttime: proc_start_time(pid).unwrap_or(0),
        game,
        survivors: Vec::new(),
        exec,
        closing: false,
        had_window: false,
        window: None,
    });
    // The frontend correlates Now Playing entries by this launch id (the tile id), falling back
    // to the name for any legacy caller, so two same-named launchables don't clobber on exit.
    let exit_key = id.unwrap_or_else(|| name.clone());
    let shown_name = name.clone();
    let _ = app.emit("app-launched", name);
    std::thread::spawn(move || {
        // Windows only tell us something where OmniDeck manages them.
        let watch_windows = crate::switcher::session_ok();
        let had_window = if watch_windows { wait_noting_window(&mut child, spawned) } else { let _ = child.wait(); false };
        let closing = crate::sync::lock_or_recover(&LIVE_GROUPS, "watchdog.LIVE_GROUPS").iter().any(|a| a.group == pid && a.closing);
        if let Some(rescue) = rescue.filter(|_| failed_start(&mut child, spawned.elapsed(), closing)) {
            // Whatever it had started has lost its screen with it.
            for (member, starttime) in crate::switcher::group_members(pid) {
                signal_pid_verified(member, starttime, libc::SIGTERM);
            }
            crate::sync::lock_or_recover(&LIVE_GROUPS, "watchdog.LIVE_GROUPS").retain(|a| a.group != pid);
            crate::switcher::forget_recent(pid);
            if !rescue() {
                let _ = app.emit("app-exited", exit_key);
            }
            return;
        }
        let ran = spawned.elapsed();
        let quick = ran < HANDOFF_WINDOW;
        let status = child.try_wait().ok().flatten();
        let media = exit_key.starts_with("media-");
        if media && status.is_some_and(could_not_play) {
            tracing::warn!("watchdog: the player could not play '{exit_key}'");
            let _ = app.emit("play-failed", &shown_name);
        }
        let carried_on = watch_windows
            && follow_survivors(pid, had_window, STARTER_GRACE, std::time::Duration::from_millis(500), crate::switcher::has_window);
        // Clear only if a newer launch hasn't already replaced us as the current app.
        crate::sync::lock_or_recover(&LIVE_GROUPS, "watchdog.LIVE_GROUPS").retain(|a| a.group != pid);
        crate::switcher::forget_recent(pid);
        crate::switcher::end_frozen_leftovers(pid);
        // Nothing of it was ever seen: without a word it looks as if the press did not count. On a
        // desktop nobody knows about its windows, so only what ends at once is meant there.
        let closed_by_us = told(pid);
        let unseen = if watch_windows { quick && !had_window && !carried_on } else { ran < std::time::Duration::from_secs(2) };
        let game = imported.filter(|_| quick && !carried_on);
        // An open launcher took the game over: then the game counts, not how the messenger ended.
        // It can end with an error although the game comes.
        let handed_over = game.as_ref().is_some_and(|g| g.handed_over);
        let there = game.is_none_or(|g| if g.handed_over { follow_handoff(&g.marker, &exit_key) } else { !unseen });
        if let Some(status) = status.filter(|&s| !handed_over && !media && unseen && !closed_by_us && !copy_open && failed(s)) {
            tracing::warn!("watchdog: '{shown_name}' ended right after its start ({status})");
            let _ = app.emit("start-failed", format!("{shown_name} stopped right after its start"));
        } else if !there && !closed_by_us {
            // A launcher that cannot start its game (the files are gone) ends without an error, or
            // says so in a window of its own that is behind Home.
            tracing::warn!("watchdog: the launcher of '{shown_name}' did not start it");
            let _ = app.emit("start-failed", format!("{shown_name} did not start. Its launcher may show why"));
        }
        // A web tile that a running browser opened: its window is what ends it.
        if crate::switcher::web_tile_followed(&exit_key) { return; }
        let _ = app.emit("app-exited", exit_key);
    });
}

/// mpv's exit codes for a film it could not open (2) and for options it does not take (1). Closed
/// by its user or by us it returns 0 or 4.
fn could_not_play(status: std::process::ExitStatus) -> bool {
    matches!(status.code(), Some(1 | 2))
}

/// Ended with an error or a crash of its own, not because it was told to end. A shell reports a
/// signal that ended its program as 128 + its number.
fn failed(status: std::process::ExitStatus) -> bool {
    use std::os::unix::process::ExitStatusExt;
    let told = [libc::SIGTERM, libc::SIGKILL, libc::SIGINT, libc::SIGHUP];
    match (status.code(), status.signal()) {
        (Some(code), _) => code != 0 && !told.contains(&(code - 128)),
        (None, Some(signal)) => !told.contains(&signal),
        _ => false,
    }
}

/// How long the program behind a starter may take to show its window once the starter is gone.
const STARTER_GRACE: std::time::Duration = std::time::Duration::from_secs(30);

/// Wait for `child` to exit. Returns whether its group ever had a window.
fn wait_noting_window(child: &mut std::process::Child, spawned: std::time::Instant) -> bool {
    while matches!(child.try_wait(), Ok(None)) {
        if crate::switcher::has_window(child.id()) {
            let mut apps = crate::sync::lock_or_recover(&LIVE_GROUPS, "watchdog.LIVE_GROUPS");
            if let Some(app) = apps.iter_mut().find(|a| a.group == child.id()) { app.had_window = true; }
            drop(apps);
            let _ = child.wait();
            return true;
        }
        let early = spawned.elapsed() < HANDOFF_WINDOW;
        std::thread::sleep(std::time::Duration::from_millis(if early { 250 } else { 1000 }));
    }
    false
}

/// The launched process has exited. If it was only a starter (a wrapper script, a launcher that
/// forks), the real program is still in its group: return once THAT is over, and whether it had
/// a window. Dropping the app at the starter's exit left its window owned by nobody: Guide and
/// the pad did nothing in it, and close-all could not reach it.
///
/// The window decides, not the processes: many apps leave helpers behind when they quit
/// (wineserver, a crash reporter), and those must not keep a card on Home for good. `grace` is
/// for a first window; the gap between two (splash screen, launcher, game) gets a third of it.
fn follow_survivors(
    group: u32,
    mut had_window: bool,
    grace: std::time::Duration,
    tick: std::time::Duration,
    has_window: impl Fn(u32) -> bool,
) -> bool {
    let (mut carried_on, mut since) = (false, std::time::Instant::now());
    loop {
        let survivors = crate::switcher::group_members(group);
        if survivors.is_empty() {
            return carried_on;
        }
        if let Some(app) = crate::sync::lock_or_recover(&LIVE_GROUPS, "watchdog.LIVE_GROUPS")
            .iter_mut()
            .find(|a| a.group == group)
        {
            app.survivors = survivors.clone();
            app.had_window |= had_window;
        }
        if has_window(group) {
            if !carried_on {
                tracing::info!("watchdog: the starter of group {group} exited, its app carries on");
            }
            (carried_on, had_window, since) = (true, true, std::time::Instant::now());
        } else if since.elapsed() >= (if had_window { grace / 3 } else { grace }) && !asked_already(&survivors) {
            return carried_on; // one that was asked to close still saves without its window
        }
        std::thread::sleep(tick);
    }
}

/// Does a game tile's window need the navpad's mouse and keys after all? A game reads the
/// controller itself, but these are made for a mouse: Lutris and Heroic themselves, as opposed
/// to a game they run, and web pages (a cloud gaming site).
pub(crate) fn needs_mouse(pid: u32) -> bool {
    std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|c| cmdline_needs_mouse(&c))
}

fn cmdline_needs_mouse(cmdline: &[u8]) -> bool {
    static LAUNCHERS: std::sync::LazyLock<GameMarker> = std::sync::LazyLock::new(|| {
        GameMarker::new(&["lutris", "heroic", "heroic-games-launcher/app.asar"], Vec::new())
    });
    let web = |arg: &[u8]| arg.strip_prefix(b"--app=").unwrap_or(arg).starts_with(b"http");
    LAUNCHERS.is_launcher_cmdline(cmdline) || crate::proc::cmdline_args(cmdline).any(web)
}

/// A launcher child that exits sooner than this after spawn may have handed its game off.
const HANDOFF_WINDOW: std::time::Duration = std::time::Duration::from_secs(15);
/// How long a handed-off game gets to show up (the running launcher may update runtimes or
/// sync cloud saves first). A launch that never appears costs only this long a stale card.
const HANDOFF_APPEAR: std::time::Duration = std::time::Duration::from_secs(30);

/// Environment a launcher stamps on its game's processes, used to find the game when it is
/// not our child: Lutris sets `LUTRIS_GAME_UUID` and `GAME_NAME` on everything it runs for a
/// game (lutris/monitored_command.py, game.py); Heroic sets `HEROIC_APP_NAME` on the game it
/// runs (setupWrapperEnvVars). Every listed variable must be present; a `Some(value)` must
/// also match exactly. `launcher` identifies the launcher's own process, so the launch path
/// can tell whether an instance is already running (a handoff) before it spawns: a plain name
/// matches the file name of argv[0]/argv[1]; a name containing `/` matches as a path suffix
/// (`heroic-games-launcher/app.asar` — distro Heroic runs as `electron /usr/lib/…/app.asar`).
#[derive(Clone, Debug, PartialEq)]
pub struct GameMarker {
    vars: Vec<(String, Option<String>)>,
    launcher: Vec<String>,
}

/// A game that a launcher starts for us.
pub struct Imported {
    pub marker: GameMarker,
    /// The launcher was open already, so it takes the launch over.
    pub handed_over: bool,
}

impl GameMarker {
    pub fn new(launcher: &[&str], vars: Vec<(String, Option<String>)>) -> Self {
        Self { vars, launcher: launcher.iter().map(|l| l.to_ascii_lowercase()).collect() }
    }

    /// Does a `/proc/<pid>/environ` (NUL-separated `KEY=VALUE`) carry every marker variable?
    pub(crate) fn matches_environ(&self, environ: &[u8]) -> bool {
        !self.vars.is_empty()
            && self.vars.iter().all(|(key, want)| {
                environ.split(|b| *b == 0).any(|kv| {
                    kv.strip_prefix(key.as_bytes())
                        .and_then(|rest| rest.strip_prefix(b"="))
                        .is_some_and(|v| want.as_ref().is_none_or(|w| v == w.as_bytes()))
                })
            })
    }

    /// Is `cmdline` (NUL-separated) an instance of the launcher? Looks at argv[0] and argv[1]
    /// (interpreted launchers: `python3 /usr/bin/lutris`), case-insensitive.
    fn is_launcher_cmdline(&self, cmdline: &[u8]) -> bool {
        cmdline.split(|b| *b == 0).take(2).any(|arg| {
            let arg = String::from_utf8_lossy(arg).to_ascii_lowercase();
            self.launcher.iter().any(|l| {
                if l.contains('/') {
                    arg.ends_with(&format!("/{l}")) || arg == *l
                } else {
                    arg.rsplit('/').next() == Some(l.as_str())
                }
            })
        })
    }

    /// Two games have the same name: tell them apart by one more variable.
    pub fn and(&mut self, key: &str, value: &str) {
        self.vars.push((key.into(), Some(value.into())));
    }

    /// The game's processes, if it is running. Its launcher is not one of them.
    pub fn processes(&self) -> Vec<(u32, u64)> {
        marker_processes(self)
    }

    /// Is an instance of the launcher already running (so a new launch will be handed to it)?
    pub fn launcher_running(&self) -> bool {
        let me = std::process::id();
        proc_pids().any(|pid| {
            pid != me
                && std::fs::read(format!("/proc/{pid}/cmdline"))
                    .is_ok_and(|c| self.is_launcher_cmdline(&c))
        })
    }
}

/// Every numeric /proc entry.
fn proc_pids() -> impl Iterator<Item = u32> {
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
}

/// The processes carrying `marker`, each with its start time for recycle-safe signalling.
/// Never init or OmniDeck itself. Other users' environ is unreadable and simply skipped.
fn marker_processes(marker: &GameMarker) -> Vec<(u32, u64)> {
    let me = std::process::id();
    proc_pids()
        .filter(|&pid| pid > 1 && pid != me)
        .filter(|pid| {
            std::fs::read(format!("/proc/{pid}/environ")).is_ok_and(|e| marker.matches_environ(&e))
        })
        .filter_map(|pid| proc_start_time(pid).map(|st| (pid, st)))
        .collect()
}

/// The processes of the games that the Lutris or Heroic of process group `group` is running.
fn launcher_games(group: u32) -> Vec<(u32, u64)> {
    ["LUTRIS_GAME_UUID", "HEROIC_APP_NAME"].iter()
        .flat_map(|key| marker_processes(&GameMarker::new(&[], vec![(key.to_string(), None)])))
        .filter(|&(pid, _)| crate::switcher::owning_group(pid, &[group]) == Some(group))
        .collect()
}

/// Handed-off games being followed right now (see `watch_child`), keyed by their
/// launch exit key. close-all signals their marked processes.
static HANDOFF: Mutex<Vec<(String, GameMarker)>> = Mutex::new(Vec::new());

/// Wait for a handed-off game to appear (up to [`HANDOFF_APPEAR`]) and then to exit. Returns
/// once the game is gone (true) or never showed up (false); the caller emits `app-exited` either
/// way.
fn follow_handoff(marker: &GameMarker, key: &str) -> bool {
    let deadline = std::time::Instant::now() + HANDOFF_APPEAR;
    while marker_processes(marker).is_empty() {
        if std::time::Instant::now() >= deadline {
            tracing::warn!("watchdog: '{key}' handed off but its game never appeared");
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    tracing::info!("watchdog: '{key}' was handed to a running launcher — following it by env marker");
    crate::sync::lock_or_recover(&HANDOFF, "watchdog.HANDOFF").push((key.to_string(), marker.clone()));
    // Same tolerance as the Steam watcher: one empty scan is not an exit, three in a row is.
    let mut absent = 0;
    while absent < 3 {
        std::thread::sleep(std::time::Duration::from_secs(1));
        absent = if marker_processes(marker).is_empty() { absent + 1 } else { 0 };
    }
    crate::sync::lock_or_recover(&HANDOFF, "watchdog.HANDOFF").retain(|(k, _)| k != key);
    tracing::info!("watchdog: handed-off '{key}' exited");
    crate::switcher::pause_hidden_games();
    true
}

/// Close every handed-off game being followed. It is asked first (`end_once_saved`), then every
/// process of it gets SIGTERM, each verified against the start time read moments ago. The marker is inherited by the whole game tree (the launcher's
/// wrapper, wine, the game) and never set on the launcher itself, so this ends the game and
/// leaves the launcher running. Returns true if any signal landed.
pub(crate) fn close_handoff_games() -> bool {
    let markers: Vec<GameMarker> = crate::sync::lock_or_recover(&HANDOFF, "watchdog.HANDOFF")
        .iter()
        .map(|(_, m)| m.clone())
        .collect();
    let ours = live_groups();
    let mut games: Vec<Vec<(u32, u64)>> = Vec::new();
    for marker in markers {
        let mut pids = marker_processes(&marker);
        // In a launcher that is open as an app, it has just been asked with that (`close_app`).
        pids.retain(|&(pid, _)| crate::switcher::owning_group(pid, &ours).is_none());
        pids.sort_unstable();
        // Started again right after it was closed, a game is followed twice for a while.
        if !pids.is_empty() && !games.contains(&pids) { games.push(pids); }
    }
    let mut any = false;
    for pids in games {
        if told_before(&pids) {
            any |= signal_all(&pids, libc::SIGKILL);
            continue;
        }
        crate::pause::resume_any_of(&pids); // paused it hears nothing
        if !crate::switcher::ask_to_close(&Closing::Processes(&pids)) {
            any |= asked_already(&pids) || signal_all(&pids, libc::SIGTERM);
            continue;
        }
        tracing::info!("watchdog: asked a handed-off game to close");
        any = true;
        // Only the processes of now: the game may be started again meanwhile.
        let now = pids.clone();
        let running = move || now.iter().any(|&(pid, st)| proc_start_time(pid) == Some(st));
        let procs = pids.clone();
        end_once_saved(pids.clone(), running, move || procs.clone(), move || signal_all(&pids, libc::SIGTERM));
    }
    any
}

/// Stamp our window with STEAM_GAME=769 once (best-effort). Returns whether xprop succeeded.
fn stamp_steam_atom_once() -> bool {
    std::process::Command::new("xprop")
        .args(["-name", "omnideck", "-f", "STEAM_GAME", "32c", "-set", "STEAM_GAME", "769"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Stamp STEAM_GAME=769 on our window once inside any gamescope session (best-effort, via
/// xprop). install-session.sh runs a *plain* gamescope session (no `--steam`); there this
/// atom drives the Steam-game focus-return path: when a launched game window is destroyed,
/// gamescope re-shows the window tagged STEAM_GAME=769 ("main application") — i.e. us (see
/// watch_steam_game + its ChimeraOS note). Load-bearing until a hardware session test proves
/// focus-return works without it — see packaging/M2-RESULTS.md.
pub fn set_steam_game_atom_if_gamescope() {
    // Only relevant inside a gamescope (steamcompmgr) session.
    if !crate::session::in_session() {
        return;
    }
    std::thread::spawn(|| {
        if std::process::Command::new("xprop").arg("-version").output().is_err() {
            tracing::warn!(
                "`xprop` not found — install `xorg-xprop`, or the gamescope session may be a \
                 black screen (cannot set the STEAM_GAME atom)."
            );
            return;
        }
        // The window appears a moment after the webview initializes; retry for ~12s.
        for attempt in 1..=40 {
            std::thread::sleep(std::time::Duration::from_millis(300));
            if stamp_steam_atom_once() {
                tracing::info!("STEAM_GAME=769 set on window (attempt {attempt})");
                return;
            }
        }
        tracing::warn!(
            "could not set STEAM_GAME after 40 tries (window not found by name 'omnideck'). \
             If the session is black, set it manually — see packaging/M2-SESSION-TEST.md."
        );
    });
}

/// Locate Steam's registry.vdf, which records per-app running state.
fn steam_registry_path() -> Option<std::path::PathBuf> {
    let home = std::env::var("HOME").ok()?;
    for rel in [
        ".steam/registry.vdf",
        ".steam/steam/registry.vdf",
        ".local/share/Steam/registry.vdf",
    ] {
        let p = std::path::Path::new(&home).join(rel);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

/// Heuristic VDF scan: is `<appid>` marked `"running" "1"` in the registry text?
/// Some(true)=running, Some(false)=present-and-stopped, None=unknown/not found.
/// The quoted appid anchors the match so "570" can't hit inside "12570".
fn steam_app_running(text: &str, appid: &str) -> Option<bool> {
    // Only its own block: many have no "running", and the next game's would be taken for it.
    let key = format!("\"{appid}\"");
    let window = text.match_indices(&key).find_map(|(at, _)| {
        let block = text[at + key.len()..].trim_start().strip_prefix('{')?;
        Some(&block[..block.find('}').unwrap_or(block.len())])
    })?;
    // Steam has used both "running" and "Running" across versions.
    let (k, klen) = window
        .find("\"running\"")
        .map(|i| (i, "\"running\"".len()))
        .or_else(|| window.find("\"Running\"").map(|i| (i, "\"Running\"".len())))?;
    let after = &window[k + klen..];
    let q1 = after.find('"')?;
    let q2 = after[q1 + 1..].find('"')?;
    Some(&after[q1 + 1..q1 + 1 + q2] == "1")
}

/// Steam appids with a live launch watcher (launching or running), each with the name and
/// launch id it was started with. Held by [`SteamWatchGuard`] for the watcher thread's lifetime.
static STEAM_WATCHED: std::sync::LazyLock<Mutex<std::collections::HashMap<String, Watched>>> =
    std::sync::LazyLock::new(Default::default);

/// How a launched Steam game is called on its card: name, and the launch id the page knows it by.
type SteamLabel = (String, Option<String>);

struct Watched {
    label: SteamLabel,
    /// Its process has been there: when it is gone, the game has ended and is not still starting.
    seen: bool,
}

/// Claim `appid` for one watcher; `None` when it is already launching/running. Dropping the
/// guard releases it, whichever way the watcher ends (started+exited, or gave up).
pub(crate) struct SteamWatchGuard(String);
impl SteamWatchGuard {
    pub(crate) fn claim(appid: &str, name: &str, id: Option<&str>) -> Option<Self> {
        let mut watched = STEAM_WATCHED.lock().unwrap_or_else(|e| e.into_inner());
        if watched.contains_key(appid) {
            return None;
        }
        watched.insert(appid.to_string(), Watched { label: (name.to_string(), id.map(str::to_string)), seen: false });
        Some(Self(appid.to_string()))
    }
}
impl Drop for SteamWatchGuard {
    fn drop(&mut self) {
        STEAM_WATCHED.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
    }
}

/// If the game has just ended, wait until its watcher is sure of it (three looks, a second apart).
/// Until then the game counts as running, and a press on its tile was ignored.
pub(crate) fn wait_if_just_ended(appid: &str) {
    let ended = || {
        STEAM_WATCHED.lock().unwrap_or_else(|e| e.into_inner()).get(appid).is_some_and(|game| game.seen)
            && !steam_app_process_running(appid)
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while ended() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// True while any Steam game OmniDeck launched is starting or running.
pub(crate) fn steam_game_active() -> bool {
    !STEAM_WATCHED.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}

/// The appid of Steam's launch wrapper, if `cmdline` (a /proc/<pid>/cmdline, NUL-separated) is
/// one. Every Linux Steam launch since the 2022 client goes through
/// `ubuntu12_32/reaper SteamLaunch AppId=<appid> -- <game>`, and that reaper outlives the
/// game by design (it is the process Steam waits on), so its presence is the running state.
fn steam_launch_appid(cmdline: &[u8]) -> Option<&str> {
    let mut args = cmdline.split(|b| *b == 0);
    while let Some(a) = args.next() {
        if a == b"SteamLaunch" {
            let appid = std::str::from_utf8(args.next()?.strip_prefix(b"AppId=")?).ok()?;
            // Steam's install-script evaluator uses the SAME reaper shape with one extra
            // token — `SteamLaunch AppId=<id> Install=1 -- … iscriptevaluator.exe` — and runs
            // for a few seconds BEFORE the real launch. Couch box 2026-09-13: the watcher saw
            // it, then its absence, and declared the game exited 4 s before its exe started.
            return args.next().is_none_or(|x| x != b"Install=1").then_some(appid);
        }
    }
    None
}

/// Is `cmdline` the launch wrapper for exactly `appid`? "AppId=570" must not hit "AppId=5700".
fn cmdline_is_steam_launch(cmdline: &[u8], appid: &str) -> bool {
    steam_launch_appid(cmdline) == Some(appid)
}

/// A running Steam game, launched by OmniDeck or from Big Picture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SteamGame {
    /// Steam's launch wrapper. The game and everything it starts are its descendants, so its
    /// pid stands for the game the way a process group stands for a launched app.
    pub reaper: u32,
    pub starttime: u64,
    pub appid: String,
}

/// The Steam games running now, oldest first, one per appid.
pub(crate) fn steam_games() -> Vec<SteamGame> {
    let mut games: Vec<SteamGame> = proc_pids()
        .filter_map(|pid| {
            let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
            let appid = steam_launch_appid(&cmdline)?.to_string();
            Some(SteamGame { reaper: pid, starttime: proc_start_time(pid)?, appid })
        })
        .collect();
    // A wrapper that forks shows up twice for a moment. The parent is the older one.
    games.sort_by_key(|g| (g.starttime, g.reaper));
    let mut seen = std::collections::HashSet::new();
    games.retain(|g| seen.insert(g.appid.clone()));
    games
}

/// The running Steam game whose card carries `reaper` as its group. The process is looked at
/// again on every call, so the number of a game that has ended, or a recycled one, is nobody.
pub(crate) fn steam_game_of(reaper: u32) -> Option<SteamGame> {
    let cmdline = std::fs::read(format!("/proc/{reaper}/cmdline")).ok()?;
    let appid = steam_launch_appid(&cmdline)?.to_string();
    Some(SteamGame { reaper, starttime: proc_start_time(reaper)?, appid })
}

/// The overview card of a running Steam game. One that was started from Big Picture has no name
/// from us: its title comes from the Steam library.
pub(crate) fn steam_card(game: &SteamGame) -> LiveApp {
    let label = STEAM_WATCHED.lock().unwrap_or_else(|e| e.into_inner()).get(&game.appid).map(|w| w.label.clone());
    let (name, id) = label.unwrap_or_else(|| {
        (crate::library::steam_title(&game.appid).unwrap_or_else(|| "Steam game".into()), None)
    });
    LiveApp { group: game.reaper, name, id, starttime: game.starttime, game: true, exec: Vec::new(), survivors: Vec::new(), closing: false, had_window: false, window: None }
}

/// Is a `reaper SteamLaunch AppId=<appid>` process alive? Scans /proc; the registry.vdf
/// "Running" flag this used to rely on is no longer written by current Steam clients
/// (observed 2026-09-13: a 681-byte registry.vdf with no "apps" block at all), which made
/// every launch look like it never started.
fn steam_app_process_running(appid: &str) -> bool {
    let Ok(rd) = std::fs::read_dir("/proc") else { return false };
    rd.flatten().any(|e| {
        e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
            && std::fs::read(e.path().join("cmdline"))
                .map(|c| cmdline_is_steam_launch(&c, appid))
                .unwrap_or(false)
    })
}

/// `(ppid, starttime)` from /proc/<pid>/stat — same field discipline as `proc_start_time`
/// (parse after the LAST ')' so a comm with spaces/parens can't shift the fields).
fn proc_ppid_and_start(pid: u32) -> Option<(u32, u64)> {
    let stat = crate::proc::read_proc(pid, "stat")?;
    let rest = stat.rsplit_once(')')?.1;
    let mut f = rest.split_whitespace();
    let ppid = f.nth(1)?.parse().ok()?; // state, PPID
    let start = f.nth(17)?.parse().ok()?; // …, starttime (field 22)
    Some((ppid, start))
}

/// Every process under Steam's launch reaper(s) for `appid` — the reaper, the game, and
/// anything the game forked — **deepest first**, each with its kernel start time so the
/// caller can signal it recycle-safely via `signal_pid_verified`.
///
/// Deepest first matters: SIGTERM the reaper before the game and the game is reparented
/// to Steam (a subreaper) and keeps running with nothing left that knows it belongs to
/// this launch. One /proc walk builds the parent map; roots are the cmdline matches.
fn steam_app_process_tree(appid: &str) -> Vec<(u32, u64)> {
    let Ok(rd) = std::fs::read_dir("/proc") else { return Vec::new() };
    let mut roots = Vec::new();
    let mut children: std::collections::HashMap<u32, Vec<u32>> = std::collections::HashMap::new();
    let mut start: std::collections::HashMap<u32, u64> = std::collections::HashMap::new();
    for e in rd.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        let Some((ppid, st)) = proc_ppid_and_start(pid) else { continue };
        start.insert(pid, st);
        children.entry(ppid).or_default().push(pid);
        if std::fs::read(e.path().join("cmdline")).is_ok_and(|c| cmdline_is_steam_launch(&c, appid)) {
            roots.push(pid);
        }
    }
    // Breadth-first from the roots, then reversed: parents come before children in `order`,
    // so the reverse is deepest-first. A pid reached twice (impossible in a tree, cheap to
    // guard) is kept once. A pid that must never be signalled is pruned WITH its subtree:
    // `steam://` handoffs can start the Steam client itself under a game when Steam was not
    // already running, and whatever lives under that client is no part of this launch.
    let mut order: Vec<u32> = Vec::new();
    let mut queue: std::collections::VecDeque<u32> = roots.into_iter().collect();
    while let Some(pid) = queue.pop_front() {
        if order.contains(&pid) || never_close_as_steam_game(pid) {
            continue;
        }
        order.push(pid);
        if let Some(kids) = children.get(&pid) {
            queue.extend(kids.iter().copied());
        }
    }
    order.into_iter().rev().filter_map(|pid| start.get(&pid).map(|&st| (pid, st))).collect()
}

/// Process names that are the Steam client, not a game. Matched against `comm`, which exec
/// sets from the executable's file name (not argv[0]), truncated to 15 bytes.
const STEAM_CLIENT_COMMS: &[&[u8]] = &[b"steam", b"steamwebhelper", b"steam.sh"];

/// Never part of "the Steam game being closed": init, OmniDeck itself, and the Steam client.
fn never_close_as_steam_game(pid: u32) -> bool {
    if pid <= 1 || pid == std::process::id() {
        return true;
    }
    match std::fs::read(format!("/proc/{pid}/comm")) {
        Ok(comm) => STEAM_CLIENT_COMMS.contains(&comm.strip_suffix(b"\n").unwrap_or(&comm)),
        Err(_) => true, // gone or unreadable: nothing to verify against, so do not signal it
    }
}

/// Close every Steam game a watcher currently tracks (see `watch_steam_game`). One that does not
/// close by itself gets SIGTERM: the whole reaper subtree, deepest first, each pid verified
/// against the start time read moments ago. Returns true if any was asked or signalled. The watcher then sees the reaper gone for three
/// polls and emits `app-exited` exactly as it does for a normal quit — no special path.
pub(crate) fn close_steam_games() -> bool {
    let watched: Vec<String> =
        STEAM_WATCHED.lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect();
    // Every game, not just the first one that takes the signal.
    watched.iter().fold(false, |any, appid| close_steam_game(appid) | any)
}

/// Close one Steam game: also what "Close" on its overview card does, there for a game started
/// from Big Picture too, because the user pointed at it. False if nothing of it is running
/// (still launching, or already gone).
///
/// Its window is asked first (`end_once_saved`).
pub(crate) fn close_steam_game(appid: &str) -> bool {
    let game = steam_games().into_iter().find(|g| g.appid == appid);
    if game.as_ref().is_some_and(|g| told_before(&[(g.reaper, g.starttime)])) {
        tracing::warn!(appid, "watchdog: the Steam game is closed for the second time and still here; killing it");
        return signal_all(&steam_app_process_tree(appid), libc::SIGKILL);
    }
    if let Some(game) = &game { crate::pause::resume(game.reaper); } // paused it hears nothing
    let Some(game) = game else { return end_steam_game(appid) };
    let id = vec![(game.reaper, game.starttime)];
    if !crate::switcher::ask_to_close(&Closing::Steam(&game)) { return asked_already(&id) || end_steam_game(appid); }
    tracing::info!(appid, "watchdog: asked the Steam game to close");
    // This very run of it: the same game may be started again meanwhile.
    let same_run = move || proc_start_time(game.reaper) == Some(game.starttime);
    let appid = appid.to_string();
    let of = appid.clone();
    end_once_saved(id, same_run, move || steam_app_process_tree(&of), move || end_steam_game(&appid));
    true
}

/// SIGTERM one Steam game's launch tree (see `close_steam_games`). Steam's wrapper is left to end by
/// itself while the game has a window. A game that hangs can be deaf to the signal (SDL makes an
/// event of it that nobody reads), and without the wrapper it had no card any more, so no second
/// Close could end it. Once the window has gone there is no card either: a helper that hangs (Wine's
/// services do at times) would keep the wrapper, and with it the game's tile, busy for good.
fn end_steam_game(appid: &str) -> bool {
    let windowless = |appid: &str| steam_games().iter().find(|g| g.appid == appid)
        .is_some_and(|g| crate::switcher::steam_game_shows(g) == Some(false));
    let tree = steam_app_process_tree(appid);
    let (ended, spared) = without_wrapper(tree, |pid| steam_game_of(pid).is_some(), windowless(appid));
    if ended.is_empty() { return false; }
    tracing::info!(appid, procs = ended.len(), "watchdog: ending the Steam game's process tree");
    if let Some(run) = spared {
        let appid = appid.to_string();
        end_after_grace(move || proc_start_time(run.0) == Some(run.1), move || {
            windowless(&appid) && signal_all(&steam_app_process_tree(&appid), libc::SIGTERM)
        });
    }
    signal_all(&ended, libc::SIGTERM)
}

/// What of a game's launch `tree` gets the signal, and the wrapper, if it is spared.
#[allow(clippy::type_complexity)]
fn without_wrapper(tree: Vec<(u32, u64)>, wrapper: impl Fn(u32) -> bool, windowless: bool) -> (Vec<(u32, u64)>, Option<(u32, u64)>) {
    let (kept, rest): (Vec<_>, Vec<_>) = tree.iter().copied().partition(|&(pid, _)| wrapper(pid));
    if windowless || rest.is_empty() { (tree, None) } else { (rest, kept.last().copied()) }
}

/// Exit watchdog for a Steam launch (M2): the `steam://` URI returns immediately, so we
/// poll for the game's `reaper SteamLaunch AppId=` process (registry.vdf's "Running" flag
/// as a fallback for older clients) — wait for it to appear (cold start can be slow), then
/// wait for it to go away — then tell the UI.
///
/// Focus return is normally AUTOMATIC: gamescope shows the window whose STEAM_GAME=769
/// ("main application") once a higher-priority game window is destroyed (per ChimeraOS
/// gamescope-session docs). So our window reappearing is gamescope's job, not ours. The
/// re-stamp below is a belt-and-suspenders no-op if the atom is still set; if M2 shows
/// gamescope NOT returning to us, the stronger lever is GAMESCOPECTRL_BASELAYER_APPID on
/// the root window (pins our appid as the base layer) — add that only if needed.
///
/// One watcher per appid: the guard is claimed here and released when the thread ends, so
/// a launch of an app that is already launching/running is a no-op for the caller
/// (`launch_game` checks [`SteamWatchGuard::claim`] BEFORE talking to Steam — a second
/// `steam://rungameid` only makes Steam pop "already running" and re-raise the game
/// mid-load, which wedged KH3 on a black frame on the couch box, 2026-09-13).
pub fn watch_steam_game(app: tauri::AppHandle, appid: String, name: String, id: Option<String>, guard: SteamWatchGuard) {
    let exit_key = id.unwrap_or_else(|| name.clone());
    std::thread::spawn(move || {
        let _guard = guard; // released when this thread returns, on every path below
        let reg = steam_registry_path();
        // Once the process has been seen, its absence is a confirmed exit — no registry
        // needed. Before that, fall back to the registry (None = unknown).
        let mut seen_process = false;
        let mut absent_polls = 0u32;
        let mut running = || -> Option<bool> {
            if steam_app_process_running(&appid) {
                if !seen_process {
                    if let Some(game) = STEAM_WATCHED.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&appid) { game.seen = true; }
                }
                seen_process = true;
                absent_polls = 0;
                return Some(true);
            }
            if seen_process {
                // One missed poll is not an exit (proc scan racing a Steam relaunch, a
                // reaper re-exec); three in a row is.
                absent_polls += 1;
                return Some(absent_polls < 3);
            }
            reg.as_deref()
                .and_then(|r| std::fs::read_to_string(r).ok())
                .and_then(|t| steam_app_running(&t, &appid))
        };
        // Phase 1: confirm it actually started (up to ~120s for a cold Steam + shader pre-cache).
        let mut started = false;
        for _ in 0..240 {
            std::thread::sleep(std::time::Duration::from_millis(500));
            if running() == Some(true) {
                started = true;
                break;
            }
        }
        if !started {
            tracing::warn!("watchdog: '{name}' never reported running; giving up");
            let _ = app.emit("app-exited", exit_key);
            return;
        }
        tracing::info!("watchdog: '{name}' is running");
        // Phase 2: wait for exit. running()==None means "unknown" (registry momentarily
        // unreadable, or the appid block vanished after a Steam restart). Tolerate brief None
        // runs, but give up after a long stretch so a Steam crash mid-game can't spin this
        // thread at 1 Hz forever.
        let mut unknown = 0u32;
        loop {
            match running() {
                Some(false) => break,      // confirmed stopped
                Some(true) => unknown = 0, // confirmed running — reset the unknown counter
                None => {
                    unknown += 1;
                    if unknown >= 900 {
                        tracing::warn!("watchdog: '{name}' state unknown for ~15 min; giving up");
                        break;
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(1000));
        }
        tracing::info!("watchdog: '{name}' exited — refocusing OmniDeck");
        let _ = app.emit("app-exited", exit_key);
        // Best-effort focus recovery in a gamescope session.
        if crate::session::in_session() {
            stamp_steam_atom_once();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{
        close_handoff_games, close_steam_games, cmdline_is_steam_launch, marker_processes,
        proc_ppid_and_start, proc_start_time, signal_pid_verified, steam_app_process_tree,
        steam_app_running, steam_card, steam_game_of, steam_games, GameMarker, SteamWatchGuard, HANDOFF,
        TEST_REGISTRIES,
    };

    /// Poll `f` every 10 ms for up to 3 s.
    fn wait_for(mut f: impl FnMut() -> bool) -> bool {
        for _ in 0..300 {
            if f() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        false
    }

    /// Direct children of `pid`, from one /proc scan.
    fn children_of(pid: u32) -> Vec<u32> {
        std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
            .filter(|&p| proc_ppid_and_start(p).is_some_and(|(ppid, _)| ppid == pid))
            .collect()
    }
    const SAMPLE: &str = r#"
"Registry" { "HKCU" { "Software" { "Valve" { "Steam" { "apps" {
  "570"   { "running"  "1"  "installed"  "1" }
  "12570" { "running"  "0" }
  "440"   { "Running"  "0"  "name"  "Team Fortress" }
}}}}}}"#;

    /// The reopen after a failed start must not mistake a normal end for one.
    #[test]
    fn only_an_early_error_we_did_not_cause_is_a_failed_start() {
        let ended = |script: &str| {
            let mut c = std::process::Command::new("sh").args(["-c", script]).spawn().unwrap();
            let _ = c.wait();
            c
        };
        let soon = std::time::Duration::from_secs(3);
        assert!(super::failed_start(&mut ended("exit 1"), soon, false));
        assert!(super::failed_start(&mut ended("kill -ABRT $$"), soon, false), "a crash");
        assert!(!super::failed_start(&mut ended("exit 0"), soon, false), "the user quit it");
        assert!(!super::failed_start(&mut ended("kill -TERM $$"), soon, true), "we closed it");
        assert!(!super::failed_start(&mut ended("exit 1"), super::START_WINDOW, false), "it had been running");
    }

    #[test]
    fn only_a_new_process_has_just_started() {
        let me = super::proc_start_time(std::process::id()).unwrap();
        assert!(super::just_started(me), "this test run");
        assert!(!super::just_started(0), "started with the machine");
    }

    #[test]
    fn only_an_error_of_its_own_is_a_failed_start() {
        let end = |script: &str| std::process::Command::new("sh").args(["-c", script]).status().unwrap();
        for failed in ["exit 1", "exit 127", "kill -SEGV $$", "exit 139"] {
            assert!(super::failed(end(failed)), "{failed}");
        }
        for fine in ["exit 0", "kill -TERM $$", "kill -KILL $$", "exit 143"] {
            assert!(!super::failed(end(fine)), "{fine}");
        }
    }

    #[test]
    fn detects_running_and_stopped() {
        assert_eq!(steam_app_running(SAMPLE, "570"), Some(true));
        assert_eq!(steam_app_running(SAMPLE, "440"), Some(false)); // case-insensitive key
        assert_eq!(steam_app_running(SAMPLE, "12570"), Some(false));
        assert_eq!(steam_app_running(SAMPLE, "99999"), None); // not present
    }

    #[test]
    fn quoted_appid_does_not_match_substring() {
        // "57" must NOT match the "570"/"12570" blocks (quote-anchored).
        assert_eq!(steam_app_running(SAMPLE, "57"), None);
    }

    /// A game without "running" took the next one's, and its tile did nothing while that one ran.
    #[test]
    fn the_next_games_entry_is_not_its_own() {
        let text = r#""apps" { "570" { "installed" "1" } "620" { "name" "Spiel™" "Running" "1" } }"#;
        assert_eq!(steam_app_running(text, "570"), None);
        assert_eq!(steam_app_running(text, "620"), Some(true));
        let long = format!("\"apps\" {{ \"570\" {{ \"name\" \"{}\" }} }}", "é".repeat(300));
        assert_eq!(steam_app_running(&long, "570"), None, "a long name with accents");
    }

    // A real /proc/<pid>/cmdline of Steam's launch wrapper (2026-09-13).
    const REAPER: &[u8] = b"/home/me/.local/share/Steam/ubuntu12_32/reaper\0SteamLaunch\0AppId=2552450\0--\0/mnt/games/Steam/steamapps/common/SteamLinuxRuntime_4/_v2-entry-point\0";

    #[test]
    fn reaper_cmdline_matches_exact_appid_only() {
        assert!(cmdline_is_steam_launch(REAPER, "2552450"));
        assert!(!cmdline_is_steam_launch(REAPER, "255245")); // prefix
        assert!(!cmdline_is_steam_launch(REAPER, "25524500")); // longer
        // The game binary itself is not the reaper.
        assert!(!cmdline_is_steam_launch(b"/games/KH3.exe\0-AppId=2552450\0", "2552450"));
        // SteamLaunch with nothing after it must not panic or match.
        assert!(!cmdline_is_steam_launch(b"reaper\0SteamLaunch\0", "2552450"));
        // Steam's pre-launch install-script evaluator: same reaper, extra Install=1 token.
        assert!(!cmdline_is_steam_launch(
            b"reaper\0SteamLaunch\0AppId=2552450\0Install=1\0--\0/x/iscriptevaluator.exe\0",
            "2552450"
        ));
        assert!(cmdline_is_steam_launch(b"reaper\0SteamLaunch\0AppId=2552450\0--\0/x/game.exe\0", "2552450"));
        assert!(!cmdline_is_steam_launch(b"", "2552450"));
    }

    /// The card of a running Steam game: found by Steam's launch wrapper, named after the launch
    /// OmniDeck made, and closed through the wrapper's tree. A pid that is no such wrapper is no
    /// card, so a stale or made-up number from the page signals nothing.
    #[test]
    fn a_running_steam_game_has_a_card_that_closes_it() {
        let _serial = crate::sync::lock_or_recover(&TEST_REGISTRIES, "watchdog.TEST_REGISTRIES");
        let appid = format!("7{}", std::process::id());
        let mut sh = std::process::Command::new("sh")
            .args(["-c", "sleep 30; :", "SteamLaunch", &format!("AppId={appid}")])
            .stdin(std::process::Stdio::null())
            .spawn()
            .expect("spawn sh");
        assert!(wait_for(|| steam_app_process_tree(&appid).len() >= 2), "sh never forked sleep");
        let game = steam_games().into_iter().find(|g| g.appid == appid).expect("listed");
        assert_eq!(game.reaper, sh.id());
        assert_eq!(steam_game_of(sh.id()).as_ref(), Some(&game));
        assert_eq!(steam_game_of(std::process::id()), None);
        assert_eq!(steam_card(&game).name, "Steam game", "started elsewhere and not in the library");
        let guard = SteamWatchGuard::claim(&appid, "Half-Life", Some("steam:70#1")).expect("not watched yet");
        let card = steam_card(&game);
        assert_eq!((card.group, card.name.as_str(), card.id.as_deref()), (sh.id(), "Half-Life", Some("steam:70#1")));
        drop(guard);
        assert!(super::close_group(card.group), "no signal landed");
        assert!(wait_for(|| sh.try_wait().ok().flatten().is_some()), "the wrapper survived");
        assert!(!super::close_group(card.group), "closing it twice must signal nothing");
    }

    #[test]
    fn one_watcher_per_appid_until_released() {
        let a = SteamWatchGuard::claim("900001", "Game", None).expect("first claim");
        assert!(SteamWatchGuard::claim("900001", "Game", None).is_none(), "second launch must be a no-op");
        assert!(SteamWatchGuard::claim("900002", "Game", None).is_some(), "other appids unaffected");
        drop(a);
        assert!(SteamWatchGuard::claim("900001", "Game", None).is_some(), "released when the watcher ends");
    }

    /// A press on the tile of a game that has just ended waits for the watcher, and starts it then.
    /// One that is still starting is not waited for: pressed again, it must not be started twice.
    #[test]
    fn a_press_waits_only_for_a_game_that_has_ended() {
        let appid = format!("6{}", std::process::id());
        let guard = SteamWatchGuard::claim(&appid, "Game", None).expect("not watched yet");
        let waited = || { let t = std::time::Instant::now(); super::wait_if_just_ended(&appid); t.elapsed().as_millis() };
        assert!(waited() < 150, "it has not been there yet");
        super::STEAM_WATCHED.lock().unwrap().get_mut(&appid).unwrap().seen = true;
        let mut sh = std::process::Command::new("sh")
            .args(["-c", "sleep 30; :", "SteamLaunch", &format!("AppId={appid}")]).spawn().expect("spawn sh");
        assert!(wait_for(|| super::steam_app_process_running(&appid)));
        assert!(waited() < 150, "it runs");
        let _ = sh.kill();
        let _ = sh.wait();
        let watcher = std::thread::spawn(move || { std::thread::sleep(std::time::Duration::from_millis(400)); drop(guard); });
        assert!((350..2000).contains(&waited()), "until its watcher is done");
        watcher.join().unwrap();
        assert!(SteamWatchGuard::claim(&appid, "Game", None).is_some(), "and then it can start");
    }

    /// Explicit close-all must reach a Steam game OmniDeck launched (couch box 2026-09-15: the
    /// close chord ended every owned app but the game). The stand-in for `reaper SteamLaunch
    /// AppId=<id> -- game` is `sh` carrying the marker in its argv as unused positional
    /// parameters, with a forked child like the real reaper. The tree must come back deepest
    /// first and the close must take BOTH processes.
    #[test]
    fn close_steam_games_terminates_the_whole_reaper_tree_deepest_first() {
        let _serial = crate::sync::lock_or_recover(&TEST_REGISTRIES, "watchdog.TEST_REGISTRIES");
        let appid = format!("9{}", std::process::id()); // unique per test process
        let _guard = SteamWatchGuard::claim(&appid, "Game", None).expect("appid not yet watched");
        // Two commands, so sh must stay resident as the parent (a lone `sleep` gets exec'd).
        let mut sh = std::process::Command::new("sh")
            .args(["-c", "sleep 30; :", "SteamLaunch", &format!("AppId={appid}")])
            .stdin(std::process::Stdio::null())
            .spawn()
            .expect("spawn sh");
        assert!(wait_for(|| steam_app_process_tree(&appid).len() >= 2), "sh never forked sleep");
        let tree = steam_app_process_tree(&appid);
        assert_eq!(tree.len(), 2, "sh + its sleep child: {tree:?}");
        assert_eq!(tree[1].0, sh.id(), "the root (sh) must come LAST (deepest first)");
        assert_ne!(tree[0].0, sh.id());

        assert!(close_steam_games(), "no signal landed");
        // sh ends with its game, like Steam's wrapper — reap it so the pid can't linger as a zombie.
        assert!(wait_for(|| sh.try_wait().ok().flatten().is_some()), "sh survived its game");
        let (kid, kid_start) = tree[0];
        assert!(wait_for(|| proc_start_time(kid) != Some(kid_start)), "the forked sleep survived SIGTERM");
        // The launch tree is gone: a second close is a no-op, not a blind kill.
        assert!(!close_steam_games());
    }

    /// Many games put their window away first and save then: there is no window left to ask at the next
    /// Close, or when the session ends. The SIGTERM for a game without a window ended them in the save.
    #[test]
    fn a_game_that_saves_without_its_window_is_left_to_it_by_the_next_close() {
        use std::os::unix::process::CommandExt;
        let _serial = crate::sync::lock_or_recover(&TEST_REGISTRIES, "watchdog.TEST_REGISTRIES");
        let appid = format!("8{}", std::process::id());
        let _guard = SteamWatchGuard::claim(&appid, "Game", None).expect("appid not yet watched");
        let mut steam = std::process::Command::new("sh")
            .args(["-c", "sleep 30; :", "SteamLaunch", &format!("AppId={appid}")]).spawn().expect("spawn sh");
        let mut app = std::process::Command::new("sh").args(["-c", "sleep 30; :"]).process_group(0).spawn().expect("spawn sh");
        let id = |pid: u32| (pid, proc_start_time(pid).expect("it runs"));
        let (wrapper, group) = (id(steam.id()), id(app.id()));
        assert!(wait_for(|| steam_app_process_tree(&appid).len() == 2 && crate::switcher::group_members(group.0).len() == 2));
        super::track_group_for_test(group.0);
        super::LIVE_GROUPS.lock().unwrap().iter_mut().filter(|a| a.group == group.0).for_each(|a| a.game = true);

        let asked = super::Asked::note(vec![wrapper, group]);
        assert!(close_steam_games() && super::close_app(group.0), "both are on their way out");
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(steam_app_process_tree(&appid).len(), 2, "the Steam game was ended in its save");
        assert_eq!(crate::switcher::group_members(group.0).len(), 2, "the other game was ended in its save");

        drop(asked);
        // Only its starter has ended: it is known by what goes on.
        let rest: Vec<_> = crate::switcher::group_members(group.0).into_iter().filter(|m| *m != group).collect();
        let asked = super::Asked::note(rest);
        assert!(super::close_app(group.0));
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(crate::switcher::group_members(group.0).len(), 2);

        drop(asked);
        assert!(close_steam_games() && super::close_app(group.0));
        assert!(wait_for(|| steam.try_wait().ok().flatten().is_some() && app.try_wait().ok().flatten().is_some()), "nobody waits for them any more");
        super::forget_group_for_test(group.0);
    }

    #[test]
    fn a_game_that_writes_or_waits_for_the_disk_is_saving() {
        let (start, mut writes) = (std::time::Instant::now(), super::Writes::default());
        let mut note = |ms: u64, kib: u64, waits| writes.note(start + std::time::Duration::from_millis(ms), kib * 1024, waits);
        assert!(!note(0, 90_000, false), "what it wrote while it was played");
        assert!(!note(200, 90_004, false), "a line in its log");
        assert!(note(400, 90_500, false));
        assert!(note(2_300, 90_500, false), "a pause between two parts");
        assert!(!note(2_500, 90_500, false), "done, and it is still here");
        assert!(!note(2_700, 90_500, true), "every program waits for the disk now and then");
        assert!(!note(2_900, 90_500, true));
        assert!(note(3_100, 90_500, true), "all of it goes to a slow disk now");
        assert!(!note(5_200, 400, false), "its helper has ended");
        assert!(note(5_400, 500, false), "and the game goes on");
    }

    /// A Windows game has ended, and a helper of Wine hangs below Steam's wrapper: no window and no
    /// card, so nobody could close it a second time, and its tile stayed dead.
    #[test]
    fn steams_wrapper_is_spared_only_while_its_game_has_a_window() {
        let tree = vec![(30, 3), (20, 2), (10, 1)]; // deepest first, 10 is the wrapper
        let end = |tree: &[(u32, u64)], windowless| super::without_wrapper(tree.to_vec(), |pid| pid == 10, windowless);
        assert_eq!(end(&tree, false), (vec![(30, 3), (20, 2)], Some((10, 1))));
        assert_eq!(end(&tree, true), (tree.clone(), None));
        assert_eq!(end(&tree[2..], false), (vec![(10, 1)], None), "only the wrapper is left");
    }

    /// A game that hangs and is deaf to SIGTERM keeps its card, and the second Close ends it.
    #[test]
    fn a_steam_game_that_ignores_the_first_close_can_be_closed_again() {
        let _serial = crate::sync::lock_or_recover(&TEST_REGISTRIES, "watchdog.TEST_REGISTRIES");
        let appid = format!("5{}", std::process::id());
        let mut sh = std::process::Command::new("sh")
            .args(["-c", "sh -c \"trap '' TERM; while :; do sleep .1; done\"; :", "SteamLaunch", &format!("AppId={appid}")])
            .stdin(std::process::Stdio::null()).spawn().expect("spawn sh");
        assert!(wait_for(|| steam_app_process_tree(&appid).len() >= 3), "the game never started");
        let game = children_of(sh.id())[0];
        let start = proc_start_time(game);

        assert!(super::close_steam_game(&appid));
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(proc_start_time(game), start, "control: it does not listen");
        assert!(sh.try_wait().unwrap().is_none() && steam_games().iter().any(|g| g.appid == appid), "its card is gone");

        super::TOLD.lock().unwrap().iter_mut().filter(|((pid, _), _)| *pid == sh.id())
            .for_each(|t| t.1 = std::time::Instant::now() - super::CLOSE_GRACE * 2);
        assert!(super::close_steam_game(&appid));
        assert!(wait_for(|| proc_start_time(game) != start), "it survived the second Close");
        assert!(wait_for(|| sh.try_wait().ok().flatten().is_some()));
    }

    /// Close ends the game, never the Steam client. A `steam://` handoff from inside a game
    /// can start the client under the game's tree; that client — named `steam` here via a
    /// symlink to sh, since `comm` comes from the exec'd file name — and everything under it
    /// must be pruned, so the close signals the launch root alone.
    #[test]
    fn steam_close_never_signals_the_steam_client_or_its_children() {
        let _serial = crate::sync::lock_or_recover(&TEST_REGISTRIES, "watchdog.TEST_REGISTRIES");
        let appid = format!("8{}", std::process::id());
        let _guard = SteamWatchGuard::claim(&appid, "Game", None).expect("appid not yet watched");
        let dir = std::env::temp_dir().join(format!("omnideck-steam-comm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake_client = dir.join("steam");
        std::os::unix::fs::symlink("/bin/sh", &fake_client).unwrap();
        let script = format!("{} -c 'sleep 30; sleep 30'; sleep 30", fake_client.display());
        let mut root = std::process::Command::new("sh")
            .args(["-c", &script, "SteamLaunch", &format!("AppId={appid}")])
            .stdin(std::process::Stdio::null())
            .spawn()
            .expect("spawn sh");
        let root_pid = root.id();
        let client = || children_of(root_pid).into_iter().next();
        assert!(wait_for(|| client().is_some_and(|c| !children_of(c).is_empty())), "fake client never forked");
        let client_pid = client().unwrap();
        let client_kid = children_of(client_pid)[0];
        let survivors: Vec<(u32, u64)> =
            [client_pid, client_kid].iter().map(|&p| (p, proc_start_time(p).unwrap())).collect();

        let tree = steam_app_process_tree(&appid);
        assert_eq!(tree.iter().map(|&(p, _)| p).collect::<Vec<_>>(), [root_pid], "client not pruned: {tree:?}");
        assert!(close_steam_games(), "no signal landed on the launch root");
        assert!(wait_for(|| root.try_wait().ok().flatten().is_some()), "launch root survived SIGTERM");
        for &(p, st) in &survivors {
            assert_eq!(proc_start_time(p), Some(st), "pid {p} under the Steam client was signalled");
        }
        for &(p, st) in &survivors {
            signal_pid_verified(p, st, libc::SIGKILL); // test cleanup only
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A tile whose command starts the real program and then ends. The group used to be dropped
    /// with the starter, although its app was on screen: Guide and close-all lost it.
    #[test]
    fn an_app_outlives_the_starter_that_launched_it() {
        use super::{follow_survivors, group_verified, live_groups, signal_group_verified};
        use std::os::unix::process::CommandExt;
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        use std::time::{Duration, Instant};
        let _serial = crate::sync::lock_or_recover(&TEST_REGISTRIES, "watchdog.TEST_REGISTRIES");
        let start = |script: &str| {
            let mut c = std::process::Command::new("sh")
                .args(["-c", script]).process_group(0).stdin(std::process::Stdio::null()).spawn().expect("spawn sh");
            super::track_group_for_test(c.id());
            c.wait().expect("starter exit"); // reaped: only the survivors can vouch for the group
            c.id()
        };
        let tick = Duration::from_millis(5);

        let group = start("sleep 30 & exit 0");
        assert!(!group_verified(group), "control: without its leader the group is unknown");
        let window = std::sync::Arc::new(AtomicBool::new(true));
        let w = window.clone();
        let follower = std::thread::spawn(move || {
            follow_survivors(group, false, Duration::from_secs(20), tick, |_| w.load(SeqCst))
        });
        assert!(wait_for(|| group_verified(group)), "the surviving app is not recognized");
        assert!(live_groups().contains(&group) && !follower.is_finished());
        assert!(signal_group_verified(group, libc::SIGTERM), "close must reach it");
        assert!(follower.join().unwrap(), "it had a window");
        assert!(!group_verified(group));
        super::forget_group_for_test(group);

        // Helpers that stay behind without a window do not keep the app alive.
        let group = start("sleep 30 & exit 0");
        let began = Instant::now();
        assert!(!follow_survivors(group, true, Duration::from_millis(300), tick, |_| false));
        assert!(began.elapsed() < Duration::from_millis(280), "a closed app gets a third of the grace");
        // One that was asked to close saves without its window, and stays known while it is waited for.
        let asked = super::Asked::note(crate::switcher::group_members(group));
        let follower = std::thread::spawn(move || follow_survivors(group, true, Duration::from_millis(300), tick, |_| false));
        std::thread::sleep(Duration::from_millis(400));
        assert!(!follower.is_finished() && live_groups().contains(&group));
        drop(asked);
        assert!(!follower.join().unwrap());
        assert!(signal_group_verified(group, libc::SIGKILL));
        super::forget_group_for_test(group);

        // The usual exit, with nobody left, is reported at once.
        let group = start("exit 0");
        let began = Instant::now();
        assert!(!follow_survivors(group, true, Duration::from_secs(20), tick, |_| true));
        assert!(began.elapsed() < Duration::from_secs(2));
        super::forget_group_for_test(group);
    }

    /// Two programs in a wrapper. One does not listen: what the other one left behind ran on for good.
    #[test]
    fn what_one_session_leaves_behind_does_not_wait_for_another_one() {
        use std::os::unix::process::CommandExt;
        let _serial = crate::sync::lock_or_recover(&TEST_REGISTRIES, "watchdog.TEST_REGISTRIES");
        let mut sh = std::process::Command::new("sh").args(["-c", "setsid sh -c 'sleep 31; :' & setsid sh -c 'trap \"\" TERM; sleep 32; :' & wait"])
            .process_group(0).stdin(std::process::Stdio::null()).spawn().expect("spawn sh");
        super::track_group_for_test(sh.id());
        assert!(wait_for(|| super::outside_the_group(sh.id()).len() == 4), "the programs never started");
        let all = super::outside_the_group(sh.id());
        let worker = *all.iter().find(|(pid, _)| std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|c| c == b"sleep\x0031\x00")).unwrap();
        assert!(super::close_group(sh.id()));
        let told = wait_for(|| proc_start_time(worker.0) != Some(worker.1));
        super::signal_all(&all, libc::SIGKILL);
        let _ = sh.wait();
        super::forget_group_for_test(sh.id());
        assert!(told, "it runs on");
    }

    /// The number of a launch that has ended can be another program's by now.
    #[test]
    fn nothing_of_another_program_with_the_same_number_is_ours() {
        use std::os::unix::process::CommandExt;
        let _serial = crate::sync::lock_or_recover(&TEST_REGISTRIES, "watchdog.TEST_REGISTRIES");
        let mut sh = std::process::Command::new("sh").args(["-c", "setsid sleep 30 & wait"])
            .process_group(0).stdin(std::process::Stdio::null()).spawn().expect("spawn sh");
        super::track_group_for_test(sh.id());
        assert!(wait_for(|| super::outside_the_group(sh.id()).len() == 1), "the program never started");
        let theirs = super::outside_the_group(sh.id());
        crate::sync::lock_or_recover(&super::LIVE_GROUPS, "watchdog.LIVE_GROUPS").iter_mut().filter(|a| a.group == sh.id()).for_each(|a| a.starttime += 1);
        let found = super::outside_the_group(sh.id());
        super::signal_all(&theirs, libc::SIGKILL);
        let _ = sh.wait();
        super::forget_group_for_test(sh.id());
        assert_eq!(found, []);
    }

    /// `setsid app` in a wrapper script that waits for it.
    #[test]
    fn close_reaches_a_program_with_a_session_of_its_own() {
        use std::os::unix::process::CommandExt;
        let _serial = crate::sync::lock_or_recover(&TEST_REGISTRIES, "watchdog.TEST_REGISTRIES");
        let mut sh = std::process::Command::new("sh").args(["-c", "setsid sh -c 'sleep 30; :' & wait"])
            .process_group(0).stdin(std::process::Stdio::null()).spawn().expect("spawn sh");
        super::track_group_for_test(sh.id());
        let apart = |group| super::outside_the_group(group);
        assert!(wait_for(|| apart(sh.id()).len() == 2), "the program never started");
        let procs = apart(sh.id());
        assert!(super::close_group(sh.id()));
        // Also what the first process of that session leaves behind.
        assert!(wait_for(|| procs.iter().all(|&(pid, start)| proc_start_time(pid) != Some(start))), "it runs on without its wrapper");
        let _ = sh.wait();
        super::forget_group_for_test(sh.id());
    }

    #[test]
    fn only_launchers_and_web_pages_need_the_mouse_in_a_game_tile() {
        use super::cmdline_needs_mouse;
        assert!(cmdline_needs_mouse(b"/usr/bin/python3\0/usr/bin/lutris\0"));
        assert!(cmdline_needs_mouse(b"/opt/Heroic/heroic\0--no-gui\0"));
        assert!(cmdline_needs_mouse(b"/opt/brave/brave\0--app=https://www.xbox.com/play\0"));
        assert!(cmdline_needs_mouse(b"/opt/brave/brave --kiosk --app=https://www.xbox.com/play\0"), "as Chromium rewrites it");
        assert!(cmdline_needs_mouse(b"/usr/lib/firefox/firefox\0--kiosk\0https://play.geforcenow.com\0"));
        assert!(!cmdline_needs_mouse(b"Z:\\games\\lutris\\Game.exe\0-windowed\0"));
        assert!(!cmdline_needs_mouse(b"/usr/bin/retroarch\0--fullscreen\0"));
        assert!(!cmdline_needs_mouse(b""));
        assert!(!super::needs_mouse(std::process::id()));
    }

    fn lutris_marker(name: &str) -> GameMarker {
        GameMarker::new(&["lutris"], vec![("LUTRIS_GAME_UUID".into(), None), ("GAME_NAME".into(), Some(name.into()))])
    }

    #[test]
    fn marker_matches_whole_variables_only() {
        let m = lutris_marker("Horizon Forbidden West");
        let env = b"HOME=/h\0LUTRIS_GAME_UUID=3f2a\0GAME_NAME=Horizon Forbidden West\0";
        assert!(m.matches_environ(env));
        // value must match exactly, not as a prefix
        assert!(!m.matches_environ(b"LUTRIS_GAME_UUID=1\0GAME_NAME=Horizon Forbidden West 2\0"));
        // every variable is required
        assert!(!m.matches_environ(b"GAME_NAME=Horizon Forbidden West\0"));
        // a key that merely starts with the marker key is a different variable
        assert!(!m.matches_environ(b"LUTRIS_GAME_UUID_X=1\0GAME_NAME=Horizon Forbidden West\0"));
        assert!(!m.matches_environ(b""));
        assert!(!GameMarker::new(&["x"], vec![]).matches_environ(env), "an empty marker matches nothing");
    }

    #[test]
    fn launcher_cmdline_matches_the_file_name_of_the_first_two_args() {
        let m = lutris_marker("x");
        assert!(m.is_launcher_cmdline(b"/usr/bin/python3\0/usr/bin/lutris\0"));
        assert!(m.is_launcher_cmdline(b"lutris\0lutris:rungameid/5\0"));
        assert!(m.is_launcher_cmdline(b"/usr/bin/python3\0/app/bin/lutris\0")); // Flatpak
        // the per-game wrapper is not the launcher, nor is a mention further down argv
        assert!(!m.is_launcher_cmdline(b"/usr/bin/python3\0/usr/share/lutris/bin/lutris-wrapper\0"));
        assert!(!m.is_launcher_cmdline(b"/usr/bin/vim\0notes.txt\0/usr/bin/lutris\0"));

        let heroic = GameMarker::new(&["heroic", "heroic-games-launcher/app.asar"], vec![]);
        assert!(heroic.is_launcher_cmdline(b"electron43\0/usr/lib/heroic-games-launcher/app.asar\0")); // Arch
        assert!(heroic.is_launcher_cmdline(b"/opt/Heroic/heroic\0--no-gui\0")); // deb/rpm
        assert!(heroic.is_launcher_cmdline(b"/app/bin/heroic/heroic\0")); // Flatpak
        // Electron helpers of the same install are not the main process
        assert!(!heroic.is_launcher_cmdline(b"electron43\0--type=zygote\0"));
        assert!(!heroic.is_launcher_cmdline(b"/usr/bin/heroic-helper\0"));
    }

    /// umu gives a Windows game a session of its own: a signal to the launched group misses it.
    #[test]
    fn a_game_in_a_session_of_its_own_ends_with_its_launcher() {
        use std::os::unix::process::CommandExt;
        let _serial = crate::sync::lock_or_recover(&TEST_REGISTRIES, "watchdog.TEST_REGISTRIES");
        let mut app = std::process::Command::new("sh")
            .args(["-c", "setsid -w sleep 30 & sleep 30; sleep 30"])
            .process_group(0).spawn().expect("spawn sh");
        let group = app.id();
        assert!(wait_for(|| super::outside_the_group(group).len() == 1), "the sleep in its own session");
        let game = super::outside_the_group(group)[0];
        super::track_group_for_test(group);
        assert!(super::end_game_group(group));
        assert!(wait_for(|| app.try_wait().ok().flatten().is_some()), "the launcher survived");
        assert!(wait_for(|| super::proc_start_time(game.0) != Some(game.1)), "its game survived");
        super::forget_group_for_test(group);
    }

    /// Two games of an open Lutris, the second has ended, and the first is paused behind Home by
    /// itself. Closing Lutris closes it too: a stopped game would not hear that, and the signal to
    /// Lutris does not reach a game with a session of its own.
    #[test]
    fn a_game_paused_by_itself_ends_with_its_launcher() {
        use std::os::unix::process::CommandExt;
        let _serial = crate::sync::lock_or_recover(&TEST_REGISTRIES, "watchdog.TEST_REGISTRIES");
        let name = format!("paused-{}", std::process::id());
        let mut app = std::process::Command::new("sh")
            .args(["-c", "LUTRIS_GAME_UUID=x GAME_NAME=$0 setsid -w sleep 30 & sleep 30; sleep 30", &name])
            .process_group(0).spawn().expect("spawn sh");
        let group = app.id();
        // Between `setsid` and `sleep` the process is there without its environment for a moment.
        let runs = |p: u32| std::fs::read(format!("/proc/{p}/cmdline")).is_ok_and(|c| c.starts_with(b"sleep"));
        let own_session = || super::launcher_games(group).into_iter().find(|&(p, _)| crate::switcher::pgid_of(p) == p && runs(p));
        assert!(wait_for(|| own_session().is_some()), "the game never started");
        let game = own_session().unwrap();
        super::track_group_for_test(group);
        HANDOFF.lock().unwrap().push((name.clone(), lutris_marker(&name)));
        let stopped = || std::fs::read_to_string(format!("/proc/{}/stat", game.0)).is_ok_and(|s| s.contains(") T "));

        assert_eq!(super::pause_handed_off_game(game.0), Some(game.0));
        assert!(wait_for(stopped), "control: it is paused");
        assert!(super::close_app(group));
        assert!(wait_for(|| !stopped()), "it is still paused and hears nothing");
        assert!(wait_for(|| super::proc_start_time(game.0) != Some(game.1)), "it was woken and left running");

        HANDOFF.lock().unwrap().retain(|(k, _)| *k != name);
        signal_pid_verified(game.0, game.1, libc::SIGKILL);
        assert!(wait_for(|| app.try_wait().ok().flatten().is_some()), "the launcher survived");
        super::forget_group_for_test(group);
    }

    /// An app that does not listen: the first Close leaves it (it may be saving), a second one a
    /// while later ends it, and with it a game that has a session of its own.
    #[test]
    fn the_second_close_ends_what_ignored_the_first() {
        use std::os::unix::process::CommandExt;
        let _serial = crate::sync::lock_or_recover(&TEST_REGISTRIES, "watchdog.TEST_REGISTRIES");
        let mut app = std::process::Command::new("sh")
            .args(["-c", "trap '' TERM; setsid -w sleep 30 & sleep 30; sleep 30"])
            .process_group(0).spawn().expect("spawn sh");
        let group = app.id();
        assert!(wait_for(|| super::outside_the_group(group).len() == 1), "the sleep in its own session");
        let game = super::outside_the_group(group)[0];
        super::track_group_for_test(group);

        assert!(super::close_app(group));
        assert!(super::close_app(group), "a quick second press");
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(app.try_wait().unwrap().is_none(), "it had no time yet");

        let told_ago = |ago| {
            let mut told = super::TOLD.lock().unwrap();
            told.iter_mut().filter(|((pid, _), _)| crate::switcher::pgid_of(*pid) == group).for_each(|t| t.1 = std::time::Instant::now() - ago);
        };
        told_ago(super::SECOND_CLOSE_WITHIN);
        assert!(super::close_app(group), "it was used again since");
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(app.try_wait().unwrap().is_none(), "it is asked again, not killed");

        told_ago(super::CLOSE_GRACE * 2);
        assert!(super::close_app(group));
        assert!(wait_for(|| app.try_wait().ok().flatten().is_some()), "the app survived");
        assert!(wait_for(|| super::proc_start_time(game.0) != Some(game.1)), "its game survived");
        super::forget_group_for_test(group);
    }

    /// Between the Close and its end, a game that saves is not to come back in front, and its tile
    /// waits for it. One that does not listen can be shown again after a while.
    #[test]
    fn a_closed_app_is_on_its_way_out_until_it_is_gone() {
        use std::os::unix::process::CommandExt;
        let _serial = crate::sync::lock_or_recover(&TEST_REGISTRIES, "watchdog.TEST_REGISTRIES");
        let run = |script: &str| std::process::Command::new("sh").args(["-c", script]).process_group(0).spawn().expect("spawn sh");
        let mut saving = run("trap 'sleep .5; exit' TERM; echo; sleep 30 & wait");
        let mut deaf = run("trap '' TERM; sleep 30 & sleep 30; :");
        let (s, d) = (saving.id(), deaf.id());
        assert!(wait_for(|| crate::switcher::group_members(s).len() == 2 && crate::switcher::group_members(d).len() == 3));
        for g in [s, d] {
            super::track_group_for_test(g);
            assert!(!super::group_is_closing(g), "nobody closed it");
            assert!(super::close_app(g));
            assert!(super::group_is_closing(g));
        }
        let start = std::time::Instant::now();
        let reaper = std::thread::spawn(move || saving.wait());
        super::wait_while_closing(|| super::group_is_closing(s));
        assert!((300..3000).contains(&start.elapsed().as_millis()), "waited {:?}", start.elapsed());
        assert_eq!(proc_start_time(s), None, "it has gone");
        reaper.join().unwrap().unwrap();

        super::TOLD.lock().unwrap().iter_mut().filter(|((pid, _), _)| crate::switcher::pgid_of(*pid) == d)
            .for_each(|t| t.1 = std::time::Instant::now() - super::CLOSING_FOR);
        assert!(!super::group_is_closing(d), "it did not listen: it can be shown again");
        unsafe { libc::kill(-(d as i32), libc::SIGKILL) };
        let _ = deaf.wait();
        for g in [s, d] { super::forget_group_for_test(g); }
    }

    /// Close a game, and go Home from something else while it saves: it is not paused until it had
    /// its time. One that did not listen is.
    #[test]
    fn a_game_that_saves_after_a_close_is_not_paused() {
        use std::os::unix::process::CommandExt;
        let _serial = crate::sync::lock_or_recover(&TEST_REGISTRIES, "watchdog.TEST_REGISTRIES");
        let run = |script: &str| std::process::Command::new("sh").args(["-c", script]).process_group(0).spawn().expect("spawn sh");
        let mut saving = run("trap 'sleep 2; exit' TERM; echo; sleep 30 & wait");
        let mut deaf = run("trap '' TERM; sleep 30 & sleep 30; :");
        let (s, d) = (saving.id(), deaf.id());
        assert!(wait_for(|| crate::switcher::group_members(s).len() == 2 && crate::switcher::group_members(d).len() == 3));
        let stopped = |pid: u32| std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| s.contains(") T "));
        for g in [s, d] {
            super::track_group_for_test(g);
            assert!(super::close_app(g));
            super::pause_group(g);
        }
        let saved = (0..400).any(|_| {
            std::thread::sleep(std::time::Duration::from_millis(10));
            assert!(!stopped(s) && !stopped(d), "paused while it saves");
            saving.try_wait().unwrap().is_some()
        });
        assert!(saved, "it did not finish");

        super::TOLD.lock().unwrap().iter_mut().filter(|((pid, _), _)| crate::switcher::pgid_of(*pid) == d)
            .for_each(|t| t.1 = std::time::Instant::now() - super::CLOSING_FOR);
        assert!(wait_for(|| stopped(d)), "it did not listen and is behind Home: paused");
        crate::pause::resume(d);
        unsafe { libc::kill(-(d as i32), libc::SIGKILL) };
        let _ = deaf.wait();
        for g in [s, d] { super::forget_group_for_test(g); }
    }

    /// The end of the session waits for an app that saves, also when its first process is gone at
    /// once, and not for ever for one that does not listen. A Close from before does not count.
    #[test]
    fn the_end_of_the_session_waits_for_what_is_closing() {
        use std::os::unix::process::CommandExt;
        let _serial = crate::sync::lock_or_recover(&TEST_REGISTRIES, "watchdog.TEST_REGISTRIES");
        let run = |script: &str, wait: u64| {
            let mut app = std::process::Command::new("sh").args(["-c", script]).process_group(0).spawn().expect("spawn sh");
            let group = app.id();
            assert!(wait_for(|| crate::switcher::group_members(group).len() == 3), "all of it runs");
            super::track_group_for_test(group);
            let long_ago = std::time::Instant::now() - super::CLOSE_GRACE * 2;
            super::TOLD.lock().unwrap().push(((group, proc_start_time(group).unwrap()), long_ago));
            // As `watch_child` does.
            let reaper = std::thread::spawn(move || { let _ = app.wait(); super::forget_group_for_test(group); });
            let start = std::time::Instant::now();
            super::close_and_wait(Vec::new(), std::time::Duration::from_millis(wait), |_| {});
            let left = crate::switcher::group_members(group).len();
            unsafe { libc::kill(-(group as i32), libc::SIGKILL) };
            reaper.join().unwrap();
            (start.elapsed().as_millis(), left)
        };
        let (ms, left) = run("sh -c 'trap \"sleep .5; exit\" TERM; sleep 30 & wait' & exec sleep 30", 3000);
        assert!((400..2500).contains(&ms) && left == 0, "it could not save: {ms} ms, {left} left");
        let (ms, left) = run("trap '' TERM; sleep 30 & sleep 30; :", 600);
        assert!((600..2000).contains(&ms) && left == 3, "deaf: {ms} ms, {left} left");
    }

    /// A game that never stops writing, on a real disk: memory is not counted as written.
    #[test]
    fn the_end_of_the_session_asks_while_a_game_saves_and_does_not_have_to_wait() {
        use std::os::unix::process::CommandExt;
        let _serial = crate::sync::lock_or_recover(&TEST_REGISTRIES, "watchdog.TEST_REGISTRIES");
        let file = std::env::current_exe().unwrap().with_extension("save");
        let mut app = std::process::Command::new("sh")
            .args(["-c", "trap '' TERM; while :; do head -c 1000000 /dev/zero > \"$0\"; sleep .1; done"]).arg(&file)
            .process_group(0).spawn().expect("spawn sh");
        super::track_group_for_test(app.id());
        let told = std::cell::RefCell::new(Vec::new());
        let start = std::time::Instant::now();
        super::close_and_wait(Vec::new(), std::time::Duration::from_millis(2500), |names| {
            told.borrow_mut().push((start.elapsed().as_millis(), names));
            std::thread::spawn(|| { std::thread::sleep(std::time::Duration::from_millis(700)); super::stop_waiting(); });
        });
        let ms = start.elapsed().as_millis();
        unsafe { libc::kill(-(app.id() as i32), libc::SIGKILL) };
        let _ = app.wait();
        super::forget_group_for_test(app.id());
        let _ = std::fs::remove_file(&file);
        let told = told.into_inner();
        assert!(told.len() == 1 && told[0].0 >= 2500 && told[0].1 == ["test"], "{told:?}");
        assert!((3200..5000).contains(&ms), "{ms} ms");
    }

    /// The game of a Lutris that is open as an app: found by the marker, in that group only.
    #[test]
    fn the_game_of_an_open_launcher_is_found_in_its_group() {
        use std::os::unix::process::CommandExt;
        let spawn = |marked: bool| {
            let mut c = std::process::Command::new("sh");
            c.args(["-c", "sleep 30; :"]).process_group(0);
            if marked { c.env("LUTRIS_GAME_UUID", "test-uuid"); }
            c.spawn().expect("spawn sh")
        };
        let (mut launcher, mut other) = (spawn(true), spawn(true));
        let mut plain = spawn(false);
        assert!(wait_for(|| super::launcher_games(launcher.id()).len() == 2), "sh and its sleep");
        assert!(super::launcher_games(launcher.id()).iter().all(|&(p, _)| crate::switcher::pgid_of(p) == launcher.id()));
        assert!(super::launcher_games(plain.id()).is_empty());
        for c in [&mut launcher, &mut other, &mut plain] {
            unsafe { libc::kill(-(c.id() as i32), libc::SIGKILL) };
            let _ = c.wait();
        }
    }

    /// A handed-off Lutris game is not our child; close-all must still end it, by marker, and
    /// only the marked processes. Stand-in: `sh` carrying the marker env with a forked child
    /// (inheriting it, as wine does), next to an unmarked `sleep` that must survive.
    #[test]
    fn close_handoff_games_terminates_only_marked_processes() {
        let _serial = crate::sync::lock_or_recover(&TEST_REGISTRIES, "watchdog.TEST_REGISTRIES");
        let name = format!("omnideck-test-game-{}", std::process::id());
        let marker = lutris_marker(&name);
        let mut game = std::process::Command::new("sh")
            .args(["-c", "sleep 30; sleep 30"])
            .env("LUTRIS_GAME_UUID", "test-uuid")
            .env("GAME_NAME", &name)
            .stdin(std::process::Stdio::null())
            .spawn()
            .expect("spawn marked sh");
        let mut bystander = std::process::Command::new("sleep").arg("30").spawn().expect("spawn sleep");
        assert!(wait_for(|| marker_processes(&marker).len() >= 2), "marked sh + child not found");
        assert!(!marker_processes(&marker).iter().any(|&(p, _)| p == bystander.id()));

        assert!(!close_handoff_games(), "nothing is followed yet: close must not touch it");
        crate::sync::lock_or_recover(&HANDOFF, "watchdog.HANDOFF").push(("t#1".into(), marker.clone()));
        assert!(close_handoff_games(), "no signal landed on the followed game");
        assert!(wait_for(|| game.try_wait().ok().flatten().is_some()), "marked sh survived SIGTERM");
        assert!(wait_for(|| marker_processes(&marker).is_empty()), "marked child survived");
        assert!(bystander.try_wait().unwrap().is_none(), "an unmarked process was signalled");
        crate::sync::lock_or_recover(&HANDOFF, "watchdog.HANDOFF").retain(|(k, _)| k != "t#1");
        let _ = bystander.kill();
        let _ = bystander.wait();
    }
}
