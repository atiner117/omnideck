// OmniDeck — tiny child-process helpers shared by modules that shell out.
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc::{channel, Sender};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

type SpawnJob = (Command, Sender<std::io::Result<Child>>);

/// Start a program the user launched, from a thread that lives as long as OmniDeck.
///
/// Linux sends a child its parent-death signal (`PR_SET_PDEATHSIG`) when the THREAD that
/// started it ends, not only the process. gamescope's `gamescopereaper` asks for that signal,
/// and so does `bwrap --die-with-parent`. The blocking pool ends a thread after ten idle
/// seconds, so a game started from there was killed about nine seconds into its run.
/// Only the spawn itself happens here; the work around it stays on the caller's thread.
pub fn spawn_lasting(cmd: Command) -> std::io::Result<Child> {
    static SPAWNER: LazyLock<Sender<SpawnJob>> = LazyLock::new(|| {
        let (tx, rx) = channel::<SpawnJob>();
        std::thread::spawn(move || {
            for (mut cmd, reply) in rx {
                let _ = reply.send(cmd.spawn().inspect(|child| give_way(child.id())));
            }
        });
        tx
    });
    let (reply, child) = channel();
    let gone = || std::io::Error::other("the launch thread has ended");
    SPAWNER.send((cmd, reply)).map_err(|_| gone())?;
    child.recv().map_err(|_| gone())?
}

/// When memory runs out, the kernel ends the process with the highest score: its size, plus its
/// `oom_score_adj`. Everything in the session starts with the same one, so once the big app was gone
/// the next could be Xwayland, and then all of it ends: the menu and every other app. What the user
/// starts goes first. Its children inherit it, Steam's games too. Chromium's pages have 300 by
/// themselves, so a page still goes before its browser.
pub fn give_way(pid: u32) {
    const SOONER: i32 = 200;
    let own = read_proc(std::process::id(), "oom_score_adj").and_then(|s| s.trim().parse::<i32>().ok()).unwrap_or(0);
    if let Err(e) = std::fs::write(format!("/proc/{pid}/oom_score_adj"), (own + SOONER).min(1000).to_string()) {
        tracing::debug!("launch: {pid} keeps its place when memory runs out: {e}"); // it may have ended already
    }
}

/// `Command::output()` with a deadline: spawn, drain stdout on a reader thread, poll
/// `try_wait`, and KILL the command when the deadline passes (returning None). Plain
/// `.output()` waits forever, and the callers here sit on paths that must not hang — the
/// deck-open freeze policy (pactl against a wedged PipeWire) and the first-play mpv
/// capability probe (stalled NFS binary). The reader thread drains concurrently so a chatty
/// child (pactl with dozens of sink-inputs) can't block on a full pipe and eat the deadline.
///
/// The command gets a process group of its own, because it can be a wrapper script: what that
/// started holds the pipe open and has to go too.
pub fn output_with_timeout(mut cmd: Command, timeout: Duration) -> Option<Output> {
    let deadline = Instant::now() + timeout;
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).process_group(0);
    let mut child = cmd.spawn().ok()?;
    // stdout is always Some here: we set Stdio::piped() above.
    let mut stdout = child.stdout.take()?;
    let (done, output) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        let _ = done.send(buf);
    });
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(25)),
            _ => break None,
        }
    };
    // It has ended: what it wrote is here in a moment, also when that was the last moment.
    let left = deadline.saturating_duration_since(Instant::now()).max(Duration::from_millis(100));
    let stdout = status.and_then(|_| output.recv_timeout(left).ok());
    if stdout.is_none() {
        // SAFETY: plain syscall on the group created above.
        unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
        let _ = child.wait(); // reap — no zombie
    }
    Some(Output { status: status?, stdout: stdout?, stderr: Vec::new() })
}

/// Start a command nobody waits for, and reap it when it ends: a dropped `Child` stays a zombie
/// for as long as OmniDeck runs. Returns its pid.
pub fn spawn_and_forget(cmd: Command) -> std::io::Result<u32> {
    let mut child = spawn_lasting(cmd)?;
    let pid = child.id();
    std::thread::spawn(move || child.wait());
    Ok(pid)
}

/// The text of `/proc/<pid>/<file>`. The kernel cuts a process name after 15 bytes, also in the
/// middle of a letter, so this is not always UTF-8 ("Космонавты").
pub fn read_proc(pid: u32, file: &str) -> Option<String> {
    let raw = std::fs::read(format!("/proc/{pid}/{file}")).ok()?;
    Some(String::from_utf8_lossy(&raw).into_owned())
}

