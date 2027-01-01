// OmniDeck — a game is paused while Home is in front of it.
//
// PS brings up Home over a running game. The game would go on behind it: it plays on without you,
// is heard, and reads the controller you are using on Home. So all its processes are stopped
// (SIGSTOP), and go on (SIGCONT) right before its window comes back.
//
// This is not the switcher's freezer (`STOPPED`), which works on whole process groups and leaves
// whatever is audible running: right for a music player, wrong for a game, which always makes a
// sound. A game is also rarely one group: Steam, umu and Wine give its parts groups of their own.
use std::sync::Mutex;
use std::time::Duration;

/// A process: its pid and kernel start time, so that a recycled pid is never signalled.
pub(crate) type Proc = (u32, u64);

struct Game {
    /// A pid that stands for the game: Steam's launch wrapper, the launched group, or the process
    /// that has the window.
    key: u32,
    /// Which call this entry is from.
    ticket: u64,
    /// What was stopped. Empty while the pause is still to come.
    stopped: Vec<Proc>,
}

static GAMES: Mutex<Vec<Game>> = Mutex::new(Vec::new());

fn games() -> std::sync::MutexGuard<'static, Vec<Game>> {
    crate::sync::lock_or_recover(&GAMES, "pause.GAMES")
}

/// The game gets this long to hear that it is not in front any more: it lets go of mouse and
/// keyboard (a stopped one would keep them from everybody else), and many save or open their own
/// pause menu. And a quick look at Home and back does not stop it at all.
const PAUSE_AFTER: Duration = Duration::from_secs(1);

/// How often a paused game is looked at, see `watch`.
const LOOK_EVERY: Duration = Duration::from_millis(500);

/// Home is in front of the game `key` now: stop everything `procs` finds, in a moment. Nothing
/// happens if it is paused already, or comes back before that. One that is quitting, or was just told
/// to close, gets to finish.
pub(crate) fn pause_soon(key: u32, procs: impl Fn() -> Vec<Proc> + Send + 'static) {
    let _ = start(key, PAUSE_AFTER, LOOK_EVERY, procs, crate::switcher::pid_in_front, crate::switcher::windows_left);
}

fn start(
    key: u32,
    after: Duration,
    every: Duration,
    procs: impl Fn() -> Vec<Proc> + Send + 'static,
    pid_in_front: impl Fn() -> Option<u32> + Send + 'static,
    windows_left: impl Fn(&[Proc], &[u32]) -> Vec<u32> + Send + 'static,
) -> Option<std::thread::JoinHandle<()>> {
    static TICKET: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let ticket = TICKET.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let mut list = games();
    if list.iter().any(|g| g.key == key) {
        return None;
    }
    list.push(Game { key, ticket, stopped: Vec::new() });
    Some(std::thread::spawn(move || {
        let had = windows_left(&procs(), &[]);
        std::thread::sleep(after);
        loop {
            // Its windows are gone and it still runs: it is quitting, and saves perhaps. Stopped now,
            // it would stay like that, with nothing left to come back to. A minimised window is
            // still there. Look again until it has ended, or has a window after all.
            let found = procs();
            let quitting = !had.is_empty() && !found.is_empty() && windows_left(&found, &had).is_empty();
            // It was told to close and has its window still: it saves now, and what is left of it
            // after `CLOSE_GRACE` is ended. Stopped, it would lose that time and the save.
            let quitting = quitting || crate::watchdog::is_closing(&found) || crate::watchdog::group_is_closing(key);
            // Held while stopping, so a `resume` comes before all of it or after all of it.
            let mut list = games();
            let Some(at) = list.iter().position(|g| g.ticket == ticket) else { return };
            if quitting {
                drop(list);
                std::thread::sleep(every);
                continue;
            }
            let stopped = stop_all(&procs);
            if stopped.is_empty() {
                list.remove(at);
                return;
            }
            tracing::info!("pause: stopped game {key} ({} processes)", stopped.len());
            list[at].stopped = stopped;
            break;
        }
        watch(ticket, every, pid_in_front);
    }))
}

/// Stop everything `procs` finds. What a process starts before its own turn comes is found by
/// looking again.
fn stop_all(procs: &impl Fn() -> Vec<Proc>) -> Vec<Proc> {
    let mut stopped: Vec<Proc> = Vec::new();
    for _ in 0..5 {
        let new: Vec<Proc> = procs().into_iter().filter(|p| !stopped.contains(p)).collect();
        if new.is_empty() {
            break;
        }
        stopped.extend(new.into_iter().filter(|&(pid, st)| crate::watchdog::signal_pid_verified(pid, st, libc::SIGSTOP)));
    }
    stopped
}

