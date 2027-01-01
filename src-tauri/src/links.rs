// A link that an app opens while the browser is frozen behind Home.
//
// Browsers and Electron apps run once per profile: a second start hands its link to the running
// one and exits. Frozen, that one cannot answer. Chromium and Electron wait 20 seconds, then kill
// it, with all its tabs, and start afresh; Firefox never gives up. A login that an app opens in
// the browser ended there.
//
// So while anything is frozen, look for a second start of it with a link or a file, and wake the
// frozen one for it. Programs that open a window of their own for each start (mpv) are left alone,
// and so are starts that want nothing shown (`app --version`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::Duration;

const LOOK_EVERY: Duration = Duration::from_millis(300);
/// A start script needs a moment until it has become the program. After so many looks a process is
/// what it is, and not looked at again.
const LOOKS: u32 = 10;

/// What makes two processes the same program: the file, the app that a shared Electron runs, and
/// the profile (two profiles run side by side).
#[derive(Clone, PartialEq, Eq, Debug)]
struct Program {
    exe: PathBuf,
    app: Option<String>,
    profile: Option<String>,
}

/// A frozen group: its programs, the processes that are known not to start one of them (all there
/// were when it was frozen, at first), and how often newer ones have been looked at.
struct Frozen {
    programs: Vec<Program>,
    known: HashSet<u32>,
    looks: HashMap<u32, u32>,
}

/// Call it after something was frozen. One thread, which ends when nothing is frozen any more.
pub(crate) fn watch() {
    static RUNS: AtomicBool = AtomicBool::new(false);
    if RUNS.swap(true, SeqCst) { return; }
    std::thread::spawn(|| {
        let mut groups: HashMap<u32, Frozen> = HashMap::new();
        loop {
            let frozen = crate::switcher::frozen_groups();
            if frozen.is_empty() {
                RUNS.store(false, SeqCst);
                // Frozen between the look and the line above: `watch` has not started a thread.
                if crate::switcher::frozen_groups().is_empty() || RUNS.swap(true, SeqCst) { return; }
            }
            groups.retain(|group, _| frozen.iter().any(|(g, _)| g == group));
            for (group, members) in frozen {
                let f = groups.entry(group).or_insert_with(|| Frozen::new(run_once(&members)));
                if let Some(pid) = f.second_start() {
                    tracing::info!("links: process {pid} has a link for frozen group {group}");
                    crate::switcher::wake_for_link(group);
                    groups.remove(&group);
                }
            }
            std::thread::sleep(LOOK_EVERY);
        }
    });
}

impl Frozen {
    fn new(programs: Vec<Program>) -> Self {
        Self { programs, known: pids().collect(), looks: HashMap::new() }
    }

    fn second_start(&mut self) -> Option<u32> {
        if self.programs.is_empty() { return None; }
        let now: HashSet<u32> = pids().collect();
        self.known.retain(|pid| now.contains(pid)); // a number can be used again
        self.looks.retain(|pid, _| now.contains(pid));
        for pid in now {
            if self.known.contains(&pid) { continue; }
            let command = command(pid);
            let same = exe(pid).and_then(|exe| program(exe, &command)).filter(|p| self.programs.contains(p));
            if same.is_some_and(|p| opens_something(&command, p.app.as_deref(), &cwd(pid))) { return Some(pid); }
            let looks = self.looks.entry(pid).or_insert(0);
            *looks += 1;
            if *looks >= LOOKS { self.known.insert(pid); self.looks.remove(&pid); }
        }
        None
    }
}

/// The programs among `members` that hand a second start over: those with helper processes.
fn run_once(members: &[u32]) -> Vec<Program> {
    let all: Vec<(PathBuf, String)> = members.iter().filter_map(|&pid| Some((exe(pid)?, command(pid)))).collect();
    all.iter().filter(|(exe, _)| all.iter().any(|(e, command)| e == exe && is_helper(command)))
        .filter_map(|(exe, command)| program(exe.clone(), command)).collect()
}