/// The arguments in a `/proc/<pid>/cmdline`. They are separated by NUL bytes, but Chromium
/// (seen with Brave 2026-12) rewrites its own as ONE string with spaces; that is split at the
/// spaces, which is enough to find a flag or an address in it.
pub(crate) fn cmdline_args(cmdline: &[u8]) -> impl Iterator<Item = &[u8]> {
    let cmdline = cmdline.strip_suffix(b"\0").unwrap_or(cmdline);
    let separator = if cmdline.contains(&0) { 0 } else { b' ' };
    cmdline.split(move |b| *b == separator)
}

/// Run `work` until it ends by itself: after a panic it starts again, a second later. For what
/// nothing else can replace while it is gone (the controller).
pub fn keep_running(what: &str, mut work: impl FnMut()) {
    while std::panic::catch_unwind(std::panic::AssertUnwindSafe(&mut work)).is_err() {
        tracing::error!("{what}: stopped by the panic above; starting again");
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// The process of the app behind `pid`, a program on the session bus. A Flatpak app speaks there
/// through a proxy that Flatpak starts beside it: in a process group of its own, no child of the
/// app, and still running while the app is frozen. Any other program is its own.
pub(crate) fn behind_proxy(pid: u32) -> u32 {
    let info = std::fs::read_to_string(format!("/proc/{pid}/root/.flatpak-info")).ok();
    let runtime = std::env::var_os("XDG_RUNTIME_DIR");
    info.zip(runtime).and_then(|(info, dir)| flatpak_app(&info, dir.as_ref())).unwrap_or(pid)
}

/// Flatpak notes the pid of every running instance in the runtime folder. The number of the
/// instance comes from inside the sandbox, so nothing but a number is taken.
fn flatpak_app(info: &str, runtime: &std::path::Path) -> Option<u32> {
    let instance = info.lines().find_map(|l| l.strip_prefix("instance-id="))?;
    if instance.is_empty() || !instance.bytes().all(|b| b.is_ascii_digit()) { return None; }
    std::fs::read_to_string(runtime.join(".flatpak").join(instance).join("pid")).ok()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::{output_with_timeout, spawn_and_forget, spawn_lasting};
    use std::os::unix::process::CommandExt as _;
    use std::process::{Child, Command};
    use std::time::{Duration, Instant};

    /// Alive, or a zombie nobody has waited for.
    fn exists(pid: &str) -> bool {
        std::path::Path::new("/proc").join(pid).exists()
    }

    fn gone_within(pid: &str, limit: Duration) -> bool {
        let start = Instant::now();
        while exists(pid) && start.elapsed() < limit {
            std::thread::sleep(Duration::from_millis(10));
        }
        !exists(pid)
    }

    #[test]
    fn a_flatpak_player_is_found_behind_its_proxy() {
        let dir = std::env::temp_dir().join(format!("omnideck-flatpak-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(".flatpak/4711")).unwrap();
        std::fs::write(dir.join(".flatpak/4711/pid"), "8909").unwrap();
        std::fs::write(dir.join("pid"), "1").unwrap();
        let app = |id: &str| super::flatpak_app(&format!("[Application]\nname=org.a.App\n\n[Instance]\ninstance-id={id}\n"), &dir);
        assert_eq!(app("4711"), Some(8909));
        assert_eq!(app("4712"), None); // has ended
        assert_eq!(app(".."), None); // not a number
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(super::behind_proxy(std::process::id()), std::process::id()); // not a Flatpak
    }

    /// A wrapper script (a custom `mpv` on PATH) whose own child hangs: a 300 ms limit took as
    /// long as that child, whether the script waited for it or had ended.
    #[test]
    fn a_hanging_child_of_a_wrapper_does_not_outlast_the_deadline() {
        let file = std::env::temp_dir().join(format!("omnideck-proc-{}", std::process::id()));
        for end in ["wait", "exit 0"] {
            let mut wrapper = Command::new("sh");
            wrapper.args(["-c", &format!("sleep 20 & echo $! > \"$0\"; {end}")]).arg(&file);
            let start = Instant::now();
            assert!(output_with_timeout(wrapper, Duration::from_millis(300)).is_none(), "{end}");
            assert!(start.elapsed() < Duration::from_secs(5), "{end}: {:?}", start.elapsed());
            let pid = std::fs::read_to_string(&file).unwrap();
            assert!(gone_within(pid.trim(), Duration::from_secs(5)), "{end}: the child still runs");
        }
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn a_forgotten_command_leaves_no_zombie() {
        let pid = spawn_and_forget(Command::new("true")).unwrap().to_string();
        assert!(gone_within(&pid, Duration::from_secs(5)));
    }

    /// Starts a child that asks for a parent-death signal, from a thread that ends right after.
    fn started_by_a_thread_that_ends(spawn: fn(Command) -> std::io::Result<Child>) -> Child {
        use std::os::unix::process::CommandExt;
        let mut cmd = Command::new("sleep");
        cmd.arg("30");
        // SAFETY: prctl is async-signal-safe and touches only the new child.
        unsafe {
            cmd.pre_exec(|| match libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            });
        }
        std::thread::spawn(move || spawn(cmd)).join().unwrap().expect("sleep starts")
    }

    #[test]
    fn a_launched_program_outlives_the_thread_that_asked_for_it() {
        // The trap itself: a plain spawn dies with its thread.
        let mut plain = started_by_a_thread_that_ends(|mut c| c.spawn());
        assert!(!plain.wait().unwrap().success());

        let mut lasting = started_by_a_thread_that_ends(spawn_lasting);
        std::thread::sleep(Duration::from_millis(300));
        let alive = lasting.try_wait().unwrap().is_none();
        let _ = lasting.kill();
        let _ = lasting.wait();
        assert!(alive, "killed when the calling thread ended");
    }

    #[test]
    fn when_memory_runs_out_an_app_goes_before_omnideck() {
        let score = |pid: u32| super::read_proc(pid, "oom_score_adj").unwrap().trim().parse::<i32>().unwrap();
        let mut app = spawn_lasting({ let mut c = Command::new("sleep"); c.arg("30"); c }).unwrap();
        let (own, its) = (score(std::process::id()), score(app.id()));
        let _ = app.kill();
        let _ = app.wait();
        assert_eq!(its, (own + 200).min(1000));
    }

    #[test]
    fn a_program_that_is_not_there_is_still_reported() {
        let e = spawn_lasting(Command::new("/nonexistent/omnideck-test")).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn a_process_name_cut_inside_a_letter_is_still_read() {
        let program = std::env::temp_dir().join(format!("Космонавты-{}", std::process::id()));
        // A link, not a copy: a copy cannot be started ("text file busy") while another test forks.
        let _ = std::fs::remove_file(&program);
        std::os::unix::fs::symlink("/bin/sleep", &program).unwrap();
        let mut child = Command::new(&program).arg("20").process_group(0).spawn().unwrap();
        let pid = child.id();
        // The name follows a moment after `spawn` returns: exec lets the parent go on first.
        let mut raw = Vec::new();
        for _ in 0..200 {
            raw = std::fs::read(format!("/proc/{pid}/stat")).unwrap();
            if std::str::from_utf8(&raw).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let (group, started) = (crate::switcher::pgid_of(pid), crate::watchdog::proc_start_time(pid));
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_file(&program);
        assert!(String::from_utf8(raw).is_err(), "control: the kernel cut the name inside a letter");
        assert!(group == pid && started.is_some());
    }

    #[test]
    fn cmdline_args_reads_chromiums_own_title_too() {
        let args = |c: &'static [u8]| super::cmdline_args(c).collect::<Vec<_>>();
        assert_eq!(args(b"brave\0--app=https://a.example/x y\0"), [&b"brave"[..], b"--app=https://a.example/x y"]);
        assert_eq!(args(b"/opt/brave --kiosk --app=https://a.example\0"), [&b"/opt/brave"[..], b"--kiosk", b"--app=https://a.example"]);
        assert_eq!(args(b"kodi\0"), [&b"kodi"[..]]);
    }

    #[test]
    fn fast_child_completes_and_slow_child_is_killed() {
        let mut ok = Command::new("sh");
        ok.args(["-c", "echo hi"]);
        let out = output_with_timeout(ok, Duration::from_secs(5)).expect("echo runs");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hi");

        let mut slow = Command::new("sleep");
        slow.arg("30");
        let start = std::time::Instant::now();
        assert!(output_with_timeout(slow, Duration::from_millis(200)).is_none());
        assert!(start.elapsed() < Duration::from_secs(5), "timeout must not wait for the child");
    }

    #[test]
    fn output_larger_than_the_pipe_buffer_does_not_deadlock() {
        // A child emitting more than the ~64 KiB pipe buffer must complete, not block on a
        // full pipe until the deadline kills it.
        let mut big = Command::new("sh");
        big.args(["-c", "head -c 200000 /dev/zero"]);
        let out = output_with_timeout(big, Duration::from_secs(5)).expect("big output completes");
        assert_eq!(out.stdout.len(), 200_000);
    }

    #[test]
    fn work_that_panics_is_started_again_until_it_ends() {
        let mut runs = 0;
        super::keep_running("test", || {
            runs += 1;
            if runs == 1 { panic!("on purpose"); }
        });
        assert_eq!(runs, 2);
    }
}
