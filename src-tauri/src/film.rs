// OmniDeck — the films of the Media Library: they wait while Home is in front of them, and the
// phone remote and the sleep timer reach them.
//
// What can be heard goes on behind Home (switcher.rs). That is right for music, but a film went on
// too, and whoever came back had missed that part. OmniDeck starts the films of the Media Library
// itself, with a control socket, so it can pause mpv there and let it go on afterwards.
use crate::sync::lock_or_recover;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The players (process groups) that were paused here. One that the user has paused stays paused.
static WAITING: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// mpv answers within a frame, but not while it puts a filter in (interpolation) or starts a skip:
/// 0.1 to 0.3 s. Home is there already when a film is told to wait, so nobody waits for this.
const ANSWER_WITHIN: Duration = Duration::from_millis(700);

/// Home comes in front of launched app `group`: pause it if it is a film that plays.
pub fn wait(group: u32) {
    let Some(mut mpv) = Mpv::of(group) else { return };
    // Music has no picture, or the cover of the album. It goes on.
    let film = mpv.get("current-tracks/video/albumart") == Some(json!(false));
    if film && mpv.get("pause") == Some(json!(false)) {
        // Also without an answer: it has the command and pauses later. Then nobody knew that it was us,
        // and the film stayed paused in front.
        let answered = mpv.pause(true);
        lock_or_recover(&WAITING, "film.WAITING").push(group);
        tracing::info!("film: player {group} waits behind Home{}", if answered { "" } else { " (no answer yet)" });
    }
}

/// `group` is in front again. The switcher holds its X connection while it calls this, and the gamepad
/// needs that too, so nobody waits for a busy mpv: it has the command, and a later one comes after it.
pub fn go_on(group: u32) {
    {
        let mut waiting = lock_or_recover(&WAITING, "film.WAITING");
        let before = waiting.len();
        waiting.retain(|&g| g != group);
        if waiting.len() == before { return; }
    }
    let told = Mpv::of(group).and_then(|mut mpv| mpv.send(json!(["set_property", "pause", false])).map(|()| mpv));
    std::thread::spawn(move || {
        if told.and_then(|mut mpv| mpv.answer()).is_none() {
            tracing::warn!("film: player {group} does not answer; it may still be paused");
        }
    });
}

/// Launched app `group` has ended. Closed behind Home it never went on, and a later film can get its number.
pub fn forget(group: u32) {
    lock_or_recover(&WAITING, "film.WAITING").retain(|&g| g != group);
}

fn players() -> Vec<u32> {
    crate::watchdog::live_apps().iter().map(|a| a.group).collect()
}

/// The film in front. A plain desktop does not say what is in front: there, the newest one.
fn in_front() -> Option<Mpv> {
    let players = players();
    if !crate::switcher::session_ok() {
        return players.into_iter().rev().find_map(Mpv::of);
    }
    Mpv::of(crate::switcher::owning_group(crate::switcher::pid_in_front()?, &players)?)
}

/// A media button of the phone remote, for the film in front; `None` if there is none. Without an
/// extra plugin mpv does not announce itself like other players (MPRIS), so play/pause started a
/// music player in the background over the film.
pub fn control(action: &str) -> Option<Result<(), String>> {
    in_front().map(|mut mpv| mpv.press(action))
}

/// The film in front, for the phone's page.
pub fn now_playing() -> Option<crate::mpris::MediaInfo> {
    let mut mpv = in_front()?;
    let paused = mpv.get("pause")? == json!(true);
    Some(crate::mpris::MediaInfo {
        status: if paused { "Paused" } else { "Playing" }.into(),
        title: mpv.get("media-title")?.as_str()?.into(),
        artist: String::new(),
        player: "Media Library".into(),
        bus: String::new(), // only for the phone's page: its buttons come back through `control`
        apps: Vec::new(),
    })
}

/// The sleep timer has run out. Returns how many were playing.
pub fn pause_all() -> usize {
    pause_these(players())
}

