// OmniDeck — event-driven MPRIS Now Playing (zbus).
//
// Replaces the old `playerctl` integration: the frontend used to fork+exec `playerctl` every
// 4 s (plus a 250 ms re-poll after each media key), so track changes took up to 4 s to show
// and an always-on launcher paid a process spawn per tick. Here one watcher task holds a
// session-bus connection and pushes `media-changed` events the moment a player's
// PropertiesChanged signal fires — updates in milliseconds, zero polling, and the `playerctl`
// runtime dependency is gone. Works for native players (Spotify, Feishin) and browser PWAs
// (YouTube Music in Chromium/Brave) since browsers expose MPRIS too.
//
// Design (see NOTES-RESEARCH §3): a single task, two signal streams —
//   * `NameOwnerChanged` tracks `org.mpris.MediaPlayer2.*` names appearing/disappearing
//     (never hardcode player names: browsers register PID-embedded ones per window), and
//   * one bus-wide match on `PropertiesChanged` at `/org/mpris/MediaPlayer2` (matched back to
//     a player via its unique owner name), so there are no per-player tasks to cancel.
// Shared state maps well-known name -> PlayerState; "the" player is the most recently active
// Playing one, else the most recently paused (see `rank`). `media_now_playing` reads the same state (no
// I/O), covering the frontend's initial fetch before its event listener attaches.
use futures_util::StreamExt;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::Emitter;
use zbus::OwnedVariant;

#[derive(Clone, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct MediaInfo {
    pub status: String, // "Playing" | "Paused" | "Stopped"
    pub title: String,
    pub artist: String,
    pub player: String,
    /// The player's name on the bus, for `media_control`: the buttons of a card reach its own player.
    pub bus: String,
    /// Launch ids of the app it belongs to: none if OmniDeck did not open it, several if they share
    /// one browser and it cannot be told which page plays.
    pub apps: Vec<String>,
}

struct PlayerState {
    owner: String,    // unique bus name (":1.42") — PropertiesChanged senders are matched on this
    identity: String, // human name ("Spotify"); falls back to the bus-name suffix
    status: String,
    title: String,
    artist: String,
    last_change: Instant, // when it last started, paused or stopped (see `rank`)
    pid: Option<u32>,     // the process behind the bus name, to see that it is frozen
}

/// A player OmniDeck froze with its app (switcher: a hidden app without sound is stopped) sends
/// no signal, so its last word stays. If that was "Playing", the card kept playing, its bars kept
/// moving, and the screensaver never came on Home. A stopped process plays nothing: Paused.
fn status_of(p: &PlayerState) -> &str {
    if p.status == "Playing" && p.pid.is_some_and(process_stopped) { "Paused" } else { &p.status }
}

/// State `T` (SIGSTOP) in /proc/<pid>/stat. The name in brackets may hold spaces, so after the last `)`.
fn process_stopped(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| s.rsplit_once(") ").map(|(_, rest)| rest.starts_with(['T', 't'])))
        .unwrap_or(false)
}

static STATE: OnceLock<Mutex<HashMap<String, PlayerState>>> = OnceLock::new();
/// The live session-bus connection, swapped on every (re)connect and set back to `None` while
/// disconnected so `control()` reports "temporarily unavailable" instead of acting on a dead
/// handle. (Was a `OnceLock` — unreplaceable, so a single dropped bus wedged Now Playing for
/// the life of the process.)
static CONN: Mutex<Option<zbus::Connection>> = Mutex::new(None);

fn state() -> &'static Mutex<HashMap<String, PlayerState>> {
    STATE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// A clone of the current session-bus connection, or None while (re)connecting.
fn current_conn() -> Option<zbus::Connection> {
    crate::sync::lock_or_recover(&CONN, "mpris.conn").clone()
}

const MPRIS_PREFIX: &str = "org.mpris.MediaPlayer2.";
const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";

/// Is `name` on the bus a player? Not playerctl's helper: it repeats the song and status of another
/// one, a moment later, so card and buttons went to it, also while the real one is frozen.
fn is_player(name: &str) -> bool {
    name.strip_prefix(MPRIS_PREFIX).is_some_and(|n| n != "playerctld")
}

#[zbus::proxy(
    interface = "org.mpris.MediaPlayer2.Player",
    default_path = "/org/mpris/MediaPlayer2"
)]
trait Player {
    fn play(&self) -> zbus::Result<()>;
    fn play_pause(&self) -> zbus::Result<()>;
    fn pause(&self) -> zbus::Result<()>;
    fn next(&self) -> zbus::Result<()>;
    fn previous(&self) -> zbus::Result<()>;
    fn stop(&self) -> zbus::Result<()>;
    #[zbus(property)]
    fn playback_status(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn metadata(&self) -> zbus::Result<HashMap<String, OwnedVariant>>;
}

#[zbus::proxy(
    interface = "org.mpris.MediaPlayer2",
    default_path = "/org/mpris/MediaPlayer2"
)]
trait MediaPlayer2 {
    #[zbus(property)]
    fn identity(&self) -> zbus::Result<String>;
}

/// `xesam:title` / first `xesam:artist` out of an MPRIS Metadata dict (`a{sv}`; artist is `as`, and
/// some players send plain text). A title of blanks is none: it left the card empty.
fn title_artist(md: &HashMap<String, OwnedVariant>) -> (String, String) {
    let title = md
        .get("xesam:title")
        .and_then(|v| <&str>::try_from(v).ok())
        .unwrap_or_default()
        .trim()
        .to_string();
    let artist = md
        .get("xesam:artist")
        .and_then(|v| match <&str>::try_from(v) {
            Ok(text) => Some(text.to_string()),
            Err(_) => <Vec<String>>::try_from(v.clone()).ok()?.into_iter().find(|a| !a.trim().is_empty()),
        })
        .map(|a| a.trim().to_string())
        .unwrap_or_default();
    (title, artist)
}