fn pids() -> impl Iterator<Item = u32> {
    std::fs::read_dir("/proc").into_iter().flatten().flatten()
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
}

fn exe(pid: u32) -> Option<PathBuf> {
    let file = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    // An update replaces the file of a program that runs, and the kernel adds this to the old name.
    // Its next start is the new file, and still the same program.
    let replaced = file.to_str().and_then(|name| name.strip_suffix(" (deleted)")).map(PathBuf::from);
    Some(replaced.unwrap_or(file))
}

fn cwd(pid: u32) -> PathBuf { std::fs::read_link(format!("/proc/{pid}/cwd")).unwrap_or_default() }

/// The command line in one string: Chromium and Electron write theirs that way themselves.
fn command(pid: u32) -> String {
    let line = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    String::from_utf8_lossy(&line).replace('\0', " ").trim_end().to_string()
}

fn is_helper(command: &str) -> bool {
    command.split_whitespace().any(|a| a.starts_with("--type=") || a == "-contentproc")
}

/// `None` for a helper process.
fn program(exe: PathBuf, command: &str) -> Option<Program> {
    if is_helper(command) { return None; }
    let words = || command.split_whitespace();
    let electron = exe.file_name()?.to_str()?.starts_with("electron");
    Some(Program {
        app: electron.then(|| words().skip(1).find(|a| !a.starts_with('-')).map(String::from)).flatten(),
        profile: words().find_map(|a| a.strip_prefix("--user-data-dir=")).map(String::from),
        exe,
    })
}

/// Is there a link or a file in the command line, other than the `app` that Electron runs? `cwd` is
/// where a file without a path is.
fn opens_something(command: &str, app: Option<&str>, cwd: &Path) -> bool {
    // Its name can have spaces, so everything from a word to the end counts too.
    let starts = command.match_indices(' ').map(|(i, _)| &command[i + 1..]);
    starts.filter(|rest| !rest.is_empty() && !rest.starts_with(' ')).any(|rest| {
        let word = rest.split(' ').next().unwrap_or(rest);
        if word.starts_with('-') { return word.split_once('=').is_some_and(|(_, value)| is_link(value)); }
        is_link(word) || [word, rest].iter().any(|name| Some(*name) != app && cwd.join(name).is_file())
    })
}

