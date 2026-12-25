// OmniDeck — tiny child-process helpers shared by modules that shell out.
use std::io::Read;
use std::process::{Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

/// `Command::output()` with a deadline: spawn, drain stdout on a reader thread, poll
/// `try_wait`, and KILL the child when the deadline passes (returning None). Plain
/// `.output()` waits forever, and the callers here sit on paths that must not hang — the
/// deck-open freeze policy (pactl against a wedged PipeWire) and the first-play mpv
/// capability probe (stalled NFS binary). The reader thread drains concurrently so a chatty
/// child (pactl with dozens of sink-inputs) can't block on a full pipe and eat the deadline.
pub fn output_with_timeout(mut cmd: Command, timeout: Duration) -> Option<Output> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    // stdout is always Some here: we set Stdio::piped() above.
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let start = Instant::now();
    let status: ExitStatus = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait(); // reap — no zombie
                let _ = reader.join(); // kill closed the pipe — reader sees EOF
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait(); // reap — no zombie
                let _ = reader.join();
                return None;
            }
        }
    };
    let stdout = reader.join().ok()?;
    Some(Output { status, stdout, stderr: Vec::new() })
}

/// The arguments in a `/proc/<pid>/cmdline`. They are separated by NUL bytes, but Chromium
/// (seen with Brave 2026-12) rewrites its own as ONE string with spaces; that is split at the
/// spaces, which is enough to find a flag or an address in it.
pub(crate) fn cmdline_args(cmdline: &[u8]) -> impl Iterator<Item = &[u8]> {
    let cmdline = cmdline.strip_suffix(b"\0").unwrap_or(cmdline);
    let separator = if cmdline.contains(&0) { 0 } else { b' ' };
    cmdline.split(move |b| *b == separator)
}

#[cfg(test)]
mod tests {
    use super::output_with_timeout;
    use std::process::Command;
    use std::time::Duration;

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
}