impl PlayerState {
    fn has_song(&self) -> bool {
        !self.title.is_empty() || !self.artist.is_empty()
    }
    fn shown(&self) -> bool {
        self.has_song() || status_of(self) == "Playing"
    }
}

/// Which player the card, the phone and the buttons mean, highest first: one that plays, one that
/// can go on (Paused), then the rest. Among equals one with a song before one without (an idle
/// player, a page's silent preview), then the one that last started or paused.
fn rank(p: &PlayerState) -> (u8, bool, Instant) {
    let state = match status_of(p) {
        "Playing" => 2,
        "Paused" => 1,
        _ => 0,
    };
    (state, p.has_song(), p.last_change)
}

/// The player the Now Playing card should show (see `rank`). None when there's no player, or one
/// without a title that is not playing. While it plays (a radio stream) the card has its name, and
/// the page has to know: it dims the screen by itself when nothing plays.
fn best_info(players: &HashMap<String, PlayerState>) -> Option<MediaInfo> {
    let (bus, p) = players.iter().max_by_key(|(_, p)| rank(p))?;
    p.shown().then(|| info_of(bus, p))
}

fn info_of(bus: &str, p: &PlayerState) -> MediaInfo {
    MediaInfo {
        status: status_of(p).to_string(),
        title: p.title.clone(),
        artist: p.artist.clone(),
        player: p.identity.clone(),
        bus: bus.to_string(),
        apps: Vec::new(),
    }
}

/// Every player with something to show, the one that `best_info` means first, each with the app it
/// belongs to: every open music app has its own song and its own Play on its card.
pub fn players() -> Vec<MediaInfo> {
    players_now().0
}

/// The same, and whether it is sure which app each belongs to.
fn players_now() -> (Vec<MediaInfo>, bool) {
    let mut all: Vec<_> = crate::sync::lock_or_recover(state(), "mpris.players")
        .iter()
        .filter(|(_, p)| p.shown())
        .map(|(bus, p)| (rank(p), info_of(bus, p), p.pid))
        .collect();
    all.sort_by_key(|(rank, ..)| std::cmp::Reverse(*rank));
    let mut all_sure = true;
    // Asks X11, so not under the lock.
    let players = all.into_iter().map(|(_, info, pid)| {
        let (apps, sure) = crate::switcher::launch_ids_of(pid, &info.title, info.status == "Playing");
        all_sure &= sure;
        MediaInfo { apps, ..info }
    }).collect();
    (players, all_sure)
}

/// A player that plays, of an app that OmniDeck opened.
struct Playing {
    name: String, // on the bus
    app: u32,     // process group
    since: Instant,
    song: bool,
}

/// Players that OmniDeck did not open (a phone, a player on the desktop) are left alone.
fn playing_here() -> Vec<Playing> {
    let playing: Vec<_> = crate::sync::lock_or_recover(state(), "mpris.players")
        .iter()
        .filter(|(_, p)| status_of(p) == "Playing")
        .filter_map(|(name, p)| Some((name.clone(), p.pid?, p.last_change, p.has_song())))
        .collect();
    let apps = if playing.is_empty() { Vec::new() } else { crate::watchdog::live_groups() };
    playing.into_iter()
        .filter_map(|(name, pid, since, song)| Some(Playing { name, app: crate::switcher::owning_group(pid, &apps)?, since, song }))
        .collect()
}

/// Which of `playing` have to stop: all that started before the last one. One without a song (a
/// silent preview on a page) stops nobody. An app can have several names on the bus (a browser and
/// its Plasma extension), and those are the same music.
fn outplayed(playing: &[Playing]) -> impl Iterator<Item = &Playing> {
    let last = playing.iter().filter(|p| p.song).max_by_key(|p| p.since);
    playing.iter().filter(move |p| last.is_some_and(|last| p.app != last.app && p.since < last.since))
}

/// One music player at a time: when an app that OmniDeck opened starts to play, the others that it
/// opened are paused. They keep their cards, and Play there changes over.
fn one_at_a_time(conn: &zbus::Connection) {
    static TOLD: Mutex<Option<Told>> = Mutex::new(None);
    let playing = playing_here();
    let Some(start) = playing.iter().filter(|p| p.song).map(|p| p.since).max() else { return };
    let mut told = crate::sync::lock_or_recover(&TOLD, "mpris.told");
    let told = told.get_or_insert_default();
    pause_all_of(conn, outplayed(&playing).filter(|p| told.may_tell(&p.name, start, Instant::now())));
}

/// Whom `one_at_a_time` told to pause: for which start of another player, and when.
#[derive(Default)]
struct Told(HashMap<String, (Instant, Vec<Instant>)>);

impl Told {
    /// Once for each start. Some do not pause (a live stream) but say "Playing" again, which brought
    /// the next Pause: thousands a second. Two that both start again by themselves would take turns
    /// for ever, so there is an end to that too.
    fn may_tell(&mut self, name: &str, start: Instant, now: Instant) -> bool {
        let before = self.0.remove(name);
        let again = before.as_ref().is_some_and(|(s, _)| *s == start);
        let mut times = before.map(|(_, t)| t).unwrap_or_default();
        times.retain(|t| now.duration_since(*t) < Duration::from_secs(10));
        let may = !again && times.len() < 20;
        if may { times.push(now); }
        self.0.insert(name.to_string(), (start, times));
        may
    }
}

/// A film of the Media Library starts, or goes on: the music stops. mpv tells the bus only with an
/// extra plugin, and then it is one of the players itself.
pub fn film_plays() {
    let Some(conn) = current_conn() else { return };
    pause_all_of(&conn, playing_here().iter().filter(|p| !crate::film::is_film(p.app)));
}