fn pause_these(players: Vec<u32>) -> usize {
    players.into_iter().filter_map(Mpv::of).filter_map(|mut mpv| (mpv.get("pause")? == json!(false) && mpv.pause(true)).then_some(())).count()
}

/// Is launched app `group` a film of the Media Library?
pub fn is_film(group: u32) -> bool {
    Mpv::of(group).is_some()
}

struct Mpv(BufReader<UnixStream>);

/// `UnixStream::connect`, but not connected at once is not connected. That one waits for a place in the
/// queue of a program that takes no calls any more, and here the switcher or the pad would wait with it.
fn connect(path: &str) -> Option<UnixStream> {
    use std::os::fd::FromRawFd;
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    if path.len() >= addr.sun_path.len() { return None; } // it ends with a zero
    addr.sun_path.iter_mut().zip(path.bytes()).for_each(|(to, from)| *to = from as libc::c_char);
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK, 0) };
    if fd < 0 { return None; }
    let stream = unsafe { UnixStream::from_raw_fd(fd) };
    let size = std::mem::size_of_val(&addr) as libc::socklen_t;
    if unsafe { libc::connect(fd, std::ptr::from_ref(&addr).cast(), size) } != 0 { return None; }
    stream.set_nonblocking(false).ok()?;
    Some(stream)
}

impl Mpv {
    /// The control socket is on the command line that commands.rs `media_play` made.
    fn of(group: u32) -> Option<Self> {
        let cmdline = std::fs::read(format!("/proc/{group}/cmdline")).ok()?;
        // The last one counts, for mpv too: `mpv_args` can have one of the user's own.
        let socket = cmdline.split(|&b| b == 0).filter_map(|a| std::str::from_utf8(a).ok())
            .filter_map(|a| a.strip_prefix("--input-ipc-server=")).next_back()
            .filter(|s| s.rsplit('/').next().is_some_and(|name| name.starts_with("omnideck-mpv-")))?;
        let stream = connect(socket)?;
        stream.set_read_timeout(Some(ANSWER_WITHIN)).ok()?;
        stream.set_write_timeout(Some(ANSWER_WITHIN)).ok()?;
        Some(Self(BufReader::new(stream)))
    }

    /// Every command of ours has the same number: one at a time.
    const NUMBER: u64 = 117;

    fn ask(&mut self, command: Value) -> Option<Value> {
        self.send(command)?;
        self.answer()
    }

    fn send(&mut self, command: Value) -> Option<()> {
        writeln!(self.0.get_mut(), "{}", json!({ "command": command, "request_id": Self::NUMBER })).ok()
    }

    /// mpv also sends events over the socket: only the line with our number is the answer.
    fn answer(&mut self) -> Option<Value> {
        let until = Instant::now() + ANSWER_WITHIN;
        while Instant::now() < until {
            let mut line = String::new();
            if self.0.read_line(&mut line).ok()? == 0 { return None; }
            let Ok(answer) = serde_json::from_str::<Value>(&line) else { continue };
            if answer["request_id"] == Self::NUMBER {
                return (answer["error"] == "success").then_some(answer);
            }
        }
        None
    }

    fn get(&mut self, property: &str) -> Option<Value> {
        self.ask(json!(["get_property", property])).map(|a| a["data"].clone())
    }

    fn press(&mut self, action: &str) -> Result<(), String> {
        let (command, refused) = match action {
            "play-pause" => (json!(["cycle", "pause"]), "the film does not answer"),
            "next" => (self.chapter(1), "this film has no chapters"),
            "previous" => (self.chapter(-1), "this film has no chapters"),
            "stop" => {
                self.ask(json!(["quit"])); // it may be gone before the answer
                return Ok(());
            }
            _ => return Err(format!("unknown media action: {action}")),
        };
        self.ask(command).map(drop).ok_or_else(|| refused.into())
    }