/// While it is paused: a game that is in front after all (Home's window went away) must go on, a
/// standing picture that takes no input is a dead end. And one that has been killed is forgotten.
fn watch(ticket: u64, every: Duration, pid_in_front: impl Fn() -> Option<u32>) {
    loop {
        std::thread::sleep(every);
        let front = pid_in_front();
        let mut list = games();
        let Some(at) = list.iter().position(|g| g.ticket == ticket) else { return };
        let game = &list[at];
        let in_front = front.is_some_and(|pid| game.stopped.iter().any(|&(p, _)| p == pid));
        let gone = game.stopped.iter().all(|&(pid, st)| crate::watchdog::proc_start_time(pid) != Some(st));
        if in_front || gone {
            let game = list.remove(at);
            go_on(&game);
            return;
        }
    }
}

fn go_on(game: &Game) {
    // The last one first: that is mostly a child before its parent, which then finds it running.
    let running = game.stopped.iter().rev()
        .filter(|&&(pid, st)| crate::watchdog::signal_pid_verified(pid, st, libc::SIGCONT)).count();
    if running > 0 {
        tracing::info!("pause: game {} goes on ({running} processes)", game.key);
    }
}

/// True if there was one to resume.
fn resume_if(mut wanted: impl FnMut(&Game) -> bool) -> bool {
    let mut list = games();
    let before = list.len();
    list.retain(|game| {
        let resume = wanted(game);
        if resume {
            go_on(game);
        }
        !resume
    });
    list.len() < before
}

/// The game `key` is about to come back, or to be closed: let it run, or never stop it. True if
/// it was paused, or about to be.
pub(crate) fn resume(key: u32) -> bool {
    resume_if(|game| game.key == key)
}

/// Let every game run that one of `procs` belongs to: a stopped process does not act on SIGTERM.
pub(crate) fn resume_any_of(procs: &[Proc]) {
    resume_if(|game| procs.iter().any(|p| p.0 == game.key || game.stopped.contains(p)));
}

/// OmniDeck is ending: nothing may stay stopped without it.
pub(crate) fn resume_all() {
    resume_if(|_| true);
}

