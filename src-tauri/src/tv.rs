// OmniDeck — streaming apps on the TV itself.
//
// A Linux browser gets 1080p at most from the big streaming services, the TV's own app gets what
// the service has. With `[tv]` set up and "Streaming apps open: on the TV", such a tile opens the
// app on the TV, and the Guide button brings the picture back to this machine.
//
// The way there is Home Assistant's "Android TV Remote" integration: one `remote.…` entity that
// opens links (`remote.turn_on` with an `activity`) and presses keys (`remote.send_command`).
// No HDMI-CEC: most graphics cards do not have it.
//
//   open()      → open the app, and look whether the TV really shows something else now. If not,
//                 the caller starts the tile in the browser as usual.
//   while open  → the pad belongs to the TV (`TvPad`, called from gamepad.rs before anything else
//                 looks at the event). Otherwise it would work OmniDeck, which nobody sees.
//   come_back() → Guide: open the address of our HDMI input. Backing out of the app to the TV's own
//                 home screen does the same, and someone taking the TV's remote is noticed too.
use crate::config::Config;
use reqwest::header::{HeaderValue, AUTHORIZATION};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::Emitter;
use tokio::sync::mpsc;

/// `[tv]` in config.toml. Without an address, a token, an entity and an input there is no TV.
#[derive(Clone, Default, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct TvConfig {
    pub url: String,    // Home Assistant, http(s)://host[:port]
    pub token: String,  // a long-lived access token; blanked over IPC
    pub entity: String, // "remote.living_room_tv", from the Android TV Remote integration
    /// How the TV gets back to this machine: a link to its HDMI input, or the name of a key.
    pub input: String,
    /// Tile id → link to open on the TV, for apps OmniDeck does not know. Empty: never on the TV.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub links: BTreeMap<String, String>,
}

impl TvConfig {
    /// Same posture as Settings::normalize: what does not look right is as good as not there.
    pub fn normalize(&mut self) {
        for s in [&mut self.url, &mut self.token, &mut self.entity, &mut self.input] {
            *s = s.trim().to_string();
        }
        if !self.url.starts_with("https://") && !self.url.starts_with("http://") {
            self.url.clear();
        }
        self.url.truncate(self.url.trim_end_matches('/').len());
        // It becomes part of an address.
        let name = self.entity.strip_prefix("remote.").unwrap_or("");
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') {
            self.entity.clear();
        }
        self.links.retain(|_, link| link.is_empty() || is_link(link));
    }

    pub fn is_set_up(&self) -> bool {
        ![&self.url, &self.token, &self.entity, &self.input].iter().any(|s| s.is_empty())
    }
}

fn is_link(s: &str) -> bool {
    s.contains("://") && !s.contains(char::is_whitespace) && !s.contains(char::is_control)
}

/// A service whose Linux browser version stops at 1080p (or below), and whose TV app has more.
struct Service {
    /// The site of its web tile.
    site: &'static str,
    /// What to open on the TV. Each app claims these addresses itself (the site's assetlinks.json).
    link: &'static str,
    /// How the names of its Android apps start.
    app: &'static str,
}

const SERVICES: [Service; 9] = [
    Service { site: "netflix.com", link: "https://www.netflix.com/title", app: "com.netflix." },
    Service { site: "disneyplus.com", link: "https://www.disneyplus.com", app: "com.disney." },
    Service { site: "max.com", link: "https://play.max.com", app: "com.wbd." },
    Service { site: "hbomax.com", link: "https://play.hbomax.com", app: "com.wbd." },
    Service { site: "hulu.com", link: "https://www.hulu.com", app: "com.hulu." },
    Service { site: "primevideo.com", link: "https://app.primevideo.com", app: "com.amazon.amazonvideo." },
    Service { site: "tv.apple.com", link: "https://tv.apple.com", app: "com.apple.atve." },
    Service { site: "peacocktv.com", link: "https://www.peacocktv.com", app: "com.peacocktv." },
    Service { site: "paramountplus.com", link: "https://www.paramountplus.com", app: "com.cbs." },
];