    /// Our own player script skips without its picture filters: through them it took up to 14 s. mpv
    /// calls a message a success even if the script does not know it, so ask whether it does. (It
    /// says so from its first key on; until then there are no filters.)
    fn chapter(&mut self, step: i32) -> Value {
        let ours = self.get("user-data/omnideck-toggles/chapters") == Some(json!(true))
            && self.get("chapters").and_then(|n| n.as_u64()).is_some_and(|n| n > 0);
        if ours { json!(["script-message-to", "omnideck_toggles", "omnideck-chapter", step.to_string()]) }
        else { json!(["add", "chapter", step]) }
    }

    fn pause(&mut self, on: bool) -> bool {
        self.ask(json!(["set_property", "pause", on])).is_some()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::sync::Arc;

    /// A made-up mpv: a process with the socket on its command line, and somebody who answers.
    /// Every answer comes after an event, as mpv does it.
    pub(crate) fn player(tag: &str, albumart: Value, paused: bool) -> (std::process::Child, Arc<Mutex<bool>>) {
        busy_player(tag, albumart, paused, |_| 0)
    }

    /// `busy`: how many milliseconds it needs for a command, by its name.
    fn busy_player(tag: &str, albumart: Value, paused: bool, busy: fn(&str) -> u64) -> (std::process::Child, Arc<Mutex<bool>>) {
        let socket = std::env::temp_dir().join(format!("omnideck-mpv-test-{tag}-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket);
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let state = Arc::new(Mutex::new(paused));
        let shared = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut out = stream.try_clone().unwrap();
                for line in BufReader::new(stream).lines().map_while(Result::ok) {
                    let q: Value = serde_json::from_str(&line).unwrap();
                    std::thread::sleep(Duration::from_millis(busy(q["command"][0].as_str().unwrap())));
                    let mut paused = shared.lock().unwrap();
                    let data = match (q["command"][0].as_str(), q["command"][1].as_str()) {
                        (Some("set_property"), _) => { *paused = q["command"][2] == true; Value::Null }
                        (Some("cycle"), _) => { *paused = !*paused; Value::Null }
                        (_, Some("pause")) => json!(*paused),
                        _ => albumart.clone(),
                    };
                    let error = if q["command"][0] == "add" { "error running command" } else if data.is_null() && q["command"][0] == "get_property" { "property unavailable" } else { "success" };
                    // Whoever asked may have gone, if the answer was late.
                    let _ = writeln!(out, "{}", json!({ "event": "property-change", "name": "pause" }));
                    let _ = writeln!(out, "{}", json!({ "data": data, "request_id": q["request_id"], "error": error }));
                }
            }
        });
        (process_with(&socket), state)
    }

    fn process_with(socket: &std::path::Path) -> std::process::Child {
        let child = std::process::Command::new("sh")
            .args(["-c", "sleep 20; :", "mpv", "--input-ipc-server=/tmp/of-the-user", &format!("--input-ipc-server={}", socket.display())])
            .process_group(0).spawn().unwrap();
        // For a moment after the start it is still ours, then empty.
        while !std::fs::read_to_string(format!("/proc/{}/cmdline", child.id())).unwrap().contains("omnideck-mpv-") {
            std::thread::yield_now();
        }
        child
    }

    fn end(mut film: std::process::Child) {
        unsafe { libc::kill(-(film.id() as i32), libc::SIGKILL) };
        let _ = film.wait();
    }

