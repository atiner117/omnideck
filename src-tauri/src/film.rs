// OmniDeck — a film waits while Home is in front of it.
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

/// mpv answers within a frame. One that hangs must not hold up a Guide press.
const ANSWER_WITHIN: Duration = Duration::from_millis(150);

/// Home comes in front of launched app `group`: pause it if it is a film that plays.
pub fn wait(group: u32) {
    let Some(mut mpv) = Mpv::of(group) else { return };
    // Music has no picture, or the cover of the album. It goes on.
    let film = mpv.get("current-tracks/video/albumart") == Some(json!(false));
    if film && mpv.get("pause") == Some(json!(false)) && mpv.pause(true) {
        lock_or_recover(&WAITING, "film.WAITING").push(group);
        tracing::info!("film: player {group} waits behind Home");
    }
}

/// `group` is in front again.
pub fn go_on(group: u32) {
    {
        let mut waiting = lock_or_recover(&WAITING, "film.WAITING");
        let before = waiting.len();
        waiting.retain(|&g| g != group);
        if waiting.len() == before { return; }
    }
    if !Mpv::of(group).is_some_and(|mut mpv| mpv.pause(false)) {
        tracing::warn!("film: player {group} does not answer; it may still be paused");
    }
}

struct Mpv(BufReader<UnixStream>);

impl Mpv {
    /// The control socket is on the command line that commands.rs `media_play` made.
    fn of(group: u32) -> Option<Self> {
        let cmdline = std::fs::read(format!("/proc/{group}/cmdline")).ok()?;
        let socket = cmdline.split(|&b| b == 0).filter_map(|a| std::str::from_utf8(a).ok())
            .find_map(|a| a.strip_prefix("--input-ipc-server="))
            .filter(|s| s.rsplit('/').next().is_some_and(|name| name.starts_with("omnideck-mpv-")))?;
        let stream = UnixStream::connect(socket).ok()?;
        stream.set_read_timeout(Some(ANSWER_WITHIN)).ok()?;
        stream.set_write_timeout(Some(ANSWER_WITHIN)).ok()?;
        Some(Self(BufReader::new(stream)))
    }

    /// mpv also sends events over the socket: only the line with our number is the answer.
    fn ask(&mut self, command: Value) -> Option<Value> {
        const NUMBER: u64 = 117;
        writeln!(self.0.get_mut(), "{}", json!({ "command": command, "request_id": NUMBER })).ok()?;
        let until = Instant::now() + ANSWER_WITHIN;
        while Instant::now() < until {
            let mut line = String::new();
            if self.0.read_line(&mut line).ok()? == 0 { return None; }
            let Ok(answer) = serde_json::from_str::<Value>(&line) else { continue };
            if answer["request_id"] == NUMBER {
                return (answer["error"] == "success").then_some(answer);
            }
        }
        None
    }

    fn get(&mut self, property: &str) -> Option<Value> {
        self.ask(json!(["get_property", property])).map(|a| a["data"].clone())
    }

    fn pause(&mut self, on: bool) -> bool {
        self.ask(json!(["set_property", "pause", on])).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::CommandExt;
    use std::sync::Arc;

    /// A made-up mpv: a process with the socket on its command line, and somebody who answers.
    /// Every answer comes after an event, as mpv does it.
    fn player(tag: &str, albumart: Value, paused: bool) -> (std::process::Child, Arc<Mutex<bool>>) {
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
                    let mut paused = shared.lock().unwrap();
                    let data = match (q["command"][0].as_str(), q["command"][1].as_str()) {
                        (Some("set_property"), _) => { *paused = q["command"][2] == true; Value::Null }
                        (_, Some("pause")) => json!(*paused),
                        _ => albumart.clone(),
                    };
                    let error = if data.is_null() && q["command"][0] == "get_property" { "property unavailable" } else { "success" };
                    writeln!(out, "{}", json!({ "event": "property-change", "name": "pause" })).unwrap();
                    writeln!(out, "{}", json!({ "data": data, "request_id": q["request_id"], "error": error })).unwrap();
                }
            }
        });
        let child = std::process::Command::new("sh")
            .args(["-c", "sleep 20; :", "mpv", &format!("--input-ipc-server={}", socket.display())])
            .process_group(0).spawn().unwrap();
        // The kernel fills it in a moment after the start.
        while std::fs::read(format!("/proc/{}/cmdline", child.id())).unwrap().is_empty() {
            std::thread::yield_now();
        }
        (child, state)
    }

    #[test]
    fn a_film_waits_and_goes_on_but_music_and_a_paused_film_are_left_alone() {
        let is_paused = |s: &Arc<Mutex<bool>>| *s.lock().unwrap();
        let (mut film, state) = player("film", json!(false), false);
        wait(film.id());
        assert!(is_paused(&state));
        wait(film.id()); // the overview on top of Home
        go_on(film.id());
        assert!(!is_paused(&state));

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
}