/// When OmniDeck last asked a player for something (a card, the phone, one at a time).
static ASKED: Mutex<Option<Instant>> = Mutex::new(None);

fn note_asked() {
    *crate::sync::lock_or_recover(&ASKED, "mpris.asked") = Some(Instant::now());
}

/// `name` paused, and nobody asked it to: if a cloud game in the same browser did that, it plays on.
fn play_on_behind_a_game(conn: &zbus::Connection, name: String, pid: u32) {
    let asked = crate::sync::lock_or_recover(&ASKED, "mpris.asked").is_some_and(|at| at.elapsed() < Duration::from_secs(3));
    if asked || !crate::switcher::cloud_game_paused_it(pid) { return; }
    tracing::info!("mpris: {name} plays on behind the game");
    let conn = conn.clone();
    tauri::async_runtime::spawn(async move {
        let call = async { PlayerProxy::builder(&conn).destination(name).build().await?.play().await };
        if !matches!(tokio::time::timeout(Duration::from_secs(2), call).await, Ok(Ok(()))) {
            tracing::warn!("mpris: the music behind the game stays paused");
        }
    });
}

fn pause_all_of<'a>(conn: &zbus::Connection, players: impl Iterator<Item = &'a Playing>) {
    for p in players {
        tracing::info!("mpris: pausing {}, something else has started", p.name);
        let (conn, name) = (conn.clone(), p.name.clone());
        tauri::async_runtime::spawn(async move { pause(&conn, &name).await });
    }
}

/// Pause player `name`; false if it cannot, or does not answer (one that is frozen with its app is
/// silent anyway).
async fn pause(conn: &zbus::Connection, name: &str) -> bool {
    note_asked();
    let call = async { PlayerProxy::builder(conn).destination(name.to_string()).build().await?.pause().await };
    match tokio::time::timeout(Duration::from_secs(2), call).await {
        Ok(Ok(())) => return true,
        Ok(Err(e)) => tracing::warn!("mpris: pausing {name} failed: {e}"),
        Err(_) => tracing::warn!("mpris: {name} does not answer"),
    }
    false
}

/// True while any MPRIS player reports `Playing` — the screensaver idle detector
/// (gamepad.rs) uses this to suppress `idle` during playback (roadmap: the dim/blank must
/// never trigger mid-movie). A title-less player counts too: something is audibly/visibly
/// playing even without metadata.
pub fn any_playing() -> bool {
    crate::sync::lock_or_recover(state(), "mpris.players")
        .values()
        .any(|p| status_of(p) == "Playing")
}

/// The one player that the phone remote shows.
pub fn now_playing() -> Option<MediaInfo> {
    best_info(&crate::sync::lock_or_recover(state(), "mpris.players"))
}

fn emit_current(app: &tauri::AppHandle) {
    let (players, sure) = players_now();
    let _ = app.emit("media-changed", players);
    if sure { return; }
    // A page's window gets the song's name a moment after the player.
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let _ = app.emit("media-changed", self::players());
    });
}

/// Control the player with the bus name `bus`, or the tracked one. Errs when no session bus / no
/// player — the UI toasts it.
pub async fn control(action: &str, bus: Option<&str>) -> Result<(), String> {
    // ONE list owns both validation and dispatch: parse the verb up front (fail fast,
    // before any D-Bus work), then match the enum exhaustively below. Keeping two string
    // lists in sync was a footgun — a verb added to the guard but not the dispatch would
    // silently fall into the catch-all and fire the wrong control.
    enum Verb {
        PlayPause,
        Next,
        Previous,
        Stop,
    }
    let verb = match action {
        "play-pause" => Verb::PlayPause,
        "next" => Verb::Next,
        "previous" => Verb::Previous,
        "stop" => Verb::Stop,
        _ => return Err(format!("unknown media action: {action}")),
    };
    let conn = current_conn().ok_or("media controls temporarily unavailable (reconnecting to D-Bus)")?;
    let (name, owner, playing) = crate::sync::lock_or_recover(state(), "mpris.players")
        .iter()
        .filter(|(name, _)| bus.is_none_or(|b| b == *name))
        .max_by_key(|(_, p)| rank(p))
        .map(|(name, p)| (name.clone(), p.owner.clone(), p.status == "Playing"))
        .ok_or("no media player is running")?;
    // A paused music app is frozen behind Home, and its Play button then did nothing for two
    // seconds and failed. If it said "Playing" when it was frozen, waking it is all it needs:
    // it plays on, and a play-pause would pause it.
    if wake(&conn, &owner).await && playing && matches!(verb, Verb::PlayPause) {
        started_now(&[name]);
        one_at_a_time(&conn);
        return Ok(());
    }
    note_asked();
    let player = PlayerProxy::builder(&conn)
        .destination(name)
        .build()
        .await
        .map_err(|e| e.to_string())?;
    let call = async {
        match verb {
            Verb::PlayPause => player.play_pause().await,
            Verb::Next => player.next().await,
            Verb::Previous => player.previous().await,
            Verb::Stop => player.stop().await,
        }
    };
    // Bounded: zbus sets NO method timeout by default, and a player that hangs (or was stopped by
    // something else) keeps its bus connection open but never replies — without this, every
    // transport press pended forever (dead button, no toast) and then all fired at once
    // when it went on.
    match tokio::time::timeout(Duration::from_secs(2), call).await {
        Ok(r) => r.map_err(|e| e.to_string()),
        Err(_) => Err("player did not respond".into()),
    }
}

fn started_now(names: &[String]) {
    let mut players = crate::sync::lock_or_recover(state(), "mpris.players");
    for name in names {
        if let Some(p) = players.get_mut(name) { p.last_change = Instant::now(); }
    }
}

