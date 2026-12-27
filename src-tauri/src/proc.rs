// OmniDeck — tiny child-process helpers shared by modules that shell out.
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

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
pub fn spawn_and_forget(cmd: &mut Command) -> std::io::Result<u32> {
    let mut child = cmd.spawn()?;
    let pid = child.id();
    std::thread::spawn(move || child.wait());
    Ok(pid)
}

#[cfg(test)]
mod tests {
    use super::{output_with_timeout, spawn_and_forget};
    use std::process::Command;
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
        let pid = spawn_and_forget(&mut Command::new("true")).unwrap().to_string();
        assert!(gone_within(&pid, Duration::from_secs(5)));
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
}