    /// An mpv that hangs takes no calls. Once its queue was full, whoever asked next waited for a place in
    /// it: the switcher, and PS with it.
    #[test]
    fn a_player_that_takes_no_calls_holds_nobody_up() {
        let socket = std::env::temp_dir().join(format!("omnideck-mpv-test-full-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket);
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        unsafe { libc::listen(std::os::fd::AsRawFd::as_raw_fd(&listener), 0) }; // room for one
        let _first = UnixStream::connect(&socket).unwrap();
        let film = process_with(&socket);
        let (id, (done, told)) = (film.id(), std::sync::mpsc::channel());
        std::thread::spawn(move || done.send(is_film(id)));
        assert_eq!(told.recv_timeout(Duration::from_secs(2)), Ok(false));
        end(film);
    }

    /// The next film can get its number, and was told to go on although the user had paused it.
    #[test]
    fn a_film_that_was_closed_behind_home_is_forgotten() {
        let (film, state) = player("closed", json!(false), false);
        wait(film.id());
        forget(film.id());
        go_on(film.id());
        std::thread::sleep(Duration::from_millis(200));
        assert!(*state.lock().unwrap());
        end(film);
    }

    /// Nobody waits until a film goes on, so a test has to.
    pub(crate) fn until(s: &Mutex<bool>, paused: bool) -> bool {
        let end = Instant::now() + Duration::from_secs(5);
        while *s.lock().unwrap() != paused && Instant::now() < end { std::thread::sleep(Duration::from_millis(5)); }
        *s.lock().unwrap() == paused
    }

    /// F4, then Home and back at once: mpv is putting the filter in and answers late.
    #[test]
    fn a_film_that_is_busy_waits_and_goes_on_too() {
        // For every answer, and only for the pause itself (longer than anybody waits).
        let (mut slow, state) = busy_player("slow", json!(false), false, |_| 250);
        let (mut late, state2) = busy_player("late", json!(false), false, |c| if c == "set_property" { 900 } else { 0 });
        for (film, state) in [(&slow, &state), (&late, &state2)] {
            wait(film.id());
            assert!(until(state, true), "it plays on behind Home");
            let asked = Instant::now();
            go_on(film.id());
            assert!(asked.elapsed() < Duration::from_millis(200), "the switcher waits for it: {:?}", asked.elapsed());
            assert!(until(state, false), "it stays paused in front");
        }
        for film in [&mut slow, &mut late] {
            unsafe { libc::kill(-(film.id() as i32), libc::SIGKILL) };
            let _ = film.wait();
        }
    }

    #[test]
    fn a_film_waits_and_goes_on_but_music_and_a_paused_film_are_left_alone() {
        let is_paused = |s: &Arc<Mutex<bool>>| *s.lock().unwrap();
        let (mut film, state) = player("film", json!(false), false);
        wait(film.id());
        assert!(is_paused(&state));
        wait(film.id()); // the overview on top of Home
        go_on(film.id());
        assert!(until(&state, false));

        let (mut by_hand, state) = player("hand", json!(false), true);
        wait(by_hand.id());
        go_on(by_hand.id());
        assert!(is_paused(&state), "paused by the user, so it stays paused");

        let (mut cover, with_cover) = player("cover", json!(true), false);
        let (mut song, without) = player("song", Value::Null, false);
        for (child, state) in [(&cover, with_cover), (&song, without)] {
            wait(child.id());
            assert!(!is_paused(&state), "music goes on behind Home");
        }
        wait(std::process::id()); // no player at all
        for child in [&mut film, &mut by_hand, &mut cover, &mut song] {
            unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
            let _ = child.wait();
        }
    }

    #[test]
    fn the_phone_and_the_sleep_timer_reach_a_film() {
        let is_paused = |s: &Arc<Mutex<bool>>| *s.lock().unwrap();
        let (mut film, state) = player("phone", json!(false), false);
        // A connection for each press: this made-up player serves one at a time.
        let press = |action: &str| Mpv::of(film.id()).unwrap().press(action);
        assert_eq!(press("play-pause"), Ok(()));
        assert!(is_paused(&state));
        assert_eq!(pause_these(vec![film.id()]), 0, "it was paused already");
        assert_eq!(press("play-pause"), Ok(()));
        assert!(!is_paused(&state));
        assert_eq!(press("next"), Err("this film has no chapters".into()));
        assert!(press("explode").is_err());
        assert_eq!(pause_these(vec![std::process::id(), film.id()]), 1);
        assert!(is_paused(&state));
        unsafe { libc::kill(-(film.id() as i32), libc::SIGKILL) };
        let _ = film.wait();
    }
}