/// Wake the app that the player `owner` (unique bus name) belongs to, if it is frozen behind Home.
async fn wake(conn: &zbus::Connection, owner: &str) -> bool {
    let pid = async {
        let dbus = zbus::fdo::DBusProxy::new(conn).await.ok()?;
        dbus.get_connection_unix_process_id(zbus::names::BusName::try_from(owner).ok()?).await.ok()
    };
    let Some(pid) = pid.await else { return false };
    tauri::async_runtime::spawn_blocking(move || crate::switcher::wake_player(crate::proc::behind_proxy(pid))).await.unwrap_or(false)
}

/// Pause every player that is currently Playing (the sleep timer's expiry action). Unlike
/// `control` this fans out to ALL Playing players, not just the tracked one — falling
/// asleep to music while a paused video sits behind it must silence the music, whichever
/// the Now Playing card happens to show. Pause (not Stop, not kill): position is kept, so
/// resuming in the morning is one button. Best-effort per player — one dead proxy mustn't
/// keep the others playing all night. Returns how many players were actually paused.
/// (Players with no MPRIS presence — e.g. mpv without an MPRIS plugin — are not reachable
/// from here; film.rs does it for the films of the Media Library.)
pub async fn pause_all() -> usize {
    // current_conn() is None while the supervised watcher (9e7eb5b) is mid-reconnect —
    // nothing to pause through in that window; the timer's best-effort contract covers it.
    let Some(conn) = current_conn() else { return 0 };
    let playing: Vec<String> = crate::sync::lock_or_recover(state(), "mpris.players")
        .iter()
        .filter(|(_, p)| p.status == "Playing")
        .map(|(name, _)| name.clone())
        .collect();
    let mut paused = 0;
    for name in playing {
        paused += usize::from(pause(&conn, &name).await);
    }
    paused
}

/// Fetch a player's full state once. None when it answers neither for its status nor its song.
async fn fetch_player(conn: &zbus::Connection, name: &str, owner: String) -> Option<PlayerState> {
    let player = PlayerProxy::builder(conn).destination(name.to_string()).build().await.ok()?;
    let root = MediaPlayer2Proxy::builder(conn).destination(name.to_string()).build().await.ok()?;
    let identity = match root.identity().await {
        Ok(id) if !id.is_empty() => id,
        _ => name.trim_start_matches(MPRIS_PREFIX).to_string(),
    };
    let (status, song) = (player.playback_status().await, player.metadata().await);
    if status.is_err() && song.is_err() {
        return None;
    }
    let status = status.unwrap_or_else(|_| "Stopped".into());
    let (title, artist) = title_artist(&song.unwrap_or_default());
    let pid = match (zbus::fdo::DBusProxy::new(conn).await, zbus::names::BusName::try_from(owner.as_str())) {
        (Ok(dbus), Ok(bus)) => dbus.get_connection_unix_process_id(bus).await.ok().map(crate::proc::behind_proxy),
        _ => None,
    };
    Some(PlayerState { owner, identity, status, title, artist, last_change: Instant::now(), pid })
}

/// Every player on the bus: well-known name -> its unique name, and how many signals it has sent.
static PRESENT: Mutex<Option<HashMap<String, (String, u64)>>> = Mutex::new(None);

fn present<T>(f: impl FnOnce(&mut HashMap<String, (String, u64)>) -> T) -> T {
    f(crate::sync::lock_or_recover(&PRESENT, "mpris.present").get_or_insert_default())
}

/// Tells the page what plays now.
type Tell = Arc<dyn Fn() + Send + Sync>;

/// Ask player `name` for its status and song, in a task of its own: one that hangs, or was frozen
/// with its app, answers late or never, and all the others waited for it. The card then kept the
/// song of a player that was long gone.
fn ask(conn: &zbus::Connection, name: String, owner: String, my_gen: u64, tell: &Tell) {
    let (conn, tell) = (conn.clone(), tell.clone());
    tauri::async_runtime::spawn(async move {
        // How many signals it has sent. None once it is gone, or another program has its name.
        let signals = || present(|p| p.get(&name).filter(|(o, _)| *o == owner).map(|(_, n)| *n));
        let mut pause = Duration::from_millis(500);
        for last in [false, false, false, false, false, true] {
            let Some(before) = signals() else { return };
            let mut answer = fetch_player(&conn, &name, owner.clone()).await;
            let answered = answer.is_some();
            if !answered && last {
                // Its signals still fill this in.
                let identity = name.trim_start_matches(MPRIS_PREFIX).to_string();
                answer = Some(PlayerState { owner: owner.clone(), identity, status: "Stopped".into(),
                    title: String::new(), artist: String::new(), last_change: Instant::now(), pid: None });
            }
            let after = {
                let mut players = crate::sync::lock_or_recover(state(), "mpris.players");
                let after = signals().filter(|_| SESSION_GEN.load(Ordering::SeqCst) == my_gen);
                if let (Some(_), Some(mut p)) = (after, answer) {
                    // Asked about its song only: it did not start or stop just now (see `rank`).
                    if let Some(old) = players.get(&name).filter(|old| old.status == p.status) { p.last_change = old.last_change; }
                    if answered { players.insert(name.clone(), p); } else { players.entry(name.clone()).or_insert(p); }
                }
                after
            };
            let Some(after) = after else { return };
            if answered {
                one_at_a_time(&conn);
                tell();
                // It changed while we asked, so the answer may be older than the change.
                if after == before { return; }
            } else {
                // Some have their name before they are ready to answer.
                tokio::time::sleep(pause).await;
                pause *= 2;
            }
        }
    });
}