fn service_of(exec: &[String]) -> Option<&'static Service> {
    let url = exec.iter().find_map(|a| {
        let a = a.strip_prefix("--app=").unwrap_or(a);
        a.strip_prefix("https://").or_else(|| a.strip_prefix("http://"))
    })?;
    let host = url.split(['/', '?', '#', ':']).next()?.to_ascii_lowercase();
    SERVICES.iter().find(|s| host == s.site || host.strip_suffix(s.site).is_some_and(|sub| sub.ends_with('.')))
}

/// What a tile opens on the TV.
#[derive(Debug, PartialEq)]
pub struct OnTv {
    link: String,
    /// How the app's name starts, if we know it.
    app: Option<&'static str>,
}

impl OnTv {
    pub fn link(&self) -> &str { &self.link }
}

/// Where this tile should open instead of here, if the user wants that and there is a TV.
pub fn for_tile(cfg: &Config, tile: &str, exec: &[String]) -> Option<OnTv> {
    if !cfg.settings.streaming_on_tv || !cfg.tv.is_set_up() {
        return None;
    }
    let known = service_of(exec);
    match cfg.tv.links.get(tile) {
        Some(own) if own.is_empty() => None,
        Some(own) => Some(OnTv { link: own.clone(), app: known.map(|s| s.app) }),
        None => known.map(|s| OnTv { link: s.link.into(), app: Some(s.app) }),
    }
}

/// What the TV shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shows {
    pub on: bool,
    /// The app in front. Home Assistant can be told not to ask for it, then there is none.
    pub app: Option<String>,
}

impl Shows {
    fn read(state: &serde_json::Value) -> Result<Self, String> {
        match state["state"].as_str() {
            None | Some("unavailable" | "unknown") => Err("Home Assistant cannot reach the TV".into()),
            Some(s) => Ok(Self {
                on: s == "on",
                app: state["attributes"]["current_activity"].as_str().filter(|a| !a.is_empty()).map(str::to_string),
            }),
        }
    }

    /// The TV's own home screen.
    fn is_launcher(&self) -> bool {
        self.app.as_ref().is_some_and(|a| a.contains("launcher"))
    }
}

/// Is the app open, going by what the TV showed `before` and shows `now`? It may be named in Home
/// Assistant ("Netflix"), so another app than before counts too. The home screen on the way does not.
fn is_open(app: Option<&str>, before: &Shows, now: &Shows) -> bool {
    let Some(shown) = &now.app else { return false };
    app.is_some_and(|a| shown.starts_with(a)) || (now.app != before.app && !now.is_launcher())
}

pub struct Tv {
    cfg: TvConfig,
    auth: HeaderValue,
}

impl Tv {
    pub fn new(cfg: &TvConfig) -> Result<Self, String> {
        if !cfg.is_set_up() {
            return Err("[tv] in config.toml needs url, token, entity and input".into());
        }
        let mut auth = HeaderValue::from_str(&format!("Bearer {}", cfg.token)).map_err(|_| "the Home Assistant token has a character that cannot be in one")?;
        auth.set_sensitive(true);
        Ok(Self { cfg: cfg.clone(), auth })
    }

    /// One request. The address is the user's own, and the token stays with it: no redirects.
    async fn ask(&self, path: &str, body: Option<serde_json::Value>) -> Result<Vec<u8>, String> {
        let url = format!("{}/api/{path}", self.cfg.url);
        let client = crate::http::no_redirects();
        let req = match &body {
            Some(b) => client.post(url).json(b),
            None => client.get(url),
        };
        let answer = req.header(AUTHORIZATION, &self.auth).timeout(Duration::from_secs(4)).send().await.map_err(|e| {
            // reqwest's own text is the whole address and no reason.
            if e.is_timeout() { "Home Assistant does not answer" } else { "can't connect to Home Assistant" }
        })?;
        match answer.status().as_u16() {
            200..=299 => answer.bytes().await.map(|b| b.to_vec()).map_err(|_| "Home Assistant stopped answering".into()),
            300..=399 => Err("Home Assistant answers from another address. Put that one in [tv] url".into()),
            401 | 403 => Err("Home Assistant does not accept the token".into()),
            404 => Err(format!("Home Assistant does not know {}", self.cfg.entity)),
            other => Err(format!("Home Assistant answers with error {other}")),
        }
    }