/// `https://…`, `heroic://…`, `mailto:…`, `spotify:…`. Not a Windows path, whose letter is no scheme.
fn is_link(arg: &str) -> bool {
    arg.split_once(':').is_some_and(|(scheme, rest)| {
        scheme.len() > 1 && !rest.is_empty() && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(exe: &str, command: &str) -> Option<Program> { program(exe.into(), command) }

    #[test]
    fn a_second_start_is_the_same_program_whatever_it_opens() {
        let browser = of("/opt/browser/browser", "browser");
        assert!(browser.is_some());
        assert_eq!(of("/opt/browser/browser", "/opt/browser/browser https://login.example"), browser);
        assert_ne!(of("/opt/browser/browser", "browser --user-data-dir=/tmp/other"), browser);
        assert_eq!(of("/opt/browser/browser", "browser --type=renderer --lang=en"), None);
        assert_eq!(of("/usr/lib/firefox/firefox", "firefox -contentproc 1"), None);
        let electron = |args: &str| of("/usr/lib/electron39/electron", args);
        assert_eq!(electron("electron --flag /usr/lib/a.asar a://x"), electron("electron /usr/lib/a.asar"));
        assert_ne!(electron("electron /usr/lib/b.asar"), electron("electron /usr/lib/a.asar"));
    }

    #[test]
    fn links_and_files_are_told_from_other_arguments() {
        let dir = std::env::temp_dir().join(format!("omnideck-links-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("the page.html"), "").unwrap();
        std::fs::write(dir.join("page.html"), "").unwrap();
        let opens = |command: &str| opens_something(command, None, &dir);
        for yes in ["b https://login.example/a?b=c", "b --new-window heroic://launch/x", "b mailto:a@b.example", "b spotify:track:1",
            "b --url=discord://x", "b page.html", "b the page.html", "b --flag the page.html"] {
            assert!(opens(yes), "{yes}");
        }
        assert!(opens(&format!("b {}", dir.join("the page.html").display())));
        for no in ["b", "b --version", "https://only.the/program", "b C:\\game.exe", "b 12:30", "b --proxy=none", "b missing.html", "b http:", "b page.html.old"] {
            assert!(!opens(no), "{no}");
        }
        assert!(!opens_something("electron page.html --version", Some("page.html"), &dir));
        assert!(opens_something("electron page.html the page.html", Some("page.html"), &dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The browser was updated while it was open: its second start is a new file with the same name.
    #[test]
    fn a_second_start_after_an_update_is_seen() {
        let dir = std::env::temp_dir().join(format!("omnideck-links-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let browser = dir.join("browser");
        // `cp` and not `fs::copy`: a file that this process writes cannot be run while a test in
        // another thread starts something ("Text file busy").
        let install = || {
            let new = dir.join("new");
            assert!(std::process::Command::new("cp").arg("-L").arg("/bin/sh").arg(&new).status().unwrap().success());
            std::fs::rename(&new, &browser).unwrap();
        };
        let start = |arg: &str| std::process::Command::new(&browser).args(["-c", "read line", "browser", arg])
            .stdin(std::process::Stdio::piped()).spawn().expect("the copy of sh runs");
        let ready = |pid| (0..100).any(|_| { std::thread::sleep(Duration::from_millis(10)); exe(pid).as_deref() == Some(&*browser) });
        install();
        let (mut first, mut helper) = (start("first"), start("--type=renderer"));
        assert!(ready(first.id()) && ready(helper.id()));
        install();
        let old = std::fs::read_link(format!("/proc/{}/exe", first.id())).unwrap();
        assert!(old.to_str().unwrap().ends_with(" (deleted)"), "control: {old:?}");

        let mut frozen = Frozen::new(run_once(&[first.id(), helper.id()]));
        let mut second = start("https://second.example");
        assert!(ready(second.id()));
        let seen = frozen.second_start();
        let pid = second.id();
        for child in [&mut first, &mut helper, &mut second] { let _ = child.kill(); let _ = child.wait(); }
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(seen, Some(pid));
    }

    #[test]
    fn a_second_start_with_a_link_is_seen_others_are_not() {
        // `sh` waits, whatever else it is given. The profile keeps other `sh` of this machine out.
        let profile = format!("--user-data-dir=omnideck-test-{}", std::process::id());
        let start = |arg: &str| std::process::Command::new("sh").args(["-c", "read line", &profile, arg])
            .stdin(std::process::Stdio::piped()).spawn().expect("sh runs");
        let shell = |pid: u32| exe(pid).filter(|e| *e != std::env::current_exe().unwrap());
        let ready = |pid| (0..100).any(|_| { std::thread::sleep(Duration::from_millis(10)); shell(pid).is_some() });
        let (mut first, mut helper) = (start("first"), start("--type=renderer"));
        assert!(ready(first.id()) && ready(helper.id()));
        assert!(run_once(&[first.id()]).is_empty(), "without helpers it opens a window for each start");
        let programs = run_once(&[first.id(), helper.id()]);
        assert_eq!(programs.len(), 1);
        let mut frozen = Frozen::new(programs);
        assert!(frozen.known.contains(&first.id()));
        let mut other = start("--version");
        assert!(ready(other.id()));
        // Looked at a few times, then never again.
        for _ in 0..LOOKS { assert!(!frozen.known.contains(&other.id())); assert_eq!(frozen.second_start(), None); }
        assert!(frozen.known.contains(&other.id()) && !frozen.looks.contains_key(&other.id()));
        let mut second = start("https://second.example");
        assert!(ready(second.id()));
        assert_eq!(frozen.second_start(), Some(second.id()));
        for child in [&mut first, &mut helper, &mut other, &mut second] { let _ = child.kill(); let _ = child.wait(); }
    }
}