/// One-shot snapshot for the `omnideck media` debug CLI: list every MPRIS player on the
/// session bus and what the Now Playing card would show.
pub async fn report() -> String {
    let conn = match zbus::Connection::session().await {
        Ok(c) => c,
        Err(e) => return format!("no D-Bus session bus: {e}\n"),
    };
    let dbus = match zbus::fdo::DBusProxy::new(&conn).await {
        Ok(d) => d,
        Err(e) => return format!("DBus proxy failed: {e}\n"),
    };
    let mut players = HashMap::new();
    let mut silent = String::new();
    if let Ok(names) = dbus.list_names().await {
        for name in names {
            let name = name.to_string();
            if !is_player(&name) {
                continue;
            }
            let Ok(owner_name) = zbus::names::BusName::try_from(name.as_str()) else { continue };
            let owner = match dbus.get_name_owner(owner_name).await {
                Ok(o) => o.to_string(),
                Err(_) => continue,
            };
            match tokio::time::timeout(Duration::from_secs(2), fetch_player(&conn, &name, owner)).await {
                Ok(Some(p)) => drop(players.insert(name, p)),
                _ => silent.push_str(&format!("  - {name}: does not answer\n")),
            }
        }
    }
    let mut s = format!("MPRIS players: {}\n", players.len());
    for (name, p) in &players {
        s.push_str(&format!(
            "  - {} ({name}): {} — {} / {}\n",
            p.identity, p.status, p.title, p.artist
        ));
    }
    s.push_str(&silent);
    match best_info(&players) {
        Some(i) => s.push_str(&format!(
            "Now playing: [{}] {} — {} ({})\n",
            i.status, i.title, i.artist, i.player
        )),
        None => s.push_str("Now playing: (none)\n"),
    }
    s
}

/// Bumped at the start of every `run_session`. A lingering owner-change task from a previous
/// session checks this before touching shared state so it can't write into a newer session.
static SESSION_GEN: AtomicU64 = AtomicU64::new(0);

/// Long-running Now Playing watcher, spawned once at app setup. A supervisor loop: connect,
/// subscribe, snapshot, and stream player changes until the connection dies — then clear the
/// now-stale state, push an empty list so the card can't linger, and reconnect with bounded backoff.
/// An always-on living-room launcher outlives dbus-daemon / player / user-session restarts, so
/// the old "subscribe once, exit on stream end" left a frozen Now Playing card forever.
pub async fn watch(app: tauri::AppHandle) {
    let mut backoff = Duration::ZERO;
    let mut logged_down = false;
    let tell: Tell = Arc::new({
        let app = app.clone();
        move || emit_current(&app)
    });
    loop {
        if !backoff.is_zero() {
            tokio::time::sleep(backoff).await;
        }
        let session = async { run_session(zbus::Connection::session().await?, tell.clone()).await };
        match session.await {
            // Clean stream end (e.g. dbus-daemon restart): reconnect promptly, no error noise.
            Ok(()) => {
                if logged_down {
                    tracing::info!("mpris: session bus back — Now Playing reconnected");
                }
                backoff = Duration::from_secs(1);
                logged_down = false;
            }
            Err(e) => {
                // Log the FIRST failure of a down period only, so a persistently-absent bus
                // (headless/CI) doesn't flood the session log every backoff tick.
                if !logged_down {
                    tracing::warn!("mpris: session-bus watcher down ({e}) — retrying with backoff");
                    logged_down = true;
                }
                backoff = match backoff {
                    Duration::ZERO => Duration::from_secs(1),
                    d if d < Duration::from_secs(5) => Duration::from_secs(5),
                    _ => Duration::from_secs(15), // cap
                };
            }
        }
        // The session is over: any straggler task from it must stop touching state NOW,
        // not when the next session happens to start — the gap is the whole backoff window.
        SESSION_GEN.fetch_add(1, Ordering::SeqCst);
        // Connection is gone: drop it (control() now reports "temporarily unavailable"), clear
        // cached players, and push an empty list so no stale card survives the gap.
        *crate::sync::lock_or_recover(&CONN, "mpris.conn") = None;
        let had_players = {
            let mut players = crate::sync::lock_or_recover(state(), "mpris.players");
            let had = !players.is_empty();
            players.clear();
            had
        };
        // Emit only when a card could actually be showing: on a host with no session bus at
        // all, an unconditional emit here pushed a null `media-changed` into the webview
        // every backoff tick (15 s) for the life of the process.
        if had_players {
            emit_current(&app);
        }
    }
}