    pub async fn shows(&self) -> Result<Shows, String> {
        let state = self.ask(&format!("states/{}", self.cfg.entity), None).await?;
        Shows::read(&serde_json::from_slice(&state).map_err(|_| "Home Assistant's answer is not one")?)
    }

    pub async fn open_link(&self, link: &str) -> Result<(), String> {
        self.ask("services/remote/turn_on", Some(serde_json::json!({ "entity_id": self.cfg.entity, "activity": link }))).await.map(drop)
    }

    async fn key(&self, key: &str) -> Result<(), String> {
        // Without `delay_secs` Home Assistant waits 0.4 s after every key.
        let body = serde_json::json!({ "entity_id": self.cfg.entity, "command": key, "delay_secs": 0 });
        self.ask("services/remote/send_command", Some(body)).await.map(drop)
    }

    /// Back to our input. Ok(false): the TV was asked and still shows what it `showed`.
    pub async fn to_our_input(&self, showed: &Shows) -> Result<bool, String> {
        for _ in 0..2 {
            if is_link(&self.cfg.input) { self.open_link(&self.cfg.input).await? } else { self.key(&self.cfg.input).await? }
            if showed.app.is_none() {
                return Ok(true); // it does not say what it shows
            }
            for _ in 0..8 {
                tokio::time::sleep(Duration::from_millis(250)).await;
                if self.shows().await?.app != showed.app {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
}

enum Msg {
    Key(&'static str),
    Back,
}

/// The TV shows one of its apps, opened from here, so the pad is the TV's remote.
static ACTIVE: AtomicBool = AtomicBool::new(false);
static SESSION: Mutex<Option<mpsc::UnboundedSender<Msg>>> = Mutex::new(None);
/// Keys on their way. A held direction sends the next one only when there are none.
static WAITING: AtomicUsize = AtomicUsize::new(0);

pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

fn send(msg: Msg) -> bool {
    let key = matches!(msg, Msg::Key(_));
    let sent = active() && crate::sync::lock_or_recover(&SESSION, "tv").as_ref().is_some_and(|tx| tx.send(msg).is_ok());
    if sent && key {
        WAITING.fetch_add(1, Ordering::Relaxed);
    }
    sent
}

/// The Guide button. False if the TV shows none of our apps, then it has its usual meaning.
pub fn come_back() -> bool {
    send(Msg::Back)
}

/// A press that did not come from a pad of this machine (the phone remote). True if it was for the TV.
pub fn press(code: &str) -> bool {
    active() && { if let Some(key) = key_for(code) { send(Msg::Key(key)); } true }
}

/// Open `what` on the TV and hand it the pad. An error means that the TV still shows us.
pub async fn open(app: &tauri::AppHandle, cfg: &TvConfig, what: OnTv) -> Result<(), String> {
    let tv = Tv::new(cfg)?;
    let before = tv.shows().await?;
    tv.open_link(&what.link).await?;
    let mut now = before.clone();
    if before.app.is_some() {
        let asked = Instant::now();
        while !is_open(what.app, &before, &now) {
            if asked.elapsed() > Duration::from_secs(6) {
                // Maybe it is only slow: then it must not cover the browser in a moment.
                let _ = tv.to_our_input(&Shows::default()).await;
                return Err("the TV did not open the app. Is it installed there?".into());
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
            now = tv.shows().await.unwrap_or(now);
        }
    }
    tracing::info!("tv: {} is open ({:?} -> {:?}), the pad is its remote", what.link, before.app, now.app);
    // It was open already, or Home Assistant is behind: then nobody knows what our input is called.
    let before = if before.app == now.app { Shows::default() } else { before };
    let (tx, rx) = mpsc::unbounded_channel();
    *crate::sync::lock_or_recover(&SESSION, "tv") = Some(tx);
    WAITING.store(0, Ordering::Relaxed);
    ACTIVE.store(true, Ordering::Relaxed);
    let _ = app.emit("tv-mode", true);
    tauri::async_runtime::spawn(session(app.clone(), tv, before, now, rx));
    Ok(())
}

/// How long after Back the TV's home screen means "I am done" and not "I want to go there".
const AFTER_BACK: Duration = Duration::from_secs(10);

/// Does the TV show our input again, or nothing at all?
fn is_over(before: &Shows, now: &Shows) -> bool {
    !now.on || (now.app.is_some() && now.app == before.app)
}

async fn session(app: tauri::AppHandle, tv: Tv, before: Shows, mut now: Shows, mut rx: mpsc::UnboundedReceiver<Msg>) {
    let mut look = tokio::time::interval(Duration::from_secs(2));
    look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut backed_out: Option<Instant> = None;
    loop {
        let back = tokio::select! {
            biased;
            msg = rx.recv() => match msg {
                None => break,
                Some(Msg::Back) => true,
                Some(Msg::Key(key)) => {
                    if key == "BACK" { backed_out = Some(Instant::now()); }
                    if let Err(e) = tv.key(key).await { tracing::warn!("tv: {key}: {e}"); }
                    WAITING.fetch_sub(1, Ordering::Relaxed);
                    false
                }
            },
            _ = look.tick() => match tv.shows().await {
                Ok(s) => {
                    now = s;
                    if is_over(&before, &now) {
                        tracing::info!("tv: shows {:?} again without us", now.app);
                        break;
                    }
                    now.is_launcher() && backed_out.is_some_and(|t| t.elapsed() < AFTER_BACK)
                }
                Err(e) => { tracing::debug!("tv: {e}"); false }
            },
        };
        if !back { continue; }
        match tv.to_our_input(&now).await {
            Ok(true) => { tracing::info!("tv: back on our input"); break; }
            // The pad stays with the TV, so Guide can be pressed again.
            Ok(false) => tracing::warn!("tv: still shows {:?}", now.app),
            Err(e) => {
                // Only the TV's own remote helps now, and then the pad has to work here.
                tracing::warn!("tv: could not switch back: {e}");
                let _ = app.emit("launch-note", format!("The TV could not be switched back: {e}"));
                break;
            }
        }
        // Presses from while it did not react: another Guide press would be answered twice.
        backed_out = None;
        while let Ok(msg) = rx.try_recv() {
            if matches!(msg, Msg::Key(_)) { WAITING.fetch_sub(1, Ordering::Relaxed); }
        }
    }
    ACTIVE.store(false, Ordering::Relaxed);
    *crate::sync::lock_or_recover(&SESSION, "tv") = None;
    crate::gamepad::notify_activity(); // wake the screensaver
    let _ = app.emit("tv-mode", false);
}

/// The TV's key for a button, by gilrs's name. The same places as in an app on this machine
/// (navpad.rs) where the TV has such a key.
fn key_for(code: &str) -> Option<&'static str> {
    Some(match code {
        "DPadUp" => "DPAD_UP",
        "DPadDown" => "DPAD_DOWN",
        "DPadLeft" => "DPAD_LEFT",
        "DPadRight" => "DPAD_RIGHT",
        "South" => "DPAD_CENTER",
        "East" => "BACK",
        "North" => "MEDIA_PLAY_PAUSE",
        "Start" => "MENU",
        "LeftTrigger" => "MEDIA_REWIND",
        "RightTrigger" => "MEDIA_FAST_FORWARD",
        "LeftTrigger2" => "VOLUME_DOWN",
        "RightTrigger2" => "VOLUME_UP",
        _ => return None,
    })
}

/// Keys that come again while held.
fn repeats(key: &str) -> bool {
    matches!(key, "DPAD_UP" | "DPAD_DOWN" | "DPAD_LEFT" | "DPAD_RIGHT" | "VOLUME_DOWN" | "VOLUME_UP")
}

const REPEAT_FIRST: Duration = Duration::from_millis(400);
const REPEAT_NEXT: Duration = Duration::from_millis(130);
/// Where a stick starts and stops to count as a direction (navpad.rs has the same).
const ENGAGE: f32 = 0.55;
const RELEASE: f32 = 0.35;

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Button(gilrs::Button),
    Stick(&'static str),
}

/// The pad as the TV's remote: what is held down, and when it comes again.
#[derive(Default)]
pub struct TvPad {
    held: Vec<(Source, &'static str, Option<Instant>)>,
}

impl TvPad {
    /// Take the event if the TV has the pad. The release of something pressed before that is left to
    /// whoever saw the press.
    pub fn handle(&mut self, event: &gilrs::EventType) -> bool {
        if !active() {
            self.held.clear();
            return false;
        }
        self.event(event, Instant::now(), &mut |key| { send(Msg::Key(key)); })
    }

    pub fn tick(&mut self) {
        if !active() {
            self.held.clear();
        } else if WAITING.load(Ordering::Relaxed) == 0 {
            self.again(Instant::now(), &mut |key| { send(Msg::Key(key)); });
        }
    }

    fn event(&mut self, event: &gilrs::EventType, now: Instant, out: &mut dyn FnMut(&'static str)) -> bool {
        use gilrs::{Axis, EventType as E};
        match *event {
            E::ButtonPressed(b, _) => {
                if let Some(key) = key_for(&format!("{b:?}")) { self.down(Source::Button(b), key, now, out); }
                true
            }
            E::ButtonReleased(b, _) => self.up(Source::Button(b)),
            E::AxisChanged(axis @ (Axis::LeftStickX | Axis::LeftStickY), v, _) => {
                let (neg, pos) = if axis == Axis::LeftStickX { ("DPAD_LEFT", "DPAD_RIGHT") } else { ("DPAD_DOWN", "DPAD_UP") };
                let mut was_held = false;
                for (key, v) in [(neg, -v), (pos, v)] {
                    let held = self.held.iter().any(|h| h.0 == Source::Stick(key));
                    was_held |= held;
                    if !held && v > ENGAGE { self.down(Source::Stick(key), key, now, out); }
                    if held && v < RELEASE { self.up(Source::Stick(key)); }
                }
                // A stick on its way back to the middle was the page's.
                was_held || v.abs() > RELEASE
            }
            E::Connected | E::Disconnected => { self.held.clear(); false }
            E::ButtonChanged(_, v, _) | E::AxisChanged(_, v, _) => v != 0.0,
            _ => true,
        }
    }

    fn down(&mut self, from: Source, key: &'static str, now: Instant, out: &mut dyn FnMut(&'static str)) {
        self.up(from);
        out(key);
        self.held.push((from, key, repeats(key).then(|| now + REPEAT_FIRST)));
    }

    fn up(&mut self, from: Source) -> bool {
        let before = self.held.len();
        self.held.retain(|h| h.0 != from);
        self.held.len() != before
    }

    fn again(&mut self, now: Instant, out: &mut dyn FnMut(&'static str)) {
        // One at a time: the next waits for this one's answer.
        if let Some((_, key, next)) = self.held.iter_mut().rev().find(|h| h.2.is_some_and(|t| t <= now)) {
            out(key);
            *next = Some(now + REPEAT_NEXT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    fn set_up() -> Config {
        let mut c = Config::default();
        c.settings.streaming_on_tv = true;
        c.tv = TvConfig {
            url: "http://ha.home:8123".into(),
            token: "t".into(),
            entity: "remote.tv".into(),
            input: "content://hdmi/2".into(),
            links: BTreeMap::new(),
        };
        c
    }
    fn web(url: &str) -> Vec<String> { vec!["BROWSER".into(), format!("--app={url}")] }
    fn shows(app: &str) -> Shows { Shows { on: true, app: Some(app.into()) } }

    #[test]
    fn streaming_sites_open_on_the_tv_and_others_do_not() {
        let c = set_up();
        let link = |url: &str| for_tile(&c, "x", &web(url)).map(|t| t.link);
        assert_eq!(link("https://www.netflix.com").as_deref(), Some("https://www.netflix.com/title"));
        assert_eq!(link("https://www.netflix.com/browse?x=1").as_deref(), Some("https://www.netflix.com/title"));
        assert_eq!(link("https://play.max.com").as_deref(), Some("https://play.max.com"));
        assert_eq!(link("https://tv.apple.com/us").as_deref(), Some("https://tv.apple.com"));
        for no in ["https://www.youtube.com", "https://climax.com", "https://netflix.com.evil.org", "https://music.apple.com", "https://a.b/?u=netflix.com"] {
            assert_eq!(link(no), None, "{no}");
        }
        assert_eq!(for_tile(&c, "x", &["steam".into()]), None);
        // Every 1080p service of the catalog is known. YouTube, Twitch and the like have more in a browser.
        let known: Vec<_> = crate::apps::catalog().into_iter().filter(|a| service_of(&a.exec).is_some()).map(|a| a.id).collect();
        assert_eq!(known, ["netflix", "disney", "max", "hulu", "prime", "appletv", "peacock", "paramount"]);
    }

    #[test]
    fn the_switch_the_set_up_and_own_links_decide() {
        let netflix = web("https://www.netflix.com");
        let mut c = set_up();
        c.tv.links.insert("netflix".into(), String::new());
        c.tv.links.insert("plex".into(), "plex://".into());
        assert_eq!(for_tile(&c, "netflix", &netflix), None, "an empty link keeps the tile here");
        assert!(for_tile(&c, "netflix-2", &netflix).is_some());
        assert_eq!(for_tile(&c, "plex", &["plex-desktop".into()]), Some(OnTv { link: "plex://".into(), app: None }));
        c.settings.streaming_on_tv = false;
        assert_eq!(for_tile(&c, "netflix-2", &netflix), None);
        for clear in [|t: &mut TvConfig| t.url.clear(), |t: &mut TvConfig| t.token.clear(), |t: &mut TvConfig| t.entity.clear(), |t: &mut TvConfig| t.input.clear()] {
            let mut c = set_up();
            clear(&mut c.tv);
            assert!(!c.tv.is_set_up());
            assert_eq!(for_tile(&c, "x", &netflix), None);
        }
    }

    #[test]
    fn what_does_not_look_right_is_dropped() {
        let mut t = set_up().tv;
        t.url = " https://ha.home/ ".into();
        t.links.insert("a".into(), "not a link".into());
        t.links.insert("b".into(), "app://x".into());
        t.normalize();
        assert_eq!((t.url.as_str(), t.entity.as_str()), ("https://ha.home", "remote.tv"));
        assert_eq!(t.links.keys().collect::<Vec<_>>(), ["b"]);
        for bad in ["light.tv", "remote.", "remote.a/../../config", "remote.TV"] {
            t.entity = bad.into();
            t.normalize();
            assert_eq!(t.entity, "", "{bad}");
        }
        t.url = "ha.home:8123".into();
        t.normalize();
        assert_eq!(t.url, "");
    }

    #[test]
    fn open_means_the_tv_shows_something_new() {
        let hdmi = shows("com.tcl.tv");
        let app = Some("com.netflix.");
        assert!(is_open(app, &hdmi, &shows("com.netflix.ninja")));
        assert!(is_open(app, &hdmi, &shows("Netflix")), "named in Home Assistant");
        assert!(is_open(app, &shows("com.netflix.ninja"), &shows("com.netflix.ninja")), "it was open");
        assert!(!is_open(app, &hdmi, &hdmi));
        assert!(!is_open(app, &hdmi, &shows("com.google.android.apps.tv.launcherx")), "on the way");
        assert!(!is_open(app, &hdmi, &Shows { on: true, app: None }));

        assert!(is_over(&hdmi, &hdmi));
        assert!(is_over(&hdmi, &Shows { on: false, app: Some("com.netflix.ninja".into()) }));
        assert!(!is_over(&hdmi, &shows("com.netflix.ninja")));
        let silent = Shows { on: true, app: None };
        assert!(!is_over(&silent, &silent), "a TV that never says what it shows");
    }

    #[test]
    fn reads_the_state_of_the_entity() {
        let read = |s: &str| Shows::read(&serde_json::from_str(s).unwrap());
        assert_eq!(read(r#"{"state":"on","attributes":{"current_activity":"com.tcl.tv"}}"#), Ok(shows("com.tcl.tv")));
        assert_eq!(read(r#"{"state":"off","attributes":{"current_activity":""}}"#), Ok(Shows::default()));
        assert!(read(r#"{"state":"unavailable","attributes":{}}"#).is_err());
        assert!(read("[]").is_err());
    }

    /// Needs real event codes, which gilrs only makes from a device: `down`, `up` and `again` are
    /// what the events end in.
    #[test]
    fn a_held_direction_comes_again_and_a_held_ok_does_not() {
        let mut pad = TvPad::default();
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let sent = std::cell::RefCell::new(Vec::new());
        let mut out = |k| sent.borrow_mut().push(k);
        let (down, ok) = (Source::Button(gilrs::Button::DPadDown), Source::Button(gilrs::Button::South));
        pad.down(down, "DPAD_DOWN", t0, &mut out);
        pad.again(ms(399), &mut out);
        assert_eq!(*sent.borrow(), ["DPAD_DOWN"]);
        pad.again(ms(400), &mut out);
        pad.again(ms(401), &mut out);
        pad.again(ms(530), &mut out);
        assert_eq!(sent.borrow().len(), 3);
        assert!(pad.up(down));
        assert!(!pad.up(down), "a release nobody here saw the press of");
        pad.down(ok, "DPAD_CENTER", ms(600), &mut out);
        pad.again(ms(5000), &mut out);
        assert_eq!(*sent.borrow(), ["DPAD_DOWN", "DPAD_DOWN", "DPAD_DOWN", "DPAD_CENTER"]);
    }

    #[test]
    fn nothing_is_taken_while_the_tv_has_no_app_of_ours() {
        assert!(!active());
        assert!(!come_back());
        assert!(!press("South"));
    }

    /// A stand-in Home Assistant: answers each request in turn and returns what it was asked.
    fn stand_in(answers: Vec<(u16, &'static str)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let asked = std::thread::spawn(move || answers.into_iter().map(|(code, body)| {
            let (mut s, _) = l.accept().unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = s.read(&mut buf).unwrap();
                got.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&got).to_string();
                let Some((head, rest)) = text.split_once("\r\n\r\n") else { continue };
                let len = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length: ").map(|n| n.parse::<usize>().unwrap()));
                if n == 0 || rest.len() >= len.unwrap_or(0) { break; }
            }
            write!(s, "HTTP/1.1 {code} X\r\nLocation: http://127.0.0.1:1/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            String::from_utf8_lossy(&got).to_string()
        }).collect());
        (url, asked)
    }

    #[test]
    fn talks_to_home_assistant_and_back_is_checked() {
        const NETFLIX: &str = r#"{"state":"on","attributes":{"current_activity":"com.netflix.ninja"}}"#;
        const HDMI: &str = r#"{"state":"on","attributes":{"current_activity":"com.tcl.tv"}}"#;
        let (url, asked) = stand_in(vec![(200, "[]"), (200, NETFLIX), (200, HDMI), (200, "[]")]);
        let tv = Tv::new(&TvConfig { url, ..set_up().tv }).unwrap();
        tauri::async_runtime::block_on(async {
            assert_eq!(tv.to_our_input(&shows("com.netflix.ninja")).await, Ok(true));
            tv.key("DPAD_UP").await.unwrap();
        });
        let asked = asked.join().unwrap();
        assert!(asked[0].starts_with("POST /api/services/remote/turn_on ") && asked[0].contains(r#""activity":"content://hdmi/2""#), "{}", asked[0]);
        assert!(asked[0].to_ascii_lowercase().contains("authorization: bearer t\r\n"));
        assert!(asked[1].starts_with("GET /api/states/remote.tv "));
        assert!(asked[3].starts_with("POST /api/services/remote/send_command ") && asked[3].contains(r#""delay_secs":0"#), "{}", asked[3]);
    }

    /// The reason is for the TV screen: no address, no token. And the token follows no redirect.
    #[test]
    fn says_what_is_wrong_without_the_token() {
        for (code, part) in [(401, "token"), (404, "remote.tv"), (302, "another address"), (500, "500")] {
            let (url, asked) = stand_in(vec![(code, "")]);
            let tv = Tv::new(&TvConfig { url, token: "very-secret".into(), ..set_up().tv }).unwrap();
            let e = tauri::async_runtime::block_on(tv.shows()).unwrap_err();
            assert!(e.contains(part) && !e.contains("very-secret"), "{code}: {e}");
            asked.join().unwrap();
        }
        let e = Tv::new(&TvConfig { token: "a\nb".into(), ..set_up().tv }).err().unwrap();
        assert!(!e.contains("a\nb"));
    }
}
