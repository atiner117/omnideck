// A link that an app opens while the browser is frozen behind Home.
//
// Browsers and many other programs run only once: a second start hands its link to the running
// one and exits. Frozen, that one cannot answer. Chromium and Electron wait 20 seconds, then kill
// it, with all its tabs, and start afresh. A login that an app opens in the browser ended there.
//
// So while anything is frozen, look for a second start of it, and wake the frozen one for it.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::Duration;

const LOOK_EVERY: Duration = Duration::from_millis(300);
/// A start script needs a moment until it has become the program. After so many looks a process is
/// what it is, and not looked at again.
const LOOKS: u32 = 10;

/// What makes two processes the same program: the file, for an interpreter also what it runs, and
/// the browser profile (two profiles run side by side).
#[derive(Clone, PartialEq, Eq, Debug)]
struct Program {
    exe: PathBuf,
    script: Option<String>,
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
                let f = groups.entry(group).or_insert_with(|| {
                    Frozen::new(members.iter().filter_map(|&pid| program(pid)).collect())
                });
                if let Some(pid) = f.second_start() {
                    tracing::info!("links: process {pid} starts the program of frozen group {group} again");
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
            if program(pid).is_some_and(|p| self.programs.contains(&p)) { return Some(pid); }
            let looks = self.looks.entry(pid).or_insert(0);
            *looks += 1;
            if *looks >= LOOKS { self.known.insert(pid); self.looks.remove(&pid); }
        }
        None
    }
}

fn pids() -> impl Iterator<Item = u32> {
    std::fs::read_dir("/proc").into_iter().flatten().flatten()
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
}

fn program(pid: u32) -> Option<Program> {
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let args: Vec<String> = cmdline.split(|&b| b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
    describe(exe, &args)
}

/// `None` for what says nothing about the program: the helpers of a browser, and the tools that
/// start every Flatpak.
fn describe(exe: PathBuf, args: &[String]) -> Option<Program> {
    let name = exe.file_name()?.to_str()?;
    if ["bwrap", "flatpak", "xdg-dbus-proxy"].contains(&name) { return None; }
    if args.iter().any(|a| a.starts_with("--type=") || a == "-contentproc") { return None; }
    let interpreter = ["bash", "dash", "sh", "zsh", "fish", "python", "perl", "ruby", "node", "java", "electron", "gjs"]
        .iter().any(|i| name.strip_prefix(i).is_some_and(|v| v.chars().all(|c| c.is_ascii_digit() || c == '.')));
    Some(Program {
        script: if interpreter { Some(args.get(1)?.clone()) } else { None },
        profile: args.iter().find_map(|a| a.strip_prefix("--user-data-dir=")).map(String::from),
        exe,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(exe: &str, args: &[&str]) -> Option<Program> {
        describe(exe.into(), &args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn a_second_start_is_the_same_program_whatever_it_opens() {
        let browser = of("/opt/browser/browser", &["browser"]);
        assert!(browser.is_some());
        assert_eq!(of("/opt/browser/browser", &["browser", "https://login.example"]), browser);
        assert_ne!(of("/opt/browser/browser", &["browser", "--user-data-dir=/tmp/other"]), browser);
        assert_eq!(of("/opt/browser/browser", &["browser", "--type=renderer"]), None);
        assert_eq!(of("/usr/lib/firefox/firefox", &["firefox", "-contentproc", "1"]), None);
    }

    #[test]
    fn programs_that_share_an_interpreter_are_not_the_same() {
        let lutris = of("/usr/bin/python3.14", &["python3", "/usr/bin/lutris"]);
        assert_eq!(of("/usr/bin/python3.14", &["python3", "/usr/bin/lutris", "lutris:game"]), lutris);
        assert_ne!(of("/usr/bin/python3.14", &["python3", "/usr/bin/other"]), lutris);
        assert_ne!(of("/usr/lib/electron39/electron", &["electron", "/usr/lib/a.asar"]), of("/usr/lib/electron39/electron", &["electron", "/usr/lib/b.asar"]));
        assert_eq!(of("/usr/bin/bash", &["bash"]), None);
        assert_eq!(of("/usr/bin/bwrap", &["bwrap", "--args", "41"]), None);
    }

    #[test]
    fn a_program_that_starts_again_is_seen_and_the_first_one_is_not() {
        let sleep = |arg: &str| std::process::Command::new("sleep").arg(arg).spawn().expect("sleep runs");
        let mut first = sleep("31");
        let ready = |pid| (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            program(pid).is_some_and(|p| p.exe.ends_with("sleep") || p.exe.ends_with("coreutils"))
        });
        assert!(ready(first.id()));
        let mine = program(first.id()).expect("it runs");
        let mut frozen = Frozen::new(vec![mine]);
        assert!(frozen.known.contains(&first.id()));
        let mut second = sleep("32");
        assert!(ready(second.id()));
        assert!(frozen.second_start().is_some());
        // Another program is looked at a few times, then never again.
        let mut other = std::process::Command::new("cat").stdin(std::process::Stdio::piped()).spawn().expect("cat runs");
        frozen.programs = vec![Program { exe: "/nothing".into(), script: None, profile: None }];
        for _ in 0..LOOKS { assert!(!frozen.known.contains(&other.id())); assert_eq!(frozen.second_start(), None); }
        assert!(frozen.known.contains(&other.id()) && !frozen.looks.contains_key(&other.id()));
        let _ = other.kill(); let _ = other.wait();
        for child in [&mut first, &mut second] { let _ = child.kill(); let _ = child.wait(); }
    }
}