/// One connect→subscribe→snapshot→stream cycle. Returns `Ok(())` when the property stream ends
/// (connection closed), or `Err` if any setup step fails — either way the supervisor clears
/// state and reconnects.
async fn run_session(conn: zbus::Connection, tell: Tell) -> zbus::Result<()> {
    let my_gen = SESSION_GEN.fetch_add(1, Ordering::SeqCst) + 1;
    present(HashMap::clear);
    *crate::sync::lock_or_recover(&CONN, "mpris.conn") = Some(conn.clone());
    let dbus = zbus::fdo::DBusProxy::new(&conn).await?;

    // Subscribe to BOTH signal streams before the initial snapshot, so a player that appears in
    // the gap is caught by the stream rather than missed.
    let mut owner_changes = dbus.receive_name_owner_changed().await?;
    let props_rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface("org.freedesktop.DBus.Properties")
        .member("PropertiesChanged")
        .path(MPRIS_PATH)
        .build()?;
    let mut props_stream = zbus::MessageStream::for_match_rule(props_rule, &conn, None).await?;

    // Initial snapshot of already-running players.
    if let Ok(names) = dbus.list_names().await {
        for name in names {
            let name = name.to_string();
            if !is_player(&name) {
                continue;
            }
            let Ok(bus_name) = zbus::names::BusName::try_from(name.as_str()) else { continue };
            let owner = match dbus.get_name_owner(bus_name).await {
                Ok(o) => o.to_string(),
                Err(_) => continue, // vanished between ListNames and now
            };
            present(|p| p.insert(name.clone(), (owner.clone(), 0)));
            ask(&conn, name, owner, my_gen, &tell);
        }
    }
    tell();

    // Player appear/disappear, in a child task that ends on its own when the connection closes
    // (its stream yields None). The generation check stops a task that outlives its session
    // from writing into the next session's state.
    let conn_a = conn.clone();
    let tell_a = tell.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(sig) = owner_changes.next().await {
            if SESSION_GEN.load(Ordering::SeqCst) != my_gen {
                break; // superseded by a newer session
            }
            let Ok(args) = sig.args() else { continue };
            let name = args.name().to_string();
            if !is_player(&name) {
                continue;
            }
            match args.new_owner().as_ref() {
                Some(owner) => {
                    let owner = owner.to_string();
                    // Until the new one answers there is nothing to show: the old one is gone.
                    crate::sync::lock_or_recover(state(), "mpris.players").remove(&name);
                    present(|p| p.insert(name.clone(), (owner.clone(), 0)));
                    ask(&conn_a, name, owner, my_gen, &tell_a);
                }
                None => {
                    present(|p| p.remove(&name));
                    crate::sync::lock_or_recover(state(), "mpris.players").remove(&name);
                }
            }
            tell_a();
        }
    });

    // A frozen or thawed player says nothing itself (see `status_of`): look every 2 s while one
    // plays and tell the page when the answer changes. Nothing to read while nothing plays.
    // One that goes on in front counts as started just now (see `one_at_a_time`). Not one that was
    // only woken, to close it for example: the music stopped for it, and then it was gone.
    let (tell_f, conn_f) = (tell.clone(), conn.clone());
    tauri::async_runtime::spawn(async move {
        let mut was: Vec<String> = Vec::new();
        while SESSION_GEN.load(Ordering::SeqCst) == my_gen {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let (mut now, mut awake) = (Vec::new(), Vec::new());
            for (name, p) in crate::sync::lock_or_recover(state(), "mpris.players").iter().filter(|(_, p)| p.status == "Playing") {
                if status_of(p) != "Playing" { now.push(name.clone()); }
                else if was.contains(name) { awake.push((name.clone(), p.pid)); }
            }
            now.sort();
            if now != was {
                tracing::info!("mpris: players frozen with their app: {}", now.len());
                awake.retain(|(_, pid)| pid.is_some_and(crate::switcher::app_in_front));
                started_now(&awake.into_iter().map(|(name, _)| name).collect::<Vec<_>>());
                one_at_a_time(&conn_f);
                tell_f();
                was = now;
            }
        }
    });

    // Property changes from any player, matched back via the sender's unique name. This loop
    // ending means the property stream (and thus the connection) died → return to reconnect.
    while let Some(msg) = props_stream.next().await {
        let Ok(msg) = msg else { continue };
        let Some(sender) = msg.header().sender().map(|s| s.to_string()) else { continue };
        let body = msg.body();
        let Ok((iface, changed, invalidated)) =
            body.deserialize::<(String, HashMap<String, OwnedVariant>, Vec<String>)>()
        else {
            continue;
        };
        if iface != "org.mpris.MediaPlayer2.Player" {
            continue;
        }
        // Apply the delta under the lock; remember whether a re-fetch is needed. One program can
        // have two names.
        let mut refetch: Vec<String> = Vec::new(); // well-known names
        let mut paused = Vec::new();
        {
            let mut players = crate::sync::lock_or_recover(state(), "mpris.players");
            present(|p| p.values_mut().filter(|(o, _)| *o == sender).for_each(|(_, n)| *n += 1));
            for (name, p) in players.iter_mut().filter(|(_, p)| p.owner == sender) {
                if let Some(s) = changed.get("PlaybackStatus").and_then(|v| <&str>::try_from(v).ok()) {
                    // Only this moves it up: players also report their volume, or the next song of
                    // music behind a film, and the buttons would then jump to that one.
                    if p.status != s {
                        p.last_change = Instant::now();
                        if let ("Playing", "Paused", Some(pid)) = (p.status.as_str(), s, p.pid) { paused.push((name.clone(), pid)); }
                    }
                    p.status = s.to_string();
                }
                if let Some(v) = changed.get("Metadata") {
                    if let Ok(md) = HashMap::<String, OwnedVariant>::try_from(v.clone()) {
                        (p.title, p.artist) = title_artist(&md);
                    }
                }
                if invalidated.iter().any(|i| i == "Metadata" || i == "PlaybackStatus") {
                    refetch.push(name.clone());
                }
            }
        }
        for name in refetch {
            ask(&conn, name, sender.clone(), my_gen, &tell);
        }
        for (name, pid) in paused {
            play_on_behind_a_game(&conn, name, pid);
        }
        one_at_a_time(&conn);
        tell();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::Variant;

    fn md(title: Option<&str>, artists: &[&str]) -> HashMap<String, OwnedVariant> {
        let mut m = HashMap::new();
        if let Some(t) = title {
            m.insert("xesam:title".to_string(), OwnedVariant::try_from(Variant::from(t)).unwrap());
        }
        if !artists.is_empty() {
            let v: Vec<String> = artists.iter().map(|s| s.to_string()).collect();
            m.insert("xesam:artist".to_string(), OwnedVariant::try_from(Variant::from(v)).unwrap());
        }
        m
    }

    /// A session bus of its own; None where dbus-daemon is not installed.
    struct Bus(std::process::Child, String);
    impl Bus {
        fn start() -> Option<Self> {
            use std::io::BufRead;
            let mut child = std::process::Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                .stdout(std::process::Stdio::piped())
                .spawn()
                .ok()?;
            let mut address = String::new();
            std::io::BufReader::new(child.stdout.take()?).read_line(&mut address).ok()?;
            Some(Self(child, address.trim().to_string()))
        }
        async fn connect(&self) -> zbus::Connection {
            zbus::connection::Builder::address(self.1.as_str()).build().await.unwrap()
        }
        /// A player with `title`. `status` sees the interface of every call and says what the player
        /// then answers as its status; None = no answer at all.
        async fn player(&self, name: &str, title: &'static str, status: impl Fn(&zbus::Connection, &str) -> Option<&'static str> + Send + 'static) -> zbus::Connection {
            let conn = self.connect().await;
            let mut calls = zbus::MessageStream::from(&conn);
            conn.request_name(format!("{MPRIS_PREFIX}{name}")).await.unwrap();
            let c = conn.clone();
            tauri::async_runtime::spawn(async move {
                while let Some(Ok(m)) = calls.next().await {
                    let header = m.header();
                    if header.message_type() != zbus::message::Type::MethodCall { continue; }
                    let iface = m.body().deserialize::<(String, String)>().map(|(i, _)| i)
                        .or_else(|_| m.body().deserialize::<String>()).unwrap_or_default();
                    let Some(status) = status(&c, &iface) else { continue };
                    let md: HashMap<&str, Variant> = HashMap::from([("xesam:title", Variant::from(title))]);
                    let all: HashMap<&str, Variant> = if iface.ends_with(".Player") {
                        HashMap::from([("PlaybackStatus", Variant::from(status)), ("Metadata", Variant::from(md))])
                    } else {
                        HashMap::from([("Identity", Variant::from("Fake"))])
                    };
                    let member = header.member().map(|m| m.to_string()).unwrap_or_default();
                    if member == "GetAll" { c.reply(&header, &all).await.unwrap(); }
                    else { c.reply(&header, all.values().next().unwrap()).await.unwrap(); }
                }
            });
            conn
        }
    }
    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// One player that hangs must not hide the others, nor keep the card of one that is gone; and
    /// a change that comes while a player is asked counts. Real bus, made-up players.
    #[test]
    fn a_player_that_hangs_does_not_hold_up_the_others() {
        let Some(bus) = Bus::start() else { return eprintln!("no dbus-daemon: skipped") };
        let shown = |name: &str| crate::sync::lock_or_recover(state(), "mpris.players")
            .get(&format!("{MPRIS_PREFIX}{name}")).map(|p| format!("{} {}", p.title, p.status));
        let until = async |what: &str, ok: &dyn Fn() -> bool| {
            let end = Instant::now() + Duration::from_secs(5);
            while !ok() {
                assert!(Instant::now() < end, "{what}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tauri::async_runtime::block_on(async {
            let _hangs_before = bus.player("hangs-before", "x", |_, _| None).await;
            let session = tauri::async_runtime::spawn(run_session(bus.connect().await, Arc::new(|| ())));
            let radio = bus.player("radio", "Radio", |_, _| Some("Playing")).await;
            until("a player that hung before we came hides the next one", &|| shown("radio").is_some()).await;
            let _hangs = bus.player("hangs", "x", |_, _| None).await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            radio.close().await.unwrap();
            until("a player that is gone stays because another one hangs", &|| shown("radio").is_none()).await;
            // It starts to play while we ask: its signal comes first, then the answer from before it.
            let asked = AtomicU64::new(0);
            let _slow = bus.player("slow", "Slow", move |c, iface| {
                if iface.ends_with(".Player") {
                    return Some(if asked.load(Ordering::SeqCst) < 2 { "Paused" } else { "Playing" });
                }
                if asked.fetch_add(1, Ordering::SeqCst) == 0 {
                    let (c, changed) = (c.clone(), HashMap::from([("PlaybackStatus", Variant::from("Playing"))]));
                    tauri::async_runtime::spawn(async move {
                        c.emit_signal(None::<&str>, MPRIS_PATH, "org.freedesktop.DBus.Properties", "PropertiesChanged",
                            &("org.mpris.MediaPlayer2.Player", changed, Vec::<String>::new())).await.unwrap();
                    });
                }
                Some("")
            }).await;
            until("a change while we ask is lost", &|| shown("slow").as_deref() == Some("Slow Playing")).await;
            session.abort();
        });
    }

    #[test]
    fn playerctls_helper_is_not_a_player() {
        assert!(is_player("org.mpris.MediaPlayer2.brave.instance4711"));
        assert!(!is_player("org.mpris.MediaPlayer2.playerctld"));
        assert!(!is_player("org.freedesktop.Notifications"));
    }

    #[test]
    fn parses_title_and_first_artist() {
        let (t, a) = title_artist(&md(Some("Song"), &["First", "Second"]));
        assert_eq!(t, "Song");
        assert_eq!(a, "First"); // xesam:artist is an array — take the first
        let mut text = md(Some("  "), &[]);
        text.insert("xesam:artist".into(), OwnedVariant::try_from(Variant::from("Just text")).unwrap());
        assert_eq!(title_artist(&text), (String::new(), "Just text".into()));
        let (t, a) = title_artist(&md(None, &[]));
        assert!(t.is_empty() && a.is_empty());
    }

    #[test]
    fn best_prefers_playing_then_recency() {
        let mut players = HashMap::new();
        let old = Instant::now() - std::time::Duration::from_secs(60);
        players.insert(
            "org.mpris.MediaPlayer2.paused".to_string(),
            PlayerState {
                owner: ":1.1".into(),
                identity: "Paused One".into(),
                status: "Paused".into(),
                title: "Newer But Paused".into(),
                artist: String::new(),
                last_change: Instant::now(),
                pid: None,
            },
        );
        players.insert(
            "org.mpris.MediaPlayer2.playing".to_string(),
            PlayerState {
                owner: ":1.2".into(),
                identity: "Playing One".into(),
                status: "Playing".into(),
                title: "Older But Playing".into(),
                artist: String::new(),
                last_change: old,
                pid: None,
            },
        );
        let best = best_info(&players).unwrap();
        assert_eq!(best.title, "Older But Playing");
        assert_eq!(best.bus, "org.mpris.MediaPlayer2.playing");
    }

    fn player(status: &str, title: &str, ago: u64) -> PlayerState {
        PlayerState {
            owner: ":1.3".into(),
            identity: "Radio".into(),
            status: status.into(),
            title: title.into(),
            artist: String::new(),
            last_change: Instant::now() - Duration::from_secs(ago),
            pid: None,
        }
    }
    /// Who is shown, of players given as (status, title, seconds since it changed).
    fn shown(players: &[(&str, &str, u64)]) -> Option<String> {
        let all = players.iter().enumerate().map(|(i, (s, t, ago))| (i.to_string(), player(s, t, *ago))).collect();
        best_info(&all).map(|i| i.title)
    }

    /// A player frozen with its app said "Playing" last: the card says Paused, the screensaver may come,
    /// and another player that really plays is the one shown.
    #[test]
    fn a_frozen_player_is_not_playing() {
        let mut child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let pid = child.id();
        let player = |title: &str, pid| PlayerState {
            owner: ":1.4".into(), identity: "Frozen".into(), status: "Playing".into(), title: title.into(),
            artist: String::new(), last_change: Instant::now(), pid,
        };
        let mut players = HashMap::from([("org.mpris.MediaPlayer2.frozen".to_string(), player("Muted preview", Some(pid)))]);
        assert_eq!(best_info(&players).unwrap().status, "Playing");
        unsafe { libc::kill(pid as i32, libc::SIGSTOP) };
        let deadline = Instant::now() + Duration::from_secs(5);
        while !process_stopped(pid) && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(10)); }
        assert_eq!(best_info(&players).unwrap().status, "Paused");
        let mut real = player("Real song", None);
        real.last_change = Instant::now() - Duration::from_secs(60);
        players.insert("org.mpris.MediaPlayer2.real".into(), real);
        assert_eq!(best_info(&players).unwrap().title, "Real song");
        assert_eq!(best_info(&players).unwrap().bus, "org.mpris.MediaPlayer2.real", "and its buttons act on that one");
        unsafe { libc::kill(pid as i32, libc::SIGCONT) };
        let _ = child.kill();
        let _ = child.wait();
        assert!(!process_stopped(pid));
    }

    /// Spotify plays, then a video starts in the browser, which has two names on the bus.
    #[test]
    fn the_app_that_started_last_plays_alone() {
        let now = Instant::now();
        let p = |name: &str, app, ago| Playing { name: name.trim_end_matches('?').into(), app, since: now - Duration::from_secs(ago), song: !name.ends_with('?') };
        let stop = |all: &[Playing]| outplayed(all).map(|p| p.name.clone()).collect::<Vec<_>>();
        assert!(stop(&[]).is_empty());
        assert!(stop(&[p("spotify", 1, 0)]).is_empty());
        assert_eq!(stop(&[p("spotify", 1, 60), p("brave", 2, 0), p("plasma-browser", 2, 1)]), ["spotify"]);
        assert_eq!(stop(&[p("spotify", 1, 0), p("brave", 2, 5), p("plasma-browser", 2, 6)]), ["brave", "plasma-browser"]);
        // `?`: without a song. A preview stops nothing and is not stopped; a radio stream makes room.
        assert!(stop(&[p("spotify", 1, 60), p("preview?", 2, 0)]).is_empty());
        assert_eq!(stop(&[p("radio?", 1, 60), p("spotify", 2, 0)]), ["radio"]);
    }

    /// A live stream answers Pause with "Playing": OmniDeck sent 6400 a second.
    #[test]
    fn a_player_is_told_to_pause_once_per_start() {
        let (mut told, now) = (Told::default(), Instant::now());
        let at = |ms| now + Duration::from_millis(ms);
        assert!(told.may_tell("stream", now, at(0)));
        assert!((1..100).all(|ms| !told.may_tell("stream", now, at(ms))), "it did not listen");
        assert!(told.may_tell("other", now, at(100)));
        assert!(told.may_tell("stream", at(200), at(200)), "another one starts again");
        // Both start again each time the other one does.
        let turns = (300..2000).filter(|&ms| told.may_tell("stream", at(ms), at(ms))).count();
        assert_eq!(turns, 18, "20 in ten seconds");
        assert!(told.may_tell("stream", at(20_000), at(20_000)));
    }

    #[test]
    fn a_player_without_a_title_counts_while_it_plays() {
        let blank = |status| best_info(&HashMap::from([("radio".to_string(), player(status, "", 0))])).map(|i| i.player);
        assert_eq!(blank("Playing").as_deref(), Some("Radio"));
        assert_eq!(blank("Paused"), None);
    }

    #[test]
    fn an_idle_player_does_not_take_the_buttons_from_the_song() {
        let song = Some("Song".to_string());
        assert_eq!(shown(&[("Playing", "Song", 60), ("Playing", "", 0)]), song);
        assert_eq!(shown(&[("Paused", "Song", 60), ("Paused", "", 0)]), song);
        assert_eq!(shown(&[("Paused", "Song", 60), ("Stopped", "", 0)]), song);
        assert_eq!(shown(&[("Paused", "Song", 60), ("Stopped", "Film", 0)]), song);
        assert_eq!(shown(&[("Paused", "Song", 60), ("Playing", "", 0)]).as_deref(), Some("")); // but one that plays does
        assert_eq!(shown(&[("Playing", "Song", 60), ("Playing", "Film", 0)]).as_deref(), Some("Film"));
    }
}