/// Close-all, for games nothing else knows any more (their first process was killed while they
/// were paused): `known` says which ones have an owner. True if something was ended.
pub(crate) fn end_orphans(known: impl Fn(u32) -> bool) -> bool {
    let mut any = false;
    resume_if(|game| {
        let orphan = !game.stopped.is_empty() && !known(game.key);
        if orphan {
            // Stays pending until the SIGCONT that follows.
            for &(pid, st) in &game.stopped {
                any |= crate::watchdog::signal_pid_verified(pid, st, libc::SIGTERM);
            }
        }
        orphan
    });
    any
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watchdog::proc_start_time;
    use std::process::{Child, Command};

    /// Another test's close-all ends the paused games it does not know: these here.
    fn alone() -> std::sync::MutexGuard<'static, ()> {
        crate::sync::lock_or_recover(&crate::watchdog::TEST_REGISTRIES, "watchdog.TEST_REGISTRIES")
    }

    const SOON: Duration = Duration::from_millis(20);

    fn no_windows(_: &[Proc], _: &[u32]) -> Vec<u32> {
        Vec::new()
    }

    /// A stand-in for a game. The caller kills it.
    fn game(script: &str) -> Child {
        Command::new("sh").args(["-c", script]).spawn().expect("spawn sh")
    }
    fn this(child: &Child) -> Proc {
        (child.id(), proc_start_time(child.id()).expect("it runs"))
    }
    fn state(pid: u32) -> Option<char> {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?.rsplit_once(')')?.1.trim_start().chars().next()
    }
    fn wait_for(cond: impl Fn() -> bool) -> bool {
        (0..300).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            cond()
        })
    }
    fn end(mut child: Child) {
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn a_game_stops_after_a_moment_and_goes_on_when_it_comes_back() {
        let _alone = alone();
        let child = game("sleep 30; :");
        let proc = this(&child);
        start(proc.0, SOON, SOON, move || vec![proc], || None, no_windows);
        assert!(wait_for(|| state(proc.0) == Some('T')));
        assert!(start(proc.0, SOON, SOON, move || vec![proc], || None, no_windows).is_none(), "paused already");
        resume(proc.0);
        assert!(wait_for(|| state(proc.0) != Some('T')));
        end(child);
    }

    #[test]
    fn a_quick_look_at_home_does_not_stop_it() {
        let _alone = alone();
        let child = game("sleep 30; :");
        let proc = this(&child);
        let pause = start(proc.0, Duration::from_millis(150), SOON, move || vec![proc], || None, no_windows).unwrap();
        resume(proc.0);
        pause.join().unwrap(); // ends by itself, without having stopped anything
        assert_ne!(state(proc.0), Some('T'));
        end(child);
    }

    #[test]
    fn what_it_starts_meanwhile_is_stopped_too() {
        let _alone = alone();
        let children = [game("sleep 30; :"), game("sleep 30; :"), game("sleep 30; :")];
        let procs: Vec<Proc> = children.iter().map(this).collect();
        let (found, looks) = (procs.clone(), std::sync::atomic::AtomicUsize::new(0));
        // Two looks for its windows, then one more on every look while stopping.
        let find = move || found[..looks.fetch_add(1, std::sync::atomic::Ordering::SeqCst).saturating_sub(1).clamp(1, 3)].to_vec();
        start(procs[0].0, SOON, SOON, find, || None, no_windows);
        assert!(wait_for(|| procs.iter().all(|p| state(p.0) == Some('T'))));
        resume_any_of(&procs[2..]); // any of its processes stands for it
        assert!(wait_for(|| procs.iter().all(|p| state(p.0) != Some('T'))));
        children.into_iter().for_each(end);
    }

    #[test]
    fn a_paused_game_that_is_in_front_goes_on() {
        let _alone = alone();
        let child = game("sleep 30; :");
        let proc = this(&child);
        let front = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let pid = front.clone();
        let pause = start(proc.0, SOON, SOON, move || vec![proc], move || Some(pid.load(std::sync::atomic::Ordering::SeqCst)), no_windows).unwrap();
        assert!(wait_for(|| state(proc.0) == Some('T')));
        std::thread::sleep(SOON * 4);
        assert_eq!(state(proc.0), Some('T'), "Home is in front");
        front.store(proc.0, std::sync::atomic::Ordering::SeqCst);
        pause.join().unwrap();
        assert!(wait_for(|| state(proc.0) != Some('T')));
        end(child);
    }

    #[test]
    fn a_killed_game_is_forgotten() {
        let _alone = alone();
        let child = game("sleep 30; :");
        let proc = this(&child);
        let pause = start(proc.0, SOON, SOON, move || vec![proc], || None, no_windows).unwrap();
        assert!(wait_for(|| state(proc.0) == Some('T')));
        end(child);
        pause.join().unwrap();
        assert!(!games().iter().any(|g| g.key == proc.0));
    }

    #[test]
    fn a_game_that_is_quitting_is_left_to_finish() {
        let _alone = alone();
        let child = game("sleep 30; :");
        let proc = this(&child);
        let runs = move || if proc_start_time(proc.0) == Some(proc.1) { vec![proc] } else { Vec::new() };
        // A window at first, and none that is left later.
        let windows = |_: &[Proc], known: &[u32]| if known.is_empty() { vec![7] } else { Vec::new() };
        let pause = start(proc.0, SOON, SOON, runs, || None, windows).unwrap();
        std::thread::sleep(SOON * 8);
        assert_ne!(state(proc.0), Some('T'));
        end(child);
        pause.join().unwrap(); // forgotten once it has ended
        assert!(!games().iter().any(|g| g.key == proc.0));
    }

    #[test]
    fn a_game_between_two_windows_is_paused_when_it_has_the_next() {
        let _alone = alone();
        let child = game("sleep 30; :");
        let proc = this(&child);
        let open = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let next = open.clone();
        start(proc.0, SOON, SOON, move || vec![proc], || None, move |_, known| match known {
            [] => vec![7],
            _ if next.load(std::sync::atomic::Ordering::SeqCst) => vec![8],
            _ => Vec::new(),
        });
        std::thread::sleep(SOON * 8);
        assert_ne!(state(proc.0), Some('T'));
        open.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(wait_for(|| state(proc.0) == Some('T')));
        resume(proc.0);
        end(child);
    }

    #[test]
    fn close_all_ends_only_what_nobody_knows() {
        let _alone = alone();
        let (known, orphan) = (game("exec sleep 30"), game("exec sleep 30"));
        let (k, o) = (this(&known), this(&orphan));
        for p in [k, o] {
            start(p.0, SOON, SOON, move || vec![p], || None, no_windows);
        }
        assert!(wait_for(|| [k, o].iter().all(|p| state(p.0) == Some('T'))));
        // Other tests' games are not ours to end.
        assert!(end_orphans(|key| key != o.0));
        assert!(wait_for(|| matches!(state(o.0), None | Some('Z'))));
        assert_eq!(state(k.0), Some('T'));
        resume(k.0);
        end(known);
        end(orphan);
    }
}
