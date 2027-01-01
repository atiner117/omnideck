// OmniDeck — session app switcher: hide/show launched apps instead of killing them.
//
// Gamescope (steamcompmgr) ignores `_NET_ACTIVE_WINDOW` and the `GAMESCOPECTRL_BASELAYER_APPID`
// root property for plain (non-STEAM_GAME) windows — verified live on the M2 host — but its
// focus does follow window *mapping*: unmap the launched app's toplevels and focus falls back
// to OmniDeck; map them again and the newest window retakes focus. So the switcher primitive
// is unmap/show: the app's process keeps running (audio keeps playing — hide YouTube Music,
// browse the dashboard, bring it back), which is what "switch" should mean on a console.
//
// Refinement (couch test 2026-07-09): "keeps running" is only a feature while you can HEAR
// it. A hidden app that is silent — a PWA still spinning a software renderer, a paused
// video — kept burning real watts (~300 W measured) behind the dashboard. So on hide, any
// hidden process group WITHOUT an active (uncorked) audio stream is SIGSTOPped, and every
// stopped group is SIGCONTed on re-show; return_home() CONTs before TERM so close works on
// frozen groups too. Music apps are never frozen — the audio check is the policy. A film from the
// Media Library is paused in its player first (film.rs), so it does not go on unseen.
//
// Ownership: only windows whose process belongs to one of our launched process groups
// (watchdog::live_groups; every launch is a group leader), or descends from one, are ever
// hidden or frozen — never OmniDeck's own window, gamescope's internals, or a Steam game's
// (Steam has gamescope's native focus-return path). "Steam's" is decided by the window, not the process: when the Steam
// client itself is a launched tile (`steam://open/bigpicture`) it is a child of ours, and
// every game it starts shares that process group — pid ownership alone would make Big
// Picture AND the game "ours" (navpad driving a game with arrow keys/mouse, a Guide tap
// SIGSTOPping the whole Steam tree). Any window carrying the STEAM_GAME atom is therefore
// never owned, whatever its pid. See any_app_visible() for the related front-ness rule.
//
// "Its process" is what the X server knows (`window_pid`), not what the window says: an app in
// a container (Flatpak, Proton) states a pid from inside it, and some state none.
//
// Guide always reaches Home, though: over a window that is nobody's, OmniDeck comes to the
// front and remembers it, and the next tap goes back (`FOREIGN`). A running Steam game is such
// a window. It is never hidden or unmapped to make room; it only gets covered, and it
// has a card in the overview. What OmniDeck does by itself (the guards) never covers a game.
//
// A game is paused while Home is in front of it, however it was started (`pause.rs`).
use crate::watchdog::SteamGame;
use std::sync::Mutex;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ClientMessageEvent, ConnectionExt, EventMask, MapState, Window, WindowClass};
use x11rb::rust_connection::RustConnection;

/// Windows we unmapped on the last "hide" — remapped on the next toggle.
static HIDDEN: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// What was in front last, newest first: groups, and the windows of theirs that were. Intersect
/// with live apps at use.
static RECENT: Mutex<Vec<Seen>> = Mutex::new(Vec::new());
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seen { Group(u32), Window(Window) }
fn remember(seen: Seen) {
    let mut recent = crate::sync::lock_or_recover(&RECENT, "switcher.RECENT");
    recent.retain(|&s| s != seen);
    recent.insert(0, seen);
    recent.truncate(200); // windows are not forgotten when they close
}
fn remember_group(group: u32) {
    if let Some(f) = crate::sync::lock_or_recover(&FOREIGN, "switcher.FOREIGN").as_mut() {
        (f.newest, f.under_overview) = (false, false);
    }
    remember(Seen::Group(group));
}
/// Everything the overview has a card for: launched apps, and running Steam games that have a
/// window. Web tiles that share one browser have a card each. Most recently used first. Not for
/// the UI thread: it scans /proc and asks X.
pub fn recent_apps() -> Vec<crate::watchdog::LiveApp> {
    let mut apps = crate::watchdog::live_apps();
    if session_ok() {
        apps = apps.into_iter().flat_map(cards_of).collect();
        let games = crate::watchdog::steam_games();
        let shown = |g: &SteamGame| with_x11(|conn, root| steam_game_window(conn, root, g)).flatten().is_some();
        apps.extend(games.iter().filter(|g| shown(g)).map(crate::watchdog::steam_card));
    }
    let recent = crate::sync::lock_or_recover(&RECENT, "switcher.RECENT");
    newest_first(apps, &recent)
}

fn newest_first(apps: Vec<crate::watchdog::LiveApp>, recent: &[Seen]) -> Vec<crate::watchdog::LiveApp> {
    let at = |seen| recent.iter().position(|&s| s == seen).unwrap_or(usize::MAX);
    let window = |a: &crate::watchdog::LiveApp| a.window.map_or(usize::MAX, |w| at(Seen::Window(w)));
    let rank = |a: &crate::watchdog::LiveApp| {
        // Of several cards of one browser, only the one that was in front last is as recent as
        // the browser is.
        let first = apps.iter().filter(|b| b.group == a.group).min_by_key(|b| window(b));
        if first.is_none_or(|f| f.window == a.window) { at(Seen::Group(a.group)).min(window(a)) } else { window(a) }
    };
    let mut ranked: Vec<_> = apps.iter().map(|a| (rank(a), a.clone())).collect();
    ranked.sort_by_key(|(rank, _)| *rank);
    let known = ranked.iter().take_while(|(rank, _)| *rank != usize::MAX).count();
    ranked[known..].reverse(); // never in front: the one started last
    ranked.into_iter().map(|(_, app)| app).collect()
}

/// A tile that opened a window in a browser. All of them share one browser process, that of the
/// first one: the others only ask it for a window and exit, so nothing in `LIVE_GROUPS` is theirs.
#[derive(Clone)]
struct WebTile {
    id: Option<String>,
    name: String,
    program: String,
    /// WM_CLASS instance of its `--app` window. None: the browser's normal windows.
    window: Option<String>,
}

/// The web tiles that are open or opening, the last started one last.
static WEB_TILES: Mutex<Vec<WebTile>> = Mutex::new(Vec::new());

/// The tile that `exec` opens a browser window for. Not with Firefox: its windows do not say
/// which page they were opened for.
fn web_tile(id: Option<&str>, name: &str, exec: &[String]) -> Option<WebTile> {
    let program = program(exec).filter(|p| crate::apps::is_chromium(p))?.to_string();
    let window = exec.iter().find_map(|a| a.strip_prefix("--app=")).and_then(web_app_instance);
    Some(WebTile { id: id.map(str::to_string), name: name.to_string(), program, window })
}

/// Which tile a window of `program` belongs to, by its name: that page's, or None for the normal
/// browser windows, also one that a page opened.
fn page_window(tiles: &[WebTile], program: &str, instance: Option<&str>) -> Option<String> {
    tiles.iter().filter(|t| t.program == program).filter_map(|t| t.window.as_deref())
        .find(|w| Some(*w) == instance).map(str::to_string)
}

/// The cards of one launched app: one, unless it is a browser with the windows of several tiles.
fn cards_of(app: crate::watchdog::LiveApp) -> Vec<crate::watchdog::LiveApp> {
    let tiles = crate::sync::lock_or_recover(&WEB_TILES, "switcher.WEB_TILES").clone();
    if !program(&app.exec).is_some_and(crate::apps::is_chromium) { return vec![app]; }
    let wins = with_x11(|conn, root| {
        app_windows(conn, root, app.group).into_iter().filter(|&w| !is_popup(conn, w))
            .map(|w| (w, wm_instance(conn, w))).collect::<Vec<_>>()
    }).unwrap_or_default();
    split_by_window(app, &wins, &tiles)
}

/// The launch ids that the player of process `pid` belongs to, and whether that is sure: its app's. To
/// the system a browser is one player, so if several tiles are open in it, the one that plays `song`
/// (see `page_that_plays`), or all of them if nothing tells. Not knowing the process, it can be any.
pub(crate) fn launch_ids_of(pid: Option<u32>, song: &str, playing: bool) -> (Vec<String>, bool) {
    let ids = |cards: Vec<crate::watchdog::LiveApp>| cards.into_iter().filter_map(|a| a.id).collect::<Vec<_>>();
    let live = crate::watchdog::live_apps();
    let Some(pid) = pid else { return (ids(live), true) };
    let groups: Vec<u32> = live.iter().map(|a| a.group).collect();
    let Some(group) = owning_group(pid, &groups) else { return (Vec::new(), true) };
    let mut cards = live.into_iter().find(|a| a.group == group).map(cards_of).unwrap_or_default();
    if cards.len() < 2 { return (ids(cards), true); }
    let (titles, front) = with_x11(|conn, root| {
        let titles = cards.iter().map(|c| c.window.and_then(|w| title_of(conn, w)).unwrap_or_default()).collect::<Vec<_>>();
        (titles, gamescope_focused_window(conn, root))
    }).unwrap_or_default();
    let pages: Vec<(Window, &str)> = cards.iter().zip(&titles).map(|(c, t)| (c.window.unwrap_or(0), t.as_str())).collect();
    let mut playing_pages = crate::sync::lock_or_recover(&PLAYING_PAGES, "switcher.PLAYING_PAGES");
    playing_pages.retain(|(g, _)| groups.contains(g));
    let before = playing_pages.iter().position(|(g, _)| *g == group).map(|i| playing_pages.remove(i).1);
    let Some(page) = page_that_plays(&pages, song, playing, front, before) else { return (ids(cards), false) };
    let (win, sure) = (page.window, page.sure);
    playing_pages.push((group, page));
    cards.retain(|c| c.window == Some(win));
    (ids(cards), sure)
}

/// The window whose page a browser's player means.
#[derive(Clone, Debug, PartialEq)]
struct PlayingPage {
    window: Window,
    song: String,
    /// Its title named the song. Only the window in front, otherwise.
    sure: bool,
}

/// By the browser's process group.
static PLAYING_PAGES: Mutex<Vec<(u32, PlayingPage)>> = Mutex::new(Vec::new());

/// Which of `pages` (window, title) plays `song`: the one that names it in its title, as nearly all do
/// while they play. Without that, a page that starts to play is in front. It keeps the song then: many
/// take it out of the title when they are paused, and another page comes in front without playing.
fn page_that_plays(pages: &[(Window, &str)], song: &str, playing: bool, front: Option<Window>, before: Option<PlayingPage>) -> Option<PlayingPage> {
    let before = before.filter(|b| pages.iter().any(|(w, _)| *w == b.window));
    let same = before.clone().filter(|b| b.song == song);
    let page = |window, sure| PlayingPage { window, song: song.to_string(), sure };
    let mut named = pages.iter().filter(|(_, title)| names(title, song));
    let only = match (named.next(), named.next()) { (Some((window, _)), None) => Some(*window), _ => None };
    // Paused, it keeps the song (see above), and the other title may have the word in it by chance. But
    // while it plays, one page alone naming it is the one: the same song was started over there.
    if let Some(b) = same.clone().filter(|b| b.sure && !(playing && only.is_some())) {
        // Playing without its name in the title: it may have gone over already, and that title is late.
        let named = pages.iter().any(|(w, title)| *w == b.window && names(title, song));
        return Some(PlayingPage { sure: named || !playing, ..b });
    }
    if let Some(window) = only { return Some(page(window, true)); }
    let front = front.filter(|f| playing && pages.iter().any(|(w, _)| w == f)).map(|w| page(w, false));
    same.or(front).or(before.map(|b| page(b.window, false)))
}

/// Does `title` have `song` in it, as whole words?
fn names(title: &str, song: &str) -> bool {
    !song.is_empty() && title.match_indices(song).any(|(at, _)| {
        !title[..at].ends_with(char::is_alphanumeric) && !title[at + song.len()..].starts_with(char::is_alphanumeric)
    })
}

fn title_of(conn: &RustConnection, win: Window) -> Option<String> {
    let atom = conn.intern_atom(false, b"_NET_WM_NAME").ok()?.reply().ok()?.atom;
    let prop = conn.get_property(false, win, atom, AtomEnum::ANY, 0, 1024).ok()?.reply().ok()?;
    Some(String::from_utf8_lossy(&prop.value).into_owned())
}

/// `wins`: the browser's windows with their names, the one in front last first.
fn split_by_window(app: crate::watchdog::LiveApp, wins: &[(Window, Option<String>)], tiles: &[WebTile]) -> Vec<crate::watchdog::LiveApp> {
    let Some(program) = program(&app.exec).map(str::to_string) else { return vec![app] };
    let mut pages: Vec<(Option<String>, Window)> = Vec::new();
    for (win, instance) in wins {
        let page = page_window(tiles, &program, instance.as_deref());
        if !pages.iter().any(|(p, _)| *p == page) { pages.push((page, *win)); }
    }
    if pages.is_empty() { return vec![app]; } // still starting
    pages.into_iter().map(|(page, win)| {
        let tile = tiles.iter().rev().find(|t| t.program == program && t.window == page);
        let (name, id) = match tile {
            Some(t) => (t.name.clone(), t.id.clone()),
            // A normal window that no tile asked for, or a browser with only that.
            None if page_of(&app.exec).is_none() => (app.name.clone(), app.id.clone()),
            None => (crate::apps::browser_name(&program), None),
        };
        crate::watchdog::LiveApp { name, id, window: Some(win), ..app.clone() }
    }).collect()
}

/// Is launch `id` a web tile whose window is being followed? Then its end is reported from there.
pub(crate) fn web_tile_followed(id: &str) -> bool {
    crate::sync::lock_or_recover(&WEB_TILES, "switcher.WEB_TILES").iter().any(|t| t.id.as_deref() == Some(id))
}

/// Before `exec` is started: note its tile, if it is a web tile. Pass the result to `follow_web_tile`.
pub(crate) fn note_web_tile(id: Option<&str>, name: &str, exec: &[String]) -> bool {
    let Some(tile) = web_tile(id, name, exec).filter(|_| session_ok()) else { return false };
    crate::sync::lock_or_recover(&WEB_TILES, "switcher.WEB_TILES").push(tile);
    true
}

pub(crate) fn forget_web_tile(id: Option<&str>) {
    let mut tiles = crate::sync::lock_or_recover(&WEB_TILES, "switcher.WEB_TILES");
    if let Some(at) = tiles.iter().rposition(|t| t.id.as_deref() == id) { tiles.remove(at); }
}

/// The web tile of launch `id`, started as `group`, lasts as long as its window: call `ended` then.
/// The browser goes on while another tile has a window in it.
pub(crate) fn follow_web_tile(id: Option<String>, group: u32, exec: Vec<String>, ended: impl FnOnce() + Send + 'static) {
    const FIRST_WINDOW: std::time::Duration = std::time::Duration::from_secs(40);
    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        let page = web_tile(None, "", &exec).and_then(|t| t.window);
        let (mut seen, mut missing) = (false, 0);
        // A window can be missing for a moment while the page replaces it.
        while missing < 3 {
            std::thread::sleep(std::time::Duration::from_millis(if seen && missing == 0 { 1000 } else { 500 }));
            let browsers = same_program(&exec);
            let open = browsers.iter().flat_map(|b| cards_of(b.clone())).any(|card| {
                let tiles = crate::sync::lock_or_recover(&WEB_TILES, "switcher.WEB_TILES");
                card.window.is_some() && card_page(&tiles, &card) == Some(page.clone())
            });
            if open { (seen, missing) = (true, 0); continue; }
            let opening = !seen && (browsers.iter().any(|b| b.group == group) || start.elapsed() < FIRST_WINDOW);
            if !opening || browsers.is_empty() { missing += 1; }
        }
        forget_web_tile(id.as_deref());
        ended();
    });
}

/// The page of `card`, as `page_window` says it. The outer None: the window is gone.
fn card_page(tiles: &[WebTile], card: &crate::watchdog::LiveApp) -> Option<Option<String>> {
    let program = program(&card.exec)?;
    let instance = with_x11(|conn, _| wm_instance(conn, card.window?)).flatten()?;
    Some(page_window(tiles, program, Some(&instance)))
}

/// Bring a card's app to the front, and of a shared browser the card's own window.
pub fn show_card(group: u32, window: Option<u32>) -> bool {
    let Some(win) = window else { return show_group(group) };
    let transition = deliberate();
    if !with_x11(|conn, root| windows_of_group(conn, root, group).contains(&win)).unwrap_or(false) { return false; }
    show_window_locked(group, win, transition.gen)
}

/// Close a card's app. Of a browser that other tiles have windows in, only this card's: ask them
/// to close, as their ✕ would.
pub fn close_card(group: u32, window: Option<u32>) -> bool {
    let others = || recent_apps().iter().any(|a| a.group == group && a.window != window);
    let Some(win) = window.filter(|_| others()) else { return crate::watchdog::close_group(group) };
    let tiles = crate::sync::lock_or_recover(&WEB_TILES, "switcher.WEB_TILES").clone();
    let program = crate::watchdog::live_apps().iter().find(|a| a.group == group).and_then(|a| program(&a.exec).map(str::to_string));
    let Some(program) = program else { return false };
    let thawed = thaw_hidden(&[group]); // frozen it hears nothing
    let wins = with_x11(|conn, root| {
        let wins = app_windows(conn, root, group);
        if !wins.contains(&win) { return Vec::new(); }
        let page = page_window(&tiles, &program, wm_instance(conn, win).as_deref());
        wins.into_iter()
            .filter(|&w| !is_popup(conn, w) && page_window(&tiles, &program, wm_instance(conn, w).as_deref()) == page)
            .filter(|&w| send_close(conn, w).is_some()).collect()
    }).unwrap_or_default();
    tracing::info!("switcher: asked {} window(s) of browser {group} to close, the others stay", wins.len());
    {
        // Back from the overview must not bring it back, nor another tile in its place.
        let mut last = crate::sync::lock_or_recover(&LAST_HIDE, "switcher.LAST_HIDE");
        if last.0.last().is_some_and(|w| wins.contains(w)) { *last = (Vec::new(), Vec::new(), None); }
        else { last.0.retain(|w| !wins.contains(w)); }
    }
    let closing = wins.clone();
    std::thread::spawn(move || {
        for _ in 0..50 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            let left = with_x11(|conn, root| windows_of_group(conn, root, group).iter().any(|w| closing.contains(w)));
            if left == Some(false) { break; }
        }
        sleep_again(&thawed);
    });
    !wins.is_empty()
}
pub(crate) fn forget_recent(group: u32) {
    crate::sync::lock_or_recover(&RECENT, "switcher.RECENT").retain(|&s| s != Seen::Group(group));
}

/// The window Guide last left for Home that belongs to no app we launched: a game that a running
/// Lutris took over, a program that detached itself. It stays mapped behind OmniDeck, and there
/// is no card for it, so this is the only way back to it.
#[derive(Clone, Copy)]
struct Foreign {
    win: Window,
    /// Left more recently than any launched app.
    newest: bool,
    /// The overview is open on top of it, so dismissing the overview goes back to it.
    under_overview: bool,
    /// What `pause` knows it by, if it is a game.
    game: Option<u32>,
}
static FOREIGN: Mutex<Option<Foreign>> = Mutex::new(None);

/// Shared X11 connection for the polled entry points. The navpad's activation gate calls
/// `any_app_visible` ~3×/s from the gamepad thread; opening a fresh connection per check
/// (socket + auth + setup exchange, a new FD each time) was pure churn. Cached here and
/// reused by every switcher entry point; a cheap liveness round-trip on reuse reconnects
/// transparently when the server went away (session teardown, desktop test restarts).
/// The hotkey thread deliberately keeps its OWN connection — it parks in `wait_for_event`,
/// which would wedge anything sharing it.
static X11: Mutex<Option<(RustConnection, usize)>> = Mutex::new(None);

/// Run `f` against the shared connection's root window, (re)connecting as needed.
/// Returns None only when X is unreachable.
pub(crate) fn with_x11<T>(f: impl FnOnce(&RustConnection, Window) -> T) -> Option<T> {
    let mut guard = crate::sync::lock_or_recover(&X11, "switcher.X11");
    if let Some((conn, _)) = guard.as_ref() {
        // One round-trip to prove the cached connection is still live — still far cheaper
        // than a full reconnect, and it turns a dead cache into a reconnect instead of
        // every request inside `f` silently failing forever.
        if !conn.get_input_focus().is_ok_and(|c| c.reply().is_ok()) {
            tracing::info!("switcher: shared X11 connection lost — reconnecting");
            *guard = None;
        }
    }
    if guard.is_none() {
        *guard = x11rb::connect(None).ok();
    }
    let (conn, screen_num) = guard.as_ref()?;
    let root = conn.setup().roots[*screen_num].root;
    Some(f(conn, root))
}

/// A process group we froze, plus the identity of every member that was in it at freeze time.
///
/// The member roster is what makes a thaw survive the leader's death. A process group outlives
/// its leader: kill the `sh` that launched an app and its children keep the same pgid, still
/// SIGSTOPped. The leader-based check (`watchdog::group_verified`) then refuses to signal —
/// correctly, since it can no longer prove whose group this is — and the survivors are frozen
/// forever. Recording `(pid, start time)` per member gives the thaw path its own proof of
/// identity, so it can stay recycle-safe without depending on the leader.
///
/// The roster is captured immediately AFTER the SIGSTOP lands, which is what makes it
/// complete: a frozen process cannot fork, so the group can shrink (members exit) but never
/// grow behind our back.
#[derive(Clone)]
struct Frozen {
    group: u32,
    /// `(pid, kernel start time)` for each member — start time is the anti-recycling proof.
    members: Vec<(u32, u64)>,
}

/// Process groups we froze (SIGSTOP) when their windows were hidden. Disjoint from any
/// group that was audibly playing at hide time. SIGCONTed on the next re-show, and an entry
/// is dropped only once its thaw is known to have landed (or nothing of it survives).
static STOPPED: Mutex<Vec<Frozen>> = Mutex::new(Vec::new());

/// Groups we thawed back into the foreground AFTER their leader was gone.
///
/// `LIVE_GROUPS` is keyed on the launch leader and never gets such a group back, so the moment
/// we re-show one it is running with no handle on it anywhere: `return_home` cannot see it and
/// the user is left holding a window that will not close. Keeping the freeze-time roster here
/// is that handle — the same `(pid, start time)` pairs, so close-all stays a verified signal.
/// Entries are dropped when the group is closed, or when nothing recorded in it is alive.
static LEADERLESS: Mutex<Vec<Frozen>> = Mutex::new(Vec::new());

/// Remember a group we just thawed without its leader, replacing any older record for it and
/// pruning records whose processes have all gone.
fn remember_leaderless(f: &Frozen) {
    let mut list = crate::sync::lock_or_recover(&LEADERLESS, "switcher.LEADERLESS");
    list.retain(|o| {
        o.group != f.group
            && o.members
                .iter()
                .any(|&(p, s)| crate::watchdog::proc_start_time(p) == Some(s))
    });
    list.push(f.clone());
}

/// `(ppid, pgid)` for `pid` from /proc/<pid>/stat fields 4 and 5 (0s when gone/unreadable).
fn parent_and_pgid(pid: u32) -> (u32, u32) {
    let Some(stat) = crate::proc::read_proc(pid, "stat") else { return (0, 0) };
    // comm (field 2) can contain spaces/parens — split after the LAST ')'. After that the
    // remaining whitespace fields are: state(0) ppid(1) pgrp(2) ...
    let Some(rest) = stat.rsplit_once(')').map(|(_, r)| r) else { return (0, 0) };
    let mut it = rest.split_whitespace();
    let ppid = it.nth(1).and_then(|s| s.parse().ok()).unwrap_or(0); // skip state, take ppid
    let pgid = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    (ppid, pgid)
}

/// Process-group id for `pid` (0 when gone/unreadable).
pub(crate) fn pgid_of(pid: u32) -> u32 {
    parent_and_pgid(pid).1
}

/// Every live pid in process group `group`, paired with its kernel start time. Called with
/// the group already SIGSTOPped, so the roster it returns cannot go stale by growing.
pub(crate) fn group_members(group: u32) -> Vec<(u32, u64)> {
    let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };
    let mut out = Vec::new();
    for ent in entries.flatten() {
        let Some(pid) = ent.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        if pgid_of(pid) != group {
            continue;
        }
        // Skipping an unreadable start time is the safe direction: no recorded identity means
        // this member simply won't be signalled by the fallback, rather than signalled blind.
        if let Some(start) = crate::watchdog::proc_start_time(pid) {
            out.push((pid, start));
        }
    }
    out
}

/// What one thaw attempt did. The caller needs all three apart: `Stuck` means keep the record
/// and retry, and `Leaderless` means the group is running again with nothing in `LIVE_GROUPS`
/// to manage it — whoever leaves it running owes it a handle (see `remember_leaderless`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Thaw {
    /// Thawed through the leader, or nothing of the group survives: drop the record.
    Done,
    /// Thawed member-by-member because the leader is gone. Droppable, but not forgettable.
    Leaderless,
    /// Members are still stopped — keep the record so a later attempt can retry.
    Stuck,
}

/// SIGCONT a frozen group.
///
/// Two verified attempts, never a blind one. The group-level signal is preferred (one kill(2)
/// reaches every member, and it re-checks the leader's launch start time). When it fails
/// because the LEADER is gone, the members recorded at freeze time are thawed individually,
/// each verified against its own start time — the case that used to strand a whole app's
/// worth of processes in state `T`.
fn cont_frozen(f: &Frozen) -> Thaw {
    if crate::watchdog::signal_group_verified(f.group, libc::SIGCONT) {
        return Thaw::Done;
    }
    let (mut survivors, mut thawed) = (0u32, 0u32);
    for &(pid, start) in &f.members {
        if crate::watchdog::proc_start_time(pid) != Some(start) {
            continue; // exited (or the pid was recycled — either way, not ours to signal)
        }
        survivors += 1;
        if crate::watchdog::signal_pid_verified(pid, start, libc::SIGCONT) {
            thawed += 1;
        }
    }
    if survivors == 0 {
        return Thaw::Done; // nothing left to strand
    }
    tracing::info!(
        "switcher: group {} lost its leader — thawed {thawed}/{survivors} surviving member(s)",
        f.group
    );
    if thawed > 0 { Thaw::Leaderless } else { Thaw::Stuck }
}

/// SIGCONT the frozen record for `group`, if we have one, KEEPING it running. Groups we never
/// froze are trivially "resumed". Returns whether the record may now be dropped.
///
/// This is the re-show path (deck dismiss / card picked), so a leaderless thaw here puts a
/// window back on screen that `LIVE_GROUPS` cannot account for — record it, or the user gets a
/// window the Guide button can neither hide nor close.
fn cont_group(group: u32) -> bool {
    let record = crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED")
        .iter()
        .find(|f| f.group == group)
        .cloned();
    let Some(f) = record else { return true };
    match cont_frozen(&f) {
        Thaw::Done => true,
        Thaw::Leaderless => {
            remember_leaderless(&f);
            true
        }
        Thaw::Stuck => false,
    }
}

/// SIGSTOP a process group and record what was in it. `None` when the freeze didn't land.
fn stop_group(group: u32) -> Option<Frozen> {
    if !crate::watchdog::signal_group_verified(group, libc::SIGSTOP) {
        return None;
    }
    Some(Frozen { group, members: group_members(group) })
}

/// Forget a group we froze because it is being closed. Thaws first: SIGTERM cannot be acted on
/// by a SIGSTOPped process, and if the leader is already gone the group-level CONT-then-TERM in
/// `watchdog::close_group` reaches nobody — so without this a leaderless frozen group would be
/// "closed" on paper and left frozen on the machine. Members that survive the thaw are TERMed
/// individually, again identity-verified.
pub(crate) fn forget_stopped(group: u32) {
    let record = crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED")
        .iter()
        .find(|f| f.group == group)
        .cloned();
    if let Some(f) = record {
        thaw_and_term(&f);
    }
    crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED").retain(|f| f.group != group);
    // A group closed from a card may also be one we re-showed leaderless earlier.
    let leaderless = crate::sync::lock_or_recover(&LEADERLESS, "switcher.LEADERLESS")
        .iter()
        .find(|f| f.group == group)
        .cloned();
    if let Some(f) = leaderless {
        thaw_and_term(&f);
    }
    crate::sync::lock_or_recover(&LEADERLESS, "switcher.LEADERLESS").retain(|f| f.group != group);
}

/// The app of `group` is over, but it was frozen, so something killed it. What is left of it can
/// neither run nor end by itself, and no card shows it: end it.
pub(crate) fn end_frozen_leftovers(group: u32) {
    if crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED").iter().any(|f| f.group == group) {
        tracing::info!("switcher: frozen group {group} was killed; ending what is left of it");
        forget_stopped(group);
    }
}

/// Close one frozen record: thaw first (a SIGSTOPped process cannot act on SIGTERM, so
/// TERM-only would "close" it on paper and leave it frozen on the machine), then TERM each
/// member against its own recorded start time. Returns whether a TERM actually reached
/// something still alive.
fn thaw_and_term(f: &Frozen) -> bool {
    cont_frozen(f);
    let mut any = false;
    for &(pid, start) in &f.members {
        any |= crate::watchdog::signal_pid_verified(pid, start, libc::SIGTERM);
    }
    any
}

/// Close EVERY group we froze, and forget them all — the close-all counterpart to
/// `forget_stopped`.
///
/// `watchdog::return_home` closes what LIVE_GROUPS lists, and that list is keyed on the launch
/// leader: once the leader exits, `watch_child`'s reaper drops the entry while the group's
/// members live on, SIGSTOPped behind an unmapped window. Those are precisely the processes a
/// Guide hold most needs to reach, and they were the ones it could not see — the hold logged
/// nothing and left the machine exactly as it found it. Signalling them is safe for the same
/// reason the thaw fallback is: the roster carries each member's own start time, so a recycled
/// pid is refused rather than TERMed blind.
pub(crate) fn close_stopped_groups() -> bool {
    let mut records: Vec<Frozen> =
        std::mem::take(&mut *crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED"));
    // Plus the ones already thawed back into the foreground without a leader — same blind spot,
    // and after a re-show this is the ONLY list that still knows about them.
    records
        .extend(std::mem::take(&mut *crate::sync::lock_or_recover(&LEADERLESS, "switcher.LEADERLESS")));
    let mut any = false;
    for f in &records {
        any |= thaw_and_term(f);
    }
    if any {
        tracing::info!("switcher: close-all reached {} leaderless group(s)", records.len());
    }
    any
}

/// The processes of the groups that `close_stopped_groups` would close.
pub(crate) fn leaderless_members() -> Vec<(u32, u64)> {
    [(&STOPPED, "switcher.STOPPED"), (&LEADERLESS, "switcher.LEADERLESS")].iter()
        .flat_map(|(list, name)| crate::sync::lock_or_recover(list, name).iter().flat_map(|f| f.members.clone()).collect::<Vec<_>>())
        .collect()
}

/// Which of `groups` owns `pid`, matching its process group OR any ANCESTOR's — Electron
/// apps (Feishin) run their audio in a child that `setsid`s into its own group, so an exact
/// pgid match misses it and the app looks silent. Lutris' umu does the same to a game, which
/// then runs a dozen processes deep. Walks up to 64 parents (cycle/runaway guard). Returns the
/// owning group, or None.
pub(crate) fn owning_group(mut pid: u32, groups: &[u32]) -> Option<u32> {
    for _ in 0..64 {
        if pid <= 1 {
            break;
        }
        let (ppid, pgid) = parent_and_pgid(pid);
        if groups.contains(&pid) {
            return Some(pid);
        }
        if groups.contains(&pgid) {
            return Some(pgid);
        }
        pid = ppid;
    }
    None
}

/// The launched apps' currently-viewable toplevels as `(window, process group)`.
fn visible_owned(
    conn: &x11rb::rust_connection::RustConnection,
    root: Window,
    groups: &[u32],
) -> Vec<(Window, u32)> {
    let steam_game = steam_game_atom(conn);
    let Ok(Ok(tree)) = conn.query_tree(root).map(|c| c.reply()) else { return Vec::new() };
    let mut visible = Vec::new();
    for &win in &tree.children {
        let Ok(Ok(attrs)) = conn.get_window_attributes(win).map(|c| c.reply()) else { continue };
        // An input-only window shows nothing. Wine keeps the mouse inside a game with one; hidden and
        // shown along with the game, it was sometimes taken for the game's own window.
        if attrs.map_state != MapState::VIEWABLE || attrs.class == WindowClass::INPUT_ONLY {
            continue;
        }
        if is_steam_window(conn, win, steam_game) {
            continue; // Steam client / Steam game: gamepad-native, gamescope-managed
        }
        if let Some(group) = window_pid(conn, win).and_then(|pid| owning_group(pid, groups)) {
            visible.push((win, group));
        }
    }
    visible
}

/// Does `group` have a window: one on screen, or one we hid? Windows an app keeps unmapped by
/// itself do not count, because helpers that outlive their app have those too.
pub(crate) fn has_window(group: u32) -> bool {
    with_x11(|conn, root| {
        !visible_owned(conn, root, &[group]).is_empty() || !hidden_of_group(conn, root, group).is_empty()
    })
    .unwrap_or(false)
}

/// The windows of `procs` on screen or hidden by us, and those of `known` that still exist: a game
/// that minimises itself keeps its window, one that is quitting has none left. When X does not
/// answer, `known` as it is.
pub(crate) fn windows_left(procs: &[(u32, u64)], known: &[u32]) -> Vec<u32> {
    let hidden = crate::sync::lock_or_recover(&HIDDEN, "switcher.HIDDEN").clone();
    with_x11(|conn, root| {
        let tree = conn.query_tree(root).ok()?.reply().ok()?;
        let left = tree.children.into_iter().filter(|win| {
            let Ok(Ok(attrs)) = conn.get_window_attributes(*win).map(|c| c.reply()) else { return false };
            attrs.class != WindowClass::INPUT_ONLY
                && (attrs.map_state == MapState::VIEWABLE || hidden.contains(win) || known.contains(win))
                && window_pid(conn, *win).is_some_and(|pid| procs.iter().any(|&(p, _)| p == pid))
        });
        Some(left.collect())
    })
    .flatten()
    .unwrap_or_else(|| known.to_vec())
}

/// `group`'s windows that a hide unmapped and nothing brought back yet.
fn hidden_of_group(conn: &RustConnection, root: Window, group: u32) -> Vec<Window> {
    let hidden = crate::sync::lock_or_recover(&HIDDEN, "switcher.HIDDEN").clone();
    windows_of_group(conn, root, group).into_iter().filter(|w| hidden.contains(w)).collect()
}

/// The windows of `group` a user knows: those we hid, the last one that was in front first, then
/// those on screen. The rest an app keeps unmapped itself: nearly every GTK, Qt and Electron
/// program has a small helper window, which shows as a black screen when it is mapped, and one
/// that closed to its tray has nothing else.
fn app_windows(conn: &RustConnection, root: Window, group: u32) -> Vec<Window> {
    let mut wins = hidden_of_group(conn, root, group);
    let order = crate::sync::lock_or_recover(&HIDDEN, "switcher.HIDDEN").clone();
    wins.sort_by_key(|w| std::cmp::Reverse(order.iter().position(|h| h == w)));
    let visible = visible_owned(conn, root, &[group]);
    wins.extend(visible.into_iter().map(|(w, _)| w).filter(|w| !order.contains(w)));
    wins
}

/// True when a launched app's window is the one gamescope has IN FRONT and wants the pad turned
/// into keys and a mouse. The navpad uses this as its activation gate: it must only drive the
/// app that is actually receiving input, and never a game, which reads the pad itself.
///
/// "Viewable" is not enough: a launched PWA stays mapped underneath a Steam game, and while
/// the game was in front the bridge kept turning the sticks into arrow keys and mouse motion
/// for it — KH3 flipped to keyboard/mouse mode and the left stick went dead (couch box,
/// 2026-09-13). So the owned window must also be gamescope's `GAMESCOPE_FOCUSED_WINDOW`.
/// Without that root property (older gamescope) fall back to "any owned window viewable".
pub fn any_app_visible() -> bool {
    // The navpad polls this ~3x/s for the whole session; with nothing launched the answer
    // is trivially false — don't touch X at all to say so (the pooled connection stays idle).
    let apps = crate::watchdog::live_apps();
    if apps.is_empty() {
        return false;
    }
    let groups: Vec<u32> = apps.iter().map(|a| a.group).collect();
    with_x11(|conn, root| {
        let visible = visible_owned(conn, root, &groups);
        let focused = gamescope_focused_window(conn, root);
        visible.iter().filter(|&&(w, _)| focused.is_none_or(|f| f == w)).any(|&(w, group)| {
            let game = apps.iter().any(|a| a.group == group && a.game);
            !game || window_pid(conn, w).is_some_and(crate::watchdog::needs_mouse)
        })
    })
    .unwrap_or(false)
}

/// gamescope's `GAMESCOPE_FOCUSED_WINDOW` root property (the X window it is presenting and
/// routing input to). `None` when the property is absent (not gamescope, or too old).
pub(crate) fn gamescope_focused_window(conn: &RustConnection, root: Window) -> Option<Window> {
    let atom = conn.intern_atom(false, b"GAMESCOPE_FOCUSED_WINDOW").ok()?.reply().ok()?.atom;
    let prop = conn.get_property(false, root, atom, AtomEnum::CARDINAL, 0, 1).ok()?.reply().ok()?;
    prop.value32().and_then(|mut v| v.next()).filter(|&w| w != 0)
}

/// On a plain desktop: does our window have the focus? Yes until it says otherwise, so where no
/// focus events come the pad works as it always did.
static DESKTOP_FOCUS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// The window got or lost the focus (lib.rs).
pub fn note_focus(focused: bool) {
    DESKTOP_FOCUS.store(focused, std::sync::atomic::Ordering::Relaxed);
}

/// True when OmniDeck's own window is the one gamescope presents, or on a plain desktop the one
/// with the focus (an older gamescope without the focus property: always). The pad→UI path
/// gates on this: a Steam game is never owned (see header), so the navpad stays out of
/// it, but without this check every press in the game was ALSO forwarded to the hidden
/// dashboard — on the couch box (2026-09-13) each Cross in KH3 fired the focused tile
/// behind the game (Jellyfin, then Assassin's Creed) and the focus flips wedged Steam
/// Input. Cached for 50 ms: gilrs delivers axis events at pad rate.
pub fn omnideck_in_front() -> bool {
    use std::time::{Duration, Instant};
    if !session_ok() {
        return DESKTOP_FOCUS.load(std::sync::atomic::Ordering::Relaxed);
    }
    static CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut cache = crate::sync::lock_or_recover(&CACHE, "switcher.IN_FRONT");
    if let Some((at, v)) = *cache {
        if at.elapsed() < Duration::from_millis(50) {
            return v;
        }
    }
    let me = std::process::id();
    let v = with_x11(|conn, root| match gamescope_focused_window(conn, root) {
        Some(focused) => window_pid(conn, focused) == Some(me),
        None => true,
    })
    .unwrap_or(true);
    *cache = Some((Instant::now(), v));
    v
}

/// What gamescope is presenting, for the VRR policy (power_save.rs). Anything that cannot be
/// read — X unreachable, no focus property — comes back as `Game`, which leaves VRR alone.
pub fn front_kind() -> crate::power_save::Front {
    let facts = with_x11(|conn, root| {
        let Some(win) = gamescope_focused_window(conn, root) else {
            return crate::power_save::FrontFacts::default();
        };
        let pid = window_pid(conn, win);
        let owned_game = pid.and_then(|pid| {
            let apps = crate::watchdog::live_apps();
            let groups: Vec<u32> = apps.iter().map(|a| a.group).collect();
            let group = owning_group(pid, &groups)?;
            apps.iter().find(|a| a.group == group).map(|a| a.game)
        });
        crate::power_save::FrontFacts {
            focused: true,
            pid,
            steam_appid: steam_appid(conn, win, steam_game_atom(conn)),
            owned_game,
        }
    })
    .unwrap_or_default();
    crate::power_save::classify(facts, std::process::id())
}

/// The process whose window gamescope presents.
pub(crate) fn pid_in_front() -> Option<u32> {
    with_x11(|conn, root| window_pid(conn, gamescope_focused_window(conn, root)?)).flatten()
}

/// Is the app that process `pid` belongs to in front?
pub(crate) fn app_in_front(pid: u32) -> bool {
    let groups = crate::watchdog::live_groups();
    let front = pid_in_front().and_then(|front| owning_group(front, &groups));
    front.is_some() && front == owning_group(pid, &groups)
}

/// The process behind a window, as a pid we can look up. The X server knows who is at the other
/// end of the connection, also for an app in a container: that one's `_NET_WM_PID` is a pid from
/// inside it (190 for a Lutris game whose real pid was 2571361), and some windows have none
/// (glxgears). The property is only the answer where the server has none.
fn window_pid(conn: &RustConnection, win: Window) -> Option<u32> {
    use x11rb::protocol::res::{ClientIdMask, ClientIdSpec, ConnectionExt as _};
    let spec = ClientIdSpec { client: win, mask: ClientIdMask::LOCAL_CLIENT_PID };
    let reply = conn.res_query_client_ids(&[spec]).ok().and_then(|c| c.reply().ok());
    reply
        .and_then(|r| r.ids.into_iter().find_map(|id| id.value.first().copied()))
        .filter(|&pid| pid > 0)
        .or_else(|| stated_pid(conn, win))
}

/// `_NET_WM_PID` of a window, if it carries one. Also what tells OmniDeck's real window from the
/// helper windows its libraries keep on the same connection, which state no pid.
fn stated_pid(conn: &RustConnection, win: Window) -> Option<u32> {
    let atom = conn.intern_atom(false, b"_NET_WM_PID").ok()?.reply().ok()?.atom;
    let prop = conn.get_property(false, win, atom, AtomEnum::CARDINAL, 0, 1).ok()?.reply().ok()?;
    prop.value32().and_then(|mut v| v.next())
}

/// Resolve the foreground group using gamescope's actual presented X window. A mapped
/// background app is not foreground; a Steam-tagged window is never in `visible`.
fn foreground_group(conn: &RustConnection, root: Window, visible: &[(Window, u32)]) -> Option<u32> {
    if let Some(win) = gamescope_focused_window(conn, root) {
        return visible.iter().find(|&&(w, _)| w == win).map(|&(_, group)| group);
    }
    // Older gamescope / nested desktop: X input focus may be a child of the toplevel.
    let mut win = conn.get_input_focus().ok()?.reply().ok()?.focus;
    for _ in 0..16 {
        if let Some(&(_, group)) = visible.iter().find(|&&(w, _)| w == win) { return Some(group); }
        let parent = conn.query_tree(win).ok()?.reply().ok()?.parent;
        if parent == 0 || parent == win { break; }
        win = parent;
    }
    None
}

fn deck_is_focused(conn: &RustConnection, root: Window) -> bool {
    if let Some(win) = gamescope_focused_window(conn, root) {
        return window_pid(conn, win) == Some(std::process::id());
    }
    let Ok(Ok(focus)) = conn.get_input_focus().map(|c| c.reply()) else { return false };
    let mut win = focus.focus;
    for _ in 0..16 {
        if let Some(pid) = window_pid(conn, win) { return pid == std::process::id(); }
        let Ok(Ok(tree)) = conn.query_tree(win).map(|c| c.reply()) else { return false };
        if tree.parent == 0 || tree.parent == win { break; }
        win = tree.parent;
    }
    false
}

/// OmniDeck's own viewable top-level windows (the deck), by `_NET_WM_PID`.
fn own_toplevels(conn: &RustConnection, root: Window) -> Vec<Window> {
    let me = std::process::id();
    let Ok(Ok(tree)) = conn.query_tree(root).map(|c| c.reply()) else { return Vec::new() };
    tree.children.iter().copied().filter(|&win| {
        conn.get_window_attributes(win).ok().and_then(|c| c.reply().ok())
            .is_some_and(|a| a.map_state == MapState::VIEWABLE && a.class == WindowClass::INPUT_OUTPUT)
            && stated_pid(conn, win) == Some(me)
    }).collect()
}

/// Deck toplevels unmapped by `raise_deck` and not yet confirmed re-mapped. An unmapped
/// window is invisible to `own_toplevels`, so this is the only handle a retry has: without it
/// a swallowed map request would leave OmniDeck off screen until logout.
static DECK_WINS: Mutex<Vec<Window>> = Mutex::new(Vec::new());

/// Map any deck window `raise_deck` left unmapped. True once none is pending.
fn remap_deck(conn: &RustConnection) -> bool {
    let wins = crate::sync::lock_or_recover(&DECK_WINS, "switcher.DECK_WINS").clone();
    if wins.is_empty() { return true; }
    for _ in 0..5 {
        if set_mapped(conn, &wins, true).is_empty() {
            crate::sync::lock_or_recover(&DECK_WINS, "switcher.DECK_WINS").clear();
            return true;
        }
    }
    tracing::error!("switcher: deck window still unmapped; will retry on the next Guide press");
    false
}

/// Bumped by every deliberate move — a card shown, an overview cancelled, a launch, a new
/// Home. An armed post-Home guard (`guard_from_steam`) exits as soon as it changes, so
/// it never undoes something the user just chose (a Big Picture tile, Home → app).
static GUARD_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Serializes complete switcher transitions: `hide_all`, `show_group`, `deck_cancel`,
/// `home_toggle`, and a guard's reclaim. Without this lock a second Guide tap could restore an
/// app between the first tap's unmap and its freeze, and the first tap would SIGSTOP a visible
/// window. Lock order: TRANSITION → GUARD_COMMIT → X11. Nothing that holds X11 takes either of
/// the first two. Launches take neither on the calling thread (see `cancel_home_guard`).
static TRANSITION: Mutex<()> = Mutex::new(());

/// The commit lock. Every reclaim from Steam (a guard's, a hide's settle, the Guide-from-Big-
/// Picture branch), every RESTORE (a hide's rollbacks and deck recovery, a card show and its
/// rollback, an overview dismissal) and every write of a hide's cancel snapshot holds it
/// across "is my generation still current?" AND the change it then makes (`if_current`).
/// A launch bumps the epoch and then waits for this lock, so it either lands before the check
/// (the change is skipped) or after the change (the launch is ordered behind it). It never
/// interleaves.
/// A reclaim holds it for the window mutation only, not the focus poll after it. A card show
/// and an overview dismissal hold it across their focus wait, because their rollback depends
/// on it.
static GUARD_COMMIT: Mutex<()> = Mutex::new(());

/// A deliberate transition in progress: the transition lock plus the generation it started.
/// Everything it does later that a newer move must be able to veto (re-mapping the deck over
/// Steam, the cancel snapshot, arming a guard) is conditional on `gen` still being current.
struct Transition {
    _lock: std::sync::MutexGuard<'static, ()>,
    gen: u64,
}

/// Start a deliberate transition: take the transition lock, then invalidate every armed guard
/// and claim a new generation. Taking the lock first is the point. A guard that is mid-reclaim
/// finishes before we start, and any guard that has not reached its commit yet sees the bump.
fn deliberate() -> Transition {
    let lock = crate::sync::lock_or_recover(&TRANSITION, "switcher.TRANSITION");
    let gen = GUARD_EPOCH.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    Transition { _lock: lock, gen }
}

/// Run `f` only if `gen` is still the current generation, atomically with respect to
/// `cancel_home_guard`: the check and `f` both happen under GUARD_COMMIT. `None` = superseded,
/// and `f` did not run. Keep `f` short; a launch waits for it (off the UI thread).
fn if_current<T>(gen: u64, f: impl FnOnce() -> T) -> Option<T> {
    let _commit = crate::sync::lock_or_recover(&GUARD_COMMIT, "switcher.GUARD_COMMIT");
    (GUARD_EPOCH.load(std::sync::atomic::Ordering::SeqCst) == gen).then(f)
}

/// A launch (or any other deliberate move outside the switcher) supersedes the post-Home guard
/// AND any transition still in flight. The bump happens at once, on the caller's thread, so a
/// hide that is mid-settle or mid-freeze loses its right to reclaim, snapshot or arm.
///
/// The future resolves only once nothing can still act on the old generation: either a commit
/// had not started (it will see the bump), or one had, and this waits for its window change to
/// finish, so the launch is ordered after it. It never blocks the thread that polls it. The
/// common uncontended case is a `try_lock`; a commit in progress is waited out on a blocking
/// worker. `launch_game`/`launch_command` are synchronous on the UI thread no longer.
pub(crate) async fn cancel_home_guard() {
    GUARD_EPOCH.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let busy = matches!(GUARD_COMMIT.try_lock(), Err(std::sync::TryLockError::WouldBlock));
    if busy {
        let _ = tauri::async_runtime::spawn_blocking(|| {
            drop(crate::sync::lock_or_recover(&GUARD_COMMIT, "switcher.GUARD_COMMIT"));
        })
        .await;
    }
}

/// The current generation. A launch that wants to act again later (reopen a tile whose nested
/// gamescope died) compares it, so it never acts over something the user chose since.
pub(crate) fn generation() -> u64 {
    GUARD_EPOCH.load(std::sync::atomic::Ordering::SeqCst)
}

/// `cancel_home_guard` for callers that are already on a blocking worker or their own thread
/// (`media_play`'s blocking body, the test hook). Waits in place. NEVER call it from a
/// synchronous Tauri command: those run on the UI thread.
pub(crate) fn cancel_home_guard_blocking() {
    GUARD_EPOCH.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    drop(crate::sync::lock_or_recover(&GUARD_COMMIT, "switcher.GUARD_COMMIT"));
}

/// Whose screen a reclaim may take.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Over {
    /// Only the Steam client's (Big Picture), and not while a Steam game is live: for a guard,
    /// which acts without a new press. A game that is just starting shows client windows first.
    SteamClient,
    /// Only the Steam client's, for the guard of a Guide press made while a game was live: that
    /// press covered the game, or went back to it, so Big Picture has no more right to the
    /// screen than without one. A game's own window is still never covered.
    SteamClientDuringGame,
    /// Any window that is not ours, a Steam game's too: the user pressed Guide to get Home.
    AnyWindow,
}

/// May the deck (or an owned app) take the screen back right now? Checked inside
/// the X lock immediately before the first window change, not just when a caller first
/// looked. The focus, or a starting game, may have moved since; the user's intent (the
/// generation) is checked around it by `if_current`.
fn reclaim_allowed(conn: &RustConnection, root: Window, over: Over) -> bool {
    match over {
        Over::SteamClient => steam_client_focused(conn, root) && !steam_game_present(conn, root),
        Over::SteamClientDuringGame => steam_client_focused(conn, root),
        Over::AnyWindow => gamescope_focused_window(conn, root)
            .is_some_and(|w| window_pid(conn, w) != Some(std::process::id())),
    }
}

/// How a reclaim attempt ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Reclaim {
    /// A newer deliberate move (launch, card, cancel, Guide) superseded the generation; nothing
    /// was touched.
    Stale,
    /// Nobody we may cover holds the screen, or the target is gone; nothing was touched.
    Refused,
    /// The window change was made; `true` once the target is confirmed in front.
    Done(bool),
}

/// The reclaim commit protocol. `mutate` runs under `if_current(gen)`, so it is atomic with
/// cancellation; it re-validates the screen inside X11 and returns `None` (refused, untouched)
/// or whether the window change landed. `confirm` (the focus poll, which sleeps) runs after
/// the commit lock is released, so a waiting launch is not held behind it.
fn reclaim_with(gen: u64, mutate: impl FnOnce() -> Option<bool>, confirm: impl FnOnce() -> bool) -> Reclaim {
    match if_current(gen, mutate) {
        None => Reclaim::Stale,
        Some(None) => Reclaim::Refused,
        Some(Some(false)) => Reclaim::Done(false),
        Some(Some(true)) => Reclaim::Done(confirm()),
    }
}

/// Is any Steam game live — launched by OmniDeck (SteamWatchGuard) or from Big Picture, which
/// OmniDeck never sees? Every Linux Steam launch runs under `reaper SteamLaunch AppId=…`, and
/// game windows carry their own STEAM_GAME appid (Big Picture's is 769). While one is live,
/// OmniDeck never takes the screen by itself; only a Guide press may.
fn steam_game_present(conn: &RustConnection, root: Window) -> bool {
    if crate::watchdog::steam_game_active() { return true; }
    if let (Some(atom), Ok(Ok(tree))) = (steam_game_atom(conn), conn.query_tree(root).map(|c| c.reply())) {
        let me = std::process::id();
        let game_window = tree.children.iter().any(|&win| {
            conn.get_window_attributes(win).ok().and_then(|c| c.reply().ok())
                .is_some_and(|a| a.map_state == MapState::VIEWABLE)
                && window_pid(conn, win) != Some(me)
                && conn.get_property(false, win, atom, AtomEnum::CARDINAL, 0, 1).ok()
                    .and_then(|c| c.reply().ok())
                    .and_then(|p| p.value32().and_then(|mut v| v.next()))
                    .is_some_and(|id| id != 0 && id != 769)
        });
        if game_window { return true; }
    }
    let Ok(dir) = std::fs::read_dir("/proc") else { return false };
    dir.flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit())))
        .any(|e| std::fs::read(e.path().join("cmdline"))
            .is_ok_and(|c| c.split(|b| *b == 0).any(|a| a == b"SteamLaunch")))
}

/// Make OmniDeck the most recently mapped window again (unmap + map its own toplevel), then
/// wait for gamescope to focus it, for generation `gen` (see `reclaim_with`). The focus poll
/// sleeps outside both the shared X lock and the commit lock. The unmap/map itself does not:
/// `set_mapped` can wait up to ~420 ms per call, and `remap_deck` retries, all under X11.
/// Caller holds TRANSITION.
fn raise_deck(gen: u64, over: Over) -> Reclaim {
    let mutate = || with_x11(|conn, root| {
        if !reclaim_allowed(conn, root, over) { return None; }
        tracing::info!("switcher: another window is in front of Home; re-mapping the deck");
        if !remap_deck(conn) { return Some(false); }
        let mine = own_toplevels(conn, root);
        if mine.is_empty() { return Some(false); }
        *crate::sync::lock_or_recover(&DECK_WINS, "switcher.DECK_WINS") = mine.clone();
        let _ = set_mapped(conn, &mine, false);
        Some(remap_deck(conn))
    }).flatten();
    let confirm = || (0..10).any(|i| {
        if i > 0 { std::thread::sleep(std::time::Duration::from_millis(50)); }
        with_x11(deck_is_focused) == Some(true)
    });
    reclaim_with(gen, mutate, confirm)
}

/// How a hide's focus check ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Settle {
    /// Home (or an owned app launched meanwhile) is in front.
    Home,
    /// Something foreign kept the screen; the hide should put the app back.
    Failed,
    /// A newer deliberate move (a launch) superseded this hide before it could take the screen
    /// back from Steam. Nothing was re-mapped, and the hide must not put the app back over it.
    Superseded,
}

/// After hiding `hidden`, make sure the screen went to Home rather than a foreign window.
///
/// gamescope without `-e` gives every X window an app id and focuses the most recently
/// *mapped* one. Steam's Big Picture/client windows are mapped after OmniDeck, so unmapping
/// an owned app handed the screen to Steam instead of Home (on the couch, 2026-09-29: PS tap
/// from Jellyfin showed Big Picture). Re-mapping OmniDeck's own toplevel makes it the newest
/// window again — the compositor's own focus rule, and nothing foreign is touched. The user
/// pressed Guide, so that also goes for a game that shows up meanwhile. Must be called WITHOUT
/// the X lock held, and WITH TRANSITION for generation `gen`. No guard or second Guide action
/// can act between the verdict and the re-map, and a launch that lands in between vetoes it
/// (`Settle::Superseded`).
fn settle_on_deck(hidden: &[Window], gen: u64) -> Settle {
    for _ in 0..10 {
        let settled = with_x11(|conn, root| {
            gamescope_focused_window(conn, root).is_none_or(|w| !hidden.contains(&w))
        });
        if settled != Some(false) { break; }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let verdict = with_x11(|conn, root| {
        // No focus property (desktop / older gamescope): nothing to verify, as before.
        if gamescope_focused_window(conn, root).is_none() || deck_is_focused(conn, root) { return true; }
        // An app launched in the meantime is the user moving on, not a stolen Home.
        let live = crate::watchdog::live_groups();
        foreground_group(conn, root, &visible_owned(conn, root, &live)).is_some()
    });
    match verdict {
        Some(true) => Settle::Home,
        None => Settle::Failed,
        Some(false) => match raise_deck(gen, Over::AnyWindow) {
            Reclaim::Done(true) => Settle::Home,
            Reclaim::Stale => Settle::Superseded,
            Reclaim::Done(false) | Reclaim::Refused => Settle::Failed,
        },
    }
}

/// Is gamescope presenting a Steam *client* window (Big Picture / the Steam window, stamped
/// STEAM_GAME=769 by Steam) rather than OmniDeck? Game windows carry their own appid instead.
fn steam_client_focused(conn: &RustConnection, root: Window) -> bool {
    let Some(win) = gamescope_focused_window(conn, root) else { return false };
    let Some(atom) = steam_game_atom(conn) else { return false };
    window_pid(conn, win) != Some(std::process::id())
        && conn.get_property(false, win, atom, AtomEnum::CARDINAL, 0, 1).ok()
            .and_then(|c| c.reply().ok())
            .and_then(|p| p.value32().and_then(|mut v| v.next())) == Some(769)
}

/// Re-map one owned app's viewable windows so it is the newest mapped window again (same
/// focus rule as `raise_deck`), then wait for gamescope to focus it, for generation `gen`.
/// `Refused` covers "the group is no longer ours" too. Caller holds TRANSITION.
fn raise_group(group: u32, gen: u64, over: Over) -> Reclaim {
    let mut aside = crate::aside::Aside::default();
    let mutate = || with_x11(|conn, root| {
        if !reclaim_allowed(conn, root, over) || !crate::watchdog::live_groups().contains(&group) {
            return None;
        }
        let wins: Vec<Window> = visible_owned(conn, root, &[group]).into_iter().map(|(w, _)| w).collect();
        if wins.is_empty() { return None; }
        if let Some(&last) = wins.last() { aside.make_room(conn, root, last, &wins); }
        let _ = set_mapped(conn, &wins, false);
        let failed = set_mapped(conn, &wins, true);
        if !failed.is_empty() {
            // Recoverable from the overview like any hidden app.
            let mut hidden = crate::sync::lock_or_recover(&HIDDEN, "switcher.HIDDEN");
            for win in failed { if !hidden.contains(&win) { hidden.push(win); } }
            return Some(false);
        }
        Some(true)
    }).flatten();
    let confirm = || (0..10).any(|i| {
        if i > 0 { std::thread::sleep(std::time::Duration::from_millis(50)); }
        with_x11(|conn, root| {
            let visible = visible_owned(conn, root, &[group]);
            foreground_group(conn, root, &visible) == Some(group)
        }) == Some(true)
    });
    let outcome = reclaim_with(gen, mutate, confirm);
    if outcome == Reclaim::Done(true) { aside.until_settled(); }
    outcome
}

/// Re-map a window that is nobody's (`FOREIGN`, a Steam game's) so that it is the newest again,
/// then wait for gamescope to focus it. `guard`: None for the user's own press, which starts on
/// Home; a guard may only take the screen back from Steam. Caller holds TRANSITION.
fn raise_foreign(win: Window, gen: u64, guard: Option<Over>) -> Reclaim {
    let mut aside = crate::aside::Aside::default();
    let mutate = || with_x11(|conn, root| {
        let allowed = match guard {
            None => deck_is_focused(conn, root),
            Some(over) => reclaim_allowed(conn, root, over),
        };
        let there = conn.get_window_attributes(win).ok()
            .and_then(|c| c.reply().ok()).is_some_and(|a| a.map_state == MapState::VIEWABLE);
        if !allowed || !there { return None; }
        aside.make_room(conn, root, win, &[]);
        let _ = set_mapped(conn, &[win], false);
        // gamescope may stand still: then the request waits there, see `confirm`.
        Some(set_mapped(conn, &[win], true).is_empty() || guard.is_none())
    }).flatten();
    let confirm = || {
        let asked = std::time::Instant::now();
        loop {
            let (front, on_home) = with_x11(|conn, root| (gamescope_focused_window(conn, root), deck_is_focused(conn, root))).unwrap_or_default();
            if front == Some(win) { return true; }
            // The user's own press: as long as Home is still in front, like `until_it_comes`.
            let long = if guard.is_none() && on_home { COMES_BACK_WITHIN } else { std::time::Duration::from_millis(450) };
            if asked.elapsed() >= long { return false; }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };
    let outcome = reclaim_with(gen, mutate, confirm);
    if outcome == Reclaim::Done(true) { aside.until_settled(); }
    outcome
}

/// The window of a running Steam game, the one in front if it has several. Its process is a
/// descendant of Steam's launch wrapper, or Steam stamped the window with the game's appid.
fn steam_game_window(conn: &RustConnection, root: Window, game: &SteamGame) -> Option<Window> {
    let me = std::process::id();
    let steam_game = steam_game_atom(conn);
    let is_the_games = |win: Window| {
        let viewable = conn.get_window_attributes(win).ok().and_then(|c| c.reply().ok())
            .is_some_and(|a| a.map_state == MapState::VIEWABLE);
        if !viewable { return false; }
        let (pid, appid) = (window_pid(conn, win), steam_appid(conn, win, steam_game));
        is_game_window(pid, appid, game, me)
    };
    // gamescope's own list first: it is in focus order and has no helper windows in it.
    let by_focus = focusable_windows(conn, root).into_iter().find(|&w| is_the_games(w));
    by_focus.or_else(|| conn.query_tree(root).ok()?.reply().ok()?.children.into_iter().rev().find(|&w| is_the_games(w)))
}

/// Does this Steam game have a window, and so a card? None outside the session, or when X does not
/// answer.
pub(crate) fn steam_game_shows(game: &SteamGame) -> Option<bool> {
    if !session_ok() { return None; }
    with_x11(|conn, root| steam_game_window(conn, root, game).is_some())
}

fn is_game_window(pid: Option<u32>, appid: Option<u32>, game: &SteamGame, me: u32) -> bool {
    // 769: the Steam client. A `steam://` link inside a game can start it below the game.
    if pid == Some(me) || appid == Some(769) { return false; }
    appid.is_some_and(|id| id.to_string() == game.appid)
        || pid.is_some_and(|pid| owning_group(pid, &[game.reaper]).is_some())
}

/// `GAMESCOPE_FOCUSABLE_WINDOWS`: the windows gamescope would put in front, best first, as
/// (window, app id, pid) triplets. Empty on a gamescope without it.
fn focusable_windows(conn: &RustConnection, root: Window) -> Vec<Window> {
    let read = || {
        let atom = conn.intern_atom(false, b"GAMESCOPE_FOCUSABLE_WINDOWS").ok()?.reply().ok()?.atom;
        let prop = conn.get_property(false, root, atom, AtomEnum::CARDINAL, 0, 3 * 256).ok()?.reply().ok()?;
        let windows: Vec<Window> = prop.value32()?.step_by(3).collect();
        Some(windows)
    };
    read().unwrap_or_default()
}

/// Whose windows to ask to close.
pub(crate) enum Closing<'a> {
    /// A Steam game: the window it has in front.
    Steam(&'a SteamGame),
    /// A game in one of our process groups: what it has on screen, and what we hid of it.
    Group(u32),
    /// A game that Lutris or Heroic runs: the windows of its processes, on screen or hidden by us.
    Processes(&'a [(u32, u64)]),
}

/// Ask a game to close, as the ✕ of its window would (WM_DELETE_WINDOW). True if a window of it
/// takes the request; whether the game follows it is up to the game.
pub(crate) fn ask_to_close(whose: &Closing) -> bool {
    if !session_ok() { return false; }
    with_x11(|conn, root| {
        let mut wins: Vec<Window> = match *whose {
            Closing::Steam(game) => steam_game_window(conn, root, game).into_iter().collect(),
            Closing::Group(group) => hidden_of_group(conn, root, group).into_iter()
                .chain(visible_owned(conn, root, &[group]).into_iter().map(|(w, _)| w)).collect(),
            Closing::Processes(pids) => crate::sync::lock_or_recover(&HIDDEN, "switcher.HIDDEN").clone().into_iter()
                .chain(focusable_windows(conn, root))
                .filter(|&w| window_pid(conn, w).is_some_and(|p| pids.iter().any(|&(q, _)| q == p))).collect(),
        };
        // Once each: a number in HIDDEN can belong to a window that is on screen again.
        wins.sort_unstable();
        wins.dedup();
        // Every window, not only the first that takes it.
        wins.into_iter().filter(|&w| send_close(conn, w).is_some()).count() > 0
    }) == Some(true)
}

fn send_close(conn: &RustConnection, win: Window) -> Option<()> {
    let atom = |name: &[u8]| Some(conn.intern_atom(false, name).ok()?.reply().ok()?.atom);
    let (protocols, delete) = (atom(b"WM_PROTOCOLS")?, atom(b"WM_DELETE_WINDOW")?);
    let prop = conn.get_property(false, win, protocols, AtomEnum::ATOM, 0, 32).ok()?.reply().ok()?;
    if !prop.value32()?.any(|a| a == delete) { return None; }
    let event = ClientMessageEvent::new(32, win, protocols, [delete, x11rb::CURRENT_TIME, 0, 0, 0]);
    conn.send_event(false, win, EventMask::NO_EVENT, event).ok()?.check().ok()
}

/// Bring a running Steam game back in front of Home: its card, its tile, a tap. Caller holds
/// TRANSITION for generation `gen`.
fn show_steam_game_locked(game: &SteamGame, gen: u64) -> bool {
    let Some(win) = with_x11(|conn, root| steam_game_window(conn, root, game)).flatten() else { return false };
    // Already in front: a second press on its tile while Home was closing.
    if with_x11(|conn, root| gamescope_focused_window(conn, root) == Some(win)) == Some(true) { return true; }
    crate::pause::resume(game.reaper); // before its window: gamescope shows a new picture, not the old one
    if raise_foreign(win, gen, None) != Reclaim::Done(true) {
        crate::watchdog::pause_steam_game(game);
        return false;
    }
    deck_home();
    remember_group(game.reaper);
    *crate::sync::lock_or_recover(&FOREIGN, "switcher.FOREIGN") = Some(Foreign { win, newest: true, under_overview: false, game: Some(game.reaper) });
    guard_with(gen, "the game", move |epoch, over| raise_foreign(win, epoch, Some(over)));
    true
}

/// Its tile was pressed and `appid` may be running already: then bring it back instead of asking
/// Steam again, which answers with an "already running" box. False if it has no window yet.
pub(crate) fn show_steam_game(appid: &str) -> bool {
    if !session_ok() { return false; }
    let Some(game) = crate::watchdog::steam_games().into_iter().find(|g| g.appid == appid) else { return false };
    let transition = deliberate();
    show_steam_game_locked(&game, transition.gen)
}

/// Home over a window that is not ours, remembering it for the way back. False when it would not
/// give way. Caller holds TRANSITION.
fn home_from_foreign(gen: u64, under_overview: bool) -> bool {
    let front = with_x11(|conn, root| {
        let win = gamescope_focused_window(conn, root)?;
        Some((win, window_pid(conn, win), steam_appid(conn, win, steam_game_atom(conn))))
    }).flatten();
    if raise_deck(gen, Over::AnyWindow) != Reclaim::Done(true) { return false; }
    deck_home();
    let mut handed_off = None;
    // Not the Steam client: Big Picture is a place to leave, not something to return to.
    if let Some((win, pid, appid)) = front.filter(|&(_, _, appid)| appid != Some(769)) {
        // A Steam game has a card, which belongs in front of the apps used before it.
        let game = crate::watchdog::steam_games().into_iter()
            .find(|g| is_game_window(pid, appid, g, std::process::id())).map(|g| g.reaper);
        if game.is_none() { handed_off = pid.and_then(crate::watchdog::pause_handed_off_game); }
        hide_covered(gen, front.and_then(|(_, pid, _)| pid), handed_off.is_some());
        if let Some(reaper) = game { remember_group(reaper); }
        let game = game.or(handed_off);
        *crate::sync::lock_or_recover(&FOREIGN, "switcher.FOREIGN") = Some(Foreign { win, newest: true, under_overview, game });
    } else {
        hide_covered(gen, front.and_then(|(_, pid, _)| pid), false);
    }
    pause_covered_steam_games();
    guard_from_steam(gen, None);
    true
}

/// Home came in front of a window that is not ours (a question of Steam's, Big Picture), one of process
/// `front`. An app that was open under that window waits like any other behind Home: hidden, paused if it
/// is silent, and a film stands still. Left as it was, the film would play on there with nobody watching.
/// Not the app whose own window that is, nor, if it is a `handed_off` game, the launcher: that one looks
/// after its game.
fn hide_covered(gen: u64, front: Option<u32>, handed_off: bool) {
    let mut groups = crate::watchdog::live_groups();
    let own = front.and_then(|pid| owning_group(pid, &groups));
    groups.retain(|&g| Some(g) != own && !(handed_off && crate::watchdog::needs_mouse(g)));
    let hidden = if_current(gen, || with_x11(|conn, root| {
        let visible = visible_owned(conn, root, &groups);
        if visible.is_empty() { return Vec::new(); }
        match unmap_all(conn, visible, None) {
            HideUnmap::Unmapped { visible, .. } => visible,
            HideUnmap::Partial(wins) => { XHide.keep_hidden(&wins); Vec::new() }
            _ => Vec::new(),
        }
    })).flatten().unwrap_or_default();
    if hidden.is_empty() { return; }
    // Its card comes before older ones, and of a browser's pages the one that was open.
    for &(win, group) in &hidden { remember(Seen::Window(win)); remember_group(group); }
    let _ = XHide.record_and_freeze(&hidden, None);
}

/// Home is in front: pause the Steam games behind it. Not one that has no window yet, it is
/// still starting.
fn pause_covered_steam_games() {
    for game in crate::watchdog::steam_games() {
        if with_x11(|conn, root| steam_game_window(conn, root, &game)).flatten().is_some() {
            crate::watchdog::pause_steam_game(&game);
        }
    }
}

/// The way back from `home_from_foreign`. False when there is no such window (any more).
fn back_to_foreign(gen: u64) -> bool {
    let Some(f) = *crate::sync::lock_or_recover(&FOREIGN, "switcher.FOREIGN") else { return false };
    if !f.newest && !crate::watchdog::live_groups().is_empty() { return false; }
    if f.game.is_some_and(crate::watchdog::group_is_closing) { return false; }
    if let Some(game) = f.game { crate::pause::resume(game); }
    if raise_foreign(f.win, gen, None) != Reclaim::Done(true) {
        // Closed meanwhile, or it would not come forward and is still there to return to.
        let gone = with_x11(|conn, _| !conn.get_window_attributes(f.win).is_ok_and(|c| c.reply().is_ok()));
        if gone == Some(true) { *crate::sync::lock_or_recover(&FOREIGN, "switcher.FOREIGN") = None; }
        else if let Some(game) = f.game { crate::watchdog::pause_foreign_game(game); }
        return false;
    }
    guard_with(gen, "the window", move |epoch, over| raise_foreign(f.win, epoch, Some(over)));
    true
}

/// How one armed guard ended. Returned from the guard thread so tests can assert it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum GuardOutcome {
    /// The epoch moved: a deliberate move or a newer guard superseded this one.
    Cancelled,
    /// The window elapsed without Steam taking the screen.
    Expired,
    /// The guard committed to a reclaim; `true` if the screen came back.
    Reclaimed(bool),
}

/// The guard loop, with its probe and reclaim injected (the real ones talk to X).
///
/// `stolen` is a cheap pre-check, run without TRANSITION. It decides nothing. The decision is
/// re-made under TRANSITION by `reclaim`, which must go through `reclaim_with` (the epoch is
/// compared under the commit lock, and the X-side check re-validates focus and game state
/// before touching a window). `Refused` keeps the guard watching. So a cancellation can never
/// be overtaken by a guard that looked before it.
fn spawn_guard(
    epoch: u64,
    tick: std::time::Duration,
    ticks: u32,
    stolen: impl Fn() -> bool + Send + 'static,
    mut reclaim: impl FnMut(u64) -> Reclaim + Send + 'static,
) -> std::thread::JoinHandle<GuardOutcome> {
    use std::sync::atomic::Ordering::SeqCst;
    std::thread::spawn(move || {
        for _ in 0..ticks {
            std::thread::sleep(tick);
            if GUARD_EPOCH.load(SeqCst) != epoch { return GuardOutcome::Cancelled; }
            if !stolen() { continue; }
            let _transition = crate::sync::lock_or_recover(&TRANSITION, "switcher.TRANSITION");
            match reclaim(epoch) {
                Reclaim::Stale => return GuardOutcome::Cancelled,
                Reclaim::Refused => continue,
                Reclaim::Done(ok) => return GuardOutcome::Reclaimed(ok),
            }
        }
        GuardOutcome::Expired
    })
}

/// Arm a guard for the transition that owns generation `gen`, but only if `gen` is still
/// current. The epoch moves `gen → gen + 1` by compare-and-swap, so arming can never overwrite
/// a newer move: a launch that bumped first makes the swap fail (no guard), and a launch after
/// it invalidates the new guard's epoch. `None` = superseded, nothing spawned.
fn arm_guard(
    gen: u64,
    tick: std::time::Duration,
    ticks: u32,
    stolen: impl Fn() -> bool + Send + 'static,
    reclaim: impl FnMut(u64) -> Reclaim + Send + 'static,
) -> Option<std::thread::JoinHandle<GuardOutcome>> {
    use std::sync::atomic::Ordering::SeqCst;
    GUARD_EPOCH.compare_exchange(gen, gen + 1, SeqCst, SeqCst).ok()?;
    Some(spawn_guard(gen + 1, tick, ticks, stolen, reclaim))
}

/// Steam also answers the PS/Guide button itself: ~0.4–0.6 s after OmniDeck has acted on a
/// press it maps Big Picture over whatever OmniDeck put in front — Home *or* the app a second
/// tap returned to (nested repro 2026-10-09, on the couch 2026-09-29; the "Guide Button Focuses
/// Steam" option is not in this Steam build). For a short window after a Guide action, put
/// `target` (the deck, or `Some(group)`) back ONCE if a Steam client window grabs focus —
/// unless the user has moved on (GUARD_EPOCH) or a Steam game is just starting, whose first
/// windows are the client's. Called with TRANSITION held, at the end of the transition
/// (generation `gen`) it guards. Arming is conditional (`arm_guard`): a transition a launch superseded arms nothing,
/// and only the newest guard is ever live.
fn guard_from_steam(gen: u64, target: Option<u32>) {
    match target {
        Some(group) => guard_with(gen, "the app", move |epoch, over| raise_group(group, epoch, over)),
        None => guard_with(gen, "Home", raise_deck),
    }
}

/// `guard_from_steam` for any target: `raise` puts it back, `what` names it in the log.
fn guard_with(gen: u64, what: &'static str, raise: impl Fn(u64, Over) -> Reclaim + Send + 'static) {
    // Decided now, at the press, and only for a game that really runs. While one is starting, the
    // client's windows can be a question it needs answered (a cloud save conflict): strict rule.
    let running = !crate::watchdog::steam_games().is_empty();
    let over = if running { Over::SteamClientDuringGame } else { Over::SteamClient };
    let stolen = move || with_x11(|conn, root| reclaim_allowed(conn, root, over)) == Some(true);
    let reclaim = move |epoch| {
        let outcome = raise(epoch, over);
        match outcome {
            Reclaim::Done(true) => tracing::info!("switcher: Steam answered the Guide press; restored {what}"),
            Reclaim::Done(false) => tracing::warn!("switcher: could not take the screen back from Steam"),
            Reclaim::Stale | Reclaim::Refused => {}
        }
        outcome
    };
    if arm_guard(gen, std::time::Duration::from_millis(100), 25, stolen, reclaim).is_none() {
        tracing::info!("switcher: a newer move superseded this Guide action; no Home guard armed");
    }
}

/// Navpad compatibility: keep HEAD's gamescope focus gate and Steam exclusion.
pub fn owned_app_focused() -> bool { any_app_visible() }

/// `Nothing` is a tap with no app open: a normal press on Home, not a failure. `Unchanged` is
/// a switch that should have happened and did not, which the UI reports as an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitchResult { Home, App, Nothing, Unchanged }

/// The result of a tap from Home that brought no app forward, given how many were open.
fn no_app_shown(open: usize) -> SwitchResult {
    if open == 0 { SwitchResult::Nothing } else { SwitchResult::Unchanged }
}

/// Tap from an app or a game returns Home; tap from Home returns to what was left last. Never
/// raise an owned window over Steam or another foreign window.
pub fn home_toggle() -> SwitchResult {
    // The whole toggle is one transition. A second tap queues behind the first instead of
    // racing it (see TRANSITION), and starting it cancels any guard an earlier tap armed.
    let transition = deliberate();
    let gen = transition.gen;
    if !session_ok() { return no_app_shown(crate::watchdog::live_groups().len()); }
    // Finish any re-map an earlier press lost. It puts OUR window back, so like every restore
    // it is skipped once a launch has superseded this tap.
    let _ = if_current(gen, || with_x11(|conn, _| remap_deck(conn)));
    let state = with_x11(|conn, root| {
        let visible = visible_owned(conn, root, &crate::watchdog::live_groups());
        (foreground_group(conn, root, &visible), deck_is_focused(conn, root))
    });
    let Some((front, on_deck)) = state else { return SwitchResult::Unchanged };
    if let Some(group) = front {
        remember_group(group);
        if hide_all_locked(gen) {
            deck_home(); // tap commits Home; a later overview cancel must not reopen the app
            return SwitchResult::Home;
        }
        return SwitchResult::Unchanged;
    }
    // One that has a window and was waited for: gamescope stands still, and it comes up when that goes
    // on. Another one asked for now would come up over it. One without a window fails at once.
    let late = |tried: std::time::Instant| tried.elapsed() >= std::time::Duration::from_millis(300);
    let tried = std::time::Instant::now();
    if on_deck && back_to_foreign(gen) { return SwitchResult::App; }
    if on_deck && late(tried) { return SwitchResult::Unchanged; }
    if !on_deck {
        // Big Picture in front (Steam answered an earlier press, or a Steam tile), a Steam game,
        // or a window that belongs to no app of ours: Guide goes Home. raise_deck re-checks that
        // the screen is not ours inside the X lock, right before it re-maps, and a launch since
        // this tap vetoes it.
        let home = home_from_foreign(gen, false);
        return if home { SwitchResult::Home } else { SwitchResult::Unchanged };
    }
    let mut apps = recent_apps();
    apps.retain(|a| !crate::watchdog::group_is_closing(a.group));
    for app in &apps {
        let tried = std::time::Instant::now();
        if let Some(game) = crate::watchdog::steam_game_of(app.group) {
            if show_steam_game_locked(&game, gen) { return SwitchResult::App; } // brings its own guard
        } else if app.window.map_or_else(|| show_group_locked(app.group, gen), |w| show_window_locked(app.group, w, gen)) {
            guard_from_steam(gen, Some(app.group)); // a fresh guard for the app just restored
            return SwitchResult::App;
        }
        if late(tried) { return SwitchResult::Unchanged; }
    }
    // One without a window (closed to its tray, still starting, only a helper left) is not open.
    no_app_shown(apps.iter().filter(|a| has_window(a.group)).count())
}

/// Session gate shared by every window-touching entry point (Home, deck, navpad, hotkey):
/// on a desktop, unmapping/injecting into foreign windows belongs to the real WM.
pub(crate) fn session_ok() -> bool {
    crate::session::in_session() || std::env::var_os("OMNIDECK_FORCE_HOTKEY").is_some()
}

/// What the most recent `hide_all()` actually did — the windows it unmapped and the groups
/// it froze — so dismissing the deck (rather than picking a card) can put exactly that state
/// back. Consumed by `deck_cancel`; cleared when a card is chosen instead.
static LAST_HIDE: Mutex<(Vec<Window>, Vec<u32>, Option<u32>)> = Mutex::new((Vec::new(), Vec::new(), None));

/// Hide EVERY launched app so OmniDeck (and the deck overlay) is what's on screen — the
/// deck-switcher's "open" step. Same as toggle's hide half: unmap owned toplevels, remember
/// them, freeze the silent ones. Returns true once Home is foreground (including empty overview).
pub fn hide_all() -> bool {
    let transition = deliberate();
    hide_all_locked(transition.gen)
}

/// What the first phase of a hide does, decided before any window is touched.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HideStart {
    /// Nothing owned in front and the deck already focused: Home with nothing to hide.
    AlreadyHome,
    /// A foreign window (Steam, a game) is in front: not ours to hide, but Home may cover it.
    NotOurs,
    /// An owned app is in front of a live Steam game. OmniDeck has to come to the front BEFORE
    /// the app is unmapped: unmapping first exposes whatever gamescope picks next, and the game
    /// would flash up and get the focus and the pad for a moment. Or a Windows game is in front,
    /// which minimises itself when it loses the screen (see `aside`).
    GameBehind,
    /// Unmap the owned windows and settle on the deck.
    Unmap,
}

/// `game_live` is only consulted when an owned app is in front; that is the only case that
/// would unmap anything.
fn hide_start(front: Option<u32>, on_deck: bool, game_live: impl FnOnce() -> bool) -> HideStart {
    match front {
        None if on_deck => HideStart::AlreadyHome,
        None => HideStart::NotOurs,
        Some(_) if game_live() => HideStart::GameBehind,
        Some(_) => HideStart::Unmap,
    }
}

/// The groups in `visible` that have NO viewable window right now, i.e. are still hidden.
/// Freezing is decided on this, re-queried at freeze time, not on the list hide phase 1
/// captured: a group that has a window back on screen (restored by anything since) must never
/// be SIGSTOPped. A frozen visible window is input-dead and cannot be woken from the deck.
fn still_hidden(visible: &[(Window, u32)], viewable_now: &[u32]) -> Vec<(Window, u32)> {
    visible.iter().copied().filter(|(_, g)| !viewable_now.contains(g)).collect()
}

/// `hide_all` body. Caller holds TRANSITION (`deliberate`) for generation `gen`.
fn hide_all_locked(gen: u64) -> bool {
    if !session_ok() {
        return false;
    }
    hide_flow(gen, &mut XHide)
}

/// What phase 1 of a hide did.
#[derive(Debug, PartialEq, Eq)]
enum HideUnmap {
    /// Nothing was unmapped; the hide is over with this result.
    Done(bool),
    /// A window that is not ours is in front. Nothing was unmapped.
    NotOurs,
    /// A Steam game is live behind the app: the deck goes in front first (`cover_app`), then
    /// `unmap_covered` takes these away. Nothing was unmapped.
    GameBehind { visible: Vec<(Window, u32)>, front: Option<u32> },
    /// Only part of the owned windows unmapped. These did and need putting back.
    Partial(Vec<Window>),
    /// Every owned window unmapped. `front` was the foreground group.
    Unmapped { visible: Vec<(Window, u32)>, front: Option<u32>, wins: Vec<Window> },
}

/// The window/process side of a hide. Production is `XHide`. Tests drive the REAL control
/// flow (`hide_flow`) through a fake, so every restore it decides on is checked against
/// launches landing at each step.
trait HideOps {
    /// Map deck windows an earlier failed reclaim left unmapped.
    fn recover_deck(&mut self);
    /// Phase 1 (X lock): decide (`hide_start`) and unmap the foreground owned app.
    fn unmap_front(&mut self) -> HideUnmap;
    /// Home over a window that is not ours (`home_from_foreign`, which commits by itself).
    fn cover_foreign(&mut self, gen: u64) -> bool;
    /// Put the deck in front of the app that is about to be hidden (commits by itself).
    fn cover_app(&mut self, gen: u64) -> Reclaim;
    /// Unmap `visible`, which the deck covers by now.
    fn unmap_covered(&mut self, visible: Vec<(Window, u32)>, front: Option<u32>) -> HideUnmap;
    /// Phase 2 (no lock): did the screen go Home, or to Steam?
    fn settle(&mut self, wins: &[Window], gen: u64) -> Settle;
    /// Put `wins` back on screen (a rollback).
    fn restore(&mut self, wins: &[Window]);
    /// Leave `wins` hidden but recorded, so any card can bring them back.
    fn keep_hidden(&mut self, wins: &[Window]);
    /// Phase 3a+3b: probe audio (no lock), then re-query, record and freeze (X lock).
    /// `(hidden_now, frozen_front)` for the cancel snapshot; `None` if X went away.
    fn record_and_freeze(&mut self, visible: &[(Window, u32)], front: Option<u32>) -> Option<(Vec<Window>, Vec<u32>)>;
    /// Write the cancel snapshot.
    fn snapshot(&mut self, hidden_now: Vec<Window>, frozen_front: Vec<u32>, front: Option<u32>);
    /// Arm the post-Home guard for `gen` (conditional itself; see `arm_guard`).
    fn arm(&mut self, gen: u64);
}

/// A hide's control flow. Every step that puts something BACK on screen (deck recovery, the
/// partial-unmap rollback, the failed-settle rollback) and everything that outlives the hide
/// (snapshot, guard) commits through `if_current(gen)`, exactly like the success path's
/// reclaim. A launch that lands at any point before such a step vetoes it (the windows stay
/// hidden and recorded), and one that lands while it is committing waits for it.
fn hide_flow(gen: u64, ops: &mut impl HideOps) -> bool {
    let _ = if_current(gen, || ops.recover_deck());
    let start = match ops.unmap_front() {
        HideUnmap::GameBehind { visible, front } => match ops.cover_app(gen) {
            Reclaim::Done(true) => ops.unmap_covered(visible, front),
            Reclaim::Stale => {
                tracing::info!("switcher: a launch superseded this Guide action");
                return false;
            }
            // Nothing was hidden, so there is nothing to put back.
            Reclaim::Done(false) | Reclaim::Refused => {
                tracing::warn!("switcher: Home could not take focus; the app stays in front");
                return false;
            }
        },
        start => start,
    };
    let (visible, front, wins) = match start {
        HideUnmap::Done(home) => return home,
        HideUnmap::NotOurs => return ops.cover_foreign(gen),
        HideUnmap::GameBehind { .. } => return false, // unmap_covered never answers this
        HideUnmap::Partial(unmapped) => {
            // Never freeze or claim Home on a partial unmap. Put back what went, unless a
            // launch superseded us: then it stays hidden (recorded), not over the launch.
            if if_current(gen, || ops.restore(&unmapped)).is_none() {
                ops.keep_hidden(&unmapped);
            }
            return false;
        }
        HideUnmap::Unmapped { visible, front, wins } => (visible, front, wins),
    };
    let superseded = match ops.settle(&wins, gen) {
        Settle::Home => false,
        Settle::Superseded => true,
        Settle::Failed => {
            // Better the app back in front than a silent fall-through to Steam, but only for a
            // hide nothing newer has superseded. The verdict can be Failed BECAUSE of the
            // launch (its Steam watch makes a game look live), or a launch can land right
            // after a genuine Failed verdict. Either way this is the commit point.
            if if_current(gen, || ops.restore(&wins)).is_some() {
                tracing::warn!("switcher: Home could not take focus; restored the app");
                return false;
            }
            true
        }
    };
    // Superseded: the user has moved on. Do not put the app back over their choice. Its windows
    // stay hidden and are recorded below, but this hide claims no Home, snapshot or guard.
    if superseded {
        tracing::info!("switcher: a launch superseded this Guide action; the app stays hidden");
    }
    let Some((hidden_now, frozen_front)) = ops.record_and_freeze(&visible, front) else { return false };
    if superseded { return false; }
    // The snapshot and the guard belong to this hide's generation. A launch since phase 1
    // vetoes both, atomically (`if_current`, then the guard's compare-and-swap).
    if if_current(gen, || ops.snapshot(hidden_now, frozen_front, front)).is_some() {
        ops.arm(gen); // Steam may answer the same Guide press with Big Picture
    }
    true // Home was reached in phase 2 either way
}

/// Unmap a hide's windows, in this order.
fn unmap_all(conn: &RustConnection, visible: Vec<(Window, u32)>, front: Option<u32>) -> HideUnmap {
    let wins: Vec<Window> = visible.iter().map(|&(w, _)| w).collect();
    let failed = set_mapped(conn, &wins, false);
    if !failed.is_empty() {
        // The rollback is hide_flow's call (outside this lock; it commits first).
        return HideUnmap::Partial(wins.iter().copied().filter(|w| !failed.contains(w)).collect());
    }
    HideUnmap::Unmapped { visible, front, wins }
}

/// The real X11/process side of `hide_flow`.
struct XHide;

impl HideOps for XHide {
    fn recover_deck(&mut self) {
        let _ = with_x11(|conn, _| remap_deck(conn));
    }

    fn unmap_front(&mut self) -> HideUnmap {
        with_x11(|conn, root| {
            let visible = visible_owned(conn, root, &crate::watchdog::live_groups());
            let front = foreground_group(conn, root, &visible);
            let on_deck = front.is_none() && deck_is_focused(conn, root);
            let start = hide_start(front, on_deck, || {
                gamescope_focused_window(conn, root).is_some_and(|w| crate::aside::is_windows_program(conn, w))
                    || steam_game_present(conn, root)
            });
            match start {
                HideStart::NotOurs => return HideUnmap::NotOurs,
                HideStart::AlreadyHome => {
                    // Overview opened from Home: cancel stays Home. STOPPED/LEADERLESS retain
                    // their own identity-checked records for close-all and session-exit recovery.
                    deck_home();
                    return HideUnmap::Done(true);
                }
                HideStart::GameBehind | HideStart::Unmap => {}
            }
            // An app can have several windows (web tiles share one browser). The one in front
            // goes last here, so it is also mapped last on the way back: that is what puts it
            // in front again.
            let mut visible = visible;
            if let Some(win) = gamescope_focused_window(conn, root) {
                visible.sort_by_key(|&(w, _)| w == win);
                if front.is_some() { remember(Seen::Window(win)); }
            }
            if start == HideStart::GameBehind { return HideUnmap::GameBehind { visible, front }; }
            unmap_all(conn, visible, front)
        })
        .unwrap_or(HideUnmap::Done(false))
    }

    fn cover_app(&mut self, gen: u64) -> Reclaim {
        raise_deck(gen, Over::AnyWindow)
    }

    fn unmap_covered(&mut self, visible: Vec<(Window, u32)>, front: Option<u32>) -> HideUnmap {
        if let Some(&(win, _)) = visible.last() { crate::aside::wait_until_minimised(win); } // was in front
        with_x11(|conn, _| unmap_all(conn, visible, front)).unwrap_or(HideUnmap::Done(false))
    }

    fn cover_foreign(&mut self, gen: u64) -> bool {
        home_from_foreign(gen, true)
    }

    fn settle(&mut self, wins: &[Window], gen: u64) -> Settle {
        settle_on_deck(wins, gen)
    }

    fn restore(&mut self, wins: &[Window]) {
        let _ = with_x11(|conn, _| set_mapped(conn, wins, true));
    }

    fn keep_hidden(&mut self, wins: &[Window]) {
        let mut hidden = crate::sync::lock_or_recover(&HIDDEN, "switcher.HIDDEN");
        for &win in wins {
            if !hidden.contains(&win) { hidden.push(win); }
        }
    }

    fn record_and_freeze(&mut self, visible: &[(Window, u32)], front: Option<u32>) -> Option<(Vec<Window>, Vec<u32>)> {
        // Phase 3a (no lock): the audio probe (pactl, up to 3 s) runs OUTSIDE X11, so the
        // gamepad's front-ness polls never wait behind it.
        // A game is paused whether it can be heard or not, and wherever its processes are.
        let (games, mut candidates): (Vec<u32>, Vec<u32>) =
            freeze_candidates(visible, &[]).into_iter().partition(|&g| crate::watchdog::runs_a_game(g));
        candidates.iter().for_each(|&g| crate::film::wait(g));
        // SIGSTOP reaches a process group. An app that runs outside the one we launched (umu
        // gives a game a session of its own) would keep going while its launcher stands still.
        let outside = with_x11(|conn, _| visible.iter()
            .filter(|&&(w, g)| window_pid(conn, w).is_none_or(|p| pgid_of(p) != g))
            .map(|&(_, g)| g).collect::<Vec<u32>>()).unwrap_or_else(|| candidates.clone());
        candidates.retain(|g| !outside.contains(g));
        let audible = if candidates.is_empty() { Vec::new() } else { audible_groups(&candidates) };
        // Phase 3b (X lock): record and freeze what this hide took away and is STILL hidden,
        // re-queried right before the SIGSTOPs. TRANSITION already keeps the switcher's own
        // actions out of the gap since phase 1. The re-query covers anything else.
        with_x11(|conn, root| {
            let now = visible_owned(conn, root, &crate::watchdog::live_groups());
            // Each window by itself: an app that put one of its windows back meanwhile would lose the
            // others, they are neither on screen nor known as hidden then.
            let wins: Vec<Window> = visible.iter().map(|&(w, _)| w).filter(|w| !now.iter().any(|(n, _)| n == w)).collect();
            self.keep_hidden(&wins);
            let viewable: Vec<u32> = now.into_iter().map(|(_, g)| g).collect();
            let visible = still_hidden(visible, &viewable);
            let still: Vec<u32> = candidates.iter().copied()
                .filter(|g| visible.iter().any(|&(_, v)| v == *g)).collect();
            let frozen_now = freeze_groups(&still, &audible);
            for &g in games.iter().filter(|&&g| visible.iter().any(|&(_, v)| v == g)) {
                crate::watchdog::pause_group(g);
            }
            // Snapshot THIS hide's effect (not the whole HIDDEN/STOPPED backlog): a deck
            // dismissed without picking a card restores exactly what opening it took away —
            // apps hidden on an earlier deck round stay hidden.
            let hidden_now: Vec<Window> = visible.iter().filter(|&&(_, group)| Some(group) == front)
                .map(|&(win, _)| win).collect();
            let frozen_front: Vec<u32> = frozen_now.into_iter().filter(|g| Some(*g) == front).collect();
            (hidden_now, frozen_front)
        })
    }

    fn snapshot(&mut self, hidden_now: Vec<Window>, frozen_front: Vec<u32>, front: Option<u32>) {
        deck_home(); // forget what an earlier overview was opened on top of
        *crate::sync::lock_or_recover(&LAST_HIDE, "switcher.LAST_HIDE") = (hidden_now, frozen_front, front);
        // Its card comes first, also when it was started from a tile and never left before.
        if let Some(group) = front { remember_group(group); }
    }

    fn arm(&mut self, gen: u64) {
        pause_covered_steam_games(); // one that was behind the app
        guard_from_steam(gen, None);
    }
}

/// Undo the last `hide_all()` (deck dismissed without picking a card): SIGCONT the groups
/// that hide froze, then remap the windows it unmapped — the app that was in front comes
/// back. Without this, a Guide tap followed by a second tap / B / scrim click stranded the
/// foreground app invisible and (if silent) SIGSTOPped, with no way back but the deck.
pub fn deck_cancel() -> bool {
    let transition = deliberate();
    let foreign = crate::sync::lock_or_recover(&FOREIGN, "switcher.FOREIGN").is_some_and(|f| f.under_overview);
    if foreign && session_ok() {
        deck_home();
        // Not back in front: then it closed meanwhile, and Home is where we are.
        let _ = back_to_foreign(transition.gen);
        return true;
    }
    deck_cancel_locked(transition.gen)
}

#[cfg(test)]
static CANCEL_BODY_RUNS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// `deck_cancel` body. Caller holds TRANSITION for generation `gen`. Re-showing the app the
/// overview hid is a restore, so the whole body commits through `if_current(gen)`, like
/// every other restore. A launch that landed first vetoes it (snapshot kept, the app stays
/// hidden and recoverable), and one that lands meanwhile waits for it, off the UI thread.
fn deck_cancel_locked(gen: u64) -> bool {
    let front = crate::sync::lock_or_recover(&LAST_HIDE, "switcher.LAST_HIDE").2;
    match front {
        Some(group) => until_it_comes(group, gen, || deck_cancel_once(gen)),
        None => deck_cancel_once(gen),
    }
}

fn deck_cancel_once(gen: u64) -> bool {
    if_current(gen, || {
        let front = crate::sync::lock_or_recover(&LAST_HIDE, "switcher.LAST_HIDE").2;
        // Closed on its card, and not gone yet: a game has seconds to save. Home is where we are.
        if front.is_some_and(crate::watchdog::group_is_closing) {
            deck_home();
            return true;
        }
        if let Some(group) = front { crate::pause::resume(group); }
        let mut aside = crate::aside::Aside::default();
        let back = deck_cancel_body(&mut aside);
        if back { aside.until_settled(); }
        if let Some(group) = front.filter(|_| !back) { crate::watchdog::pause_launched_game(group); }
        back
    }).unwrap_or(false)
}

fn deck_cancel_body(aside: &mut crate::aside::Aside) -> bool {
    #[cfg(test)]
    CANCEL_BODY_RUNS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    if !session_ok() {
        return false;
    }
    with_x11(|conn, root| {
        let (wins, groups, foreground) = crate::sync::lock_or_recover(&LAST_HIDE, "switcher.LAST_HIDE").clone();
        let Some(group) = foreground else { return true; }; // overview opened from Home
        let owned = windows_of_group(conn, root, group);
        let restore: Vec<Window> = wins.into_iter().filter(|w| owned.contains(w)).collect();
        if restore.is_empty() {
            // Its windows are gone, closed on its card for instance, though a Windows game needs
            // seconds until its last process is: Home is where we are then. Unless X failed,
            // which looks the same here and leaves the snapshot for another try.
            if !conn.get_input_focus().is_ok_and(|c| c.reply().is_ok()) { return false; }
            deck_home();
            return true;
        }
        if let Some(&last) = restore.last() { aside.make_room(conn, root, last, &restore); }
        let failed = set_mapped(conn, &restore, true);
        if !failed.is_empty() {
            let succeeded: Vec<Window> = restore.iter().copied().filter(|w| !failed.contains(w)).collect();
            let _ = set_mapped(conn, &succeeded, false);
            return false; // keep snapshot and STOPPED for retry
        }
        let prior = if groups.contains(&group) {
            crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED")
                .iter().find(|f| f.group == group).cloned()
        } else { None };
        if prior.is_some() && !cont_group(group) {
            let _ = set_mapped(conn, &restore, false);
            return false;
        }
        if !wait_for_group_focus(conn, root, group) {
            let _ = set_mapped(conn, &restore, false);
            repark_after_failed_focus(conn, &restore, group, prior);
            return false; // retain LAST_HIDE for retry
        }
        crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED").retain(|f| f.group != group);
        crate::film::go_on(group);
        remember_group(group);
        *crate::sync::lock_or_recover(&LAST_HIDE, "switcher.LAST_HIDE") = (Vec::new(), Vec::new(), None);
        crate::sync::lock_or_recover(&HIDDEN, "switcher.HIDDEN").retain(|w| !restore.contains(w));
        true
    })
    .unwrap_or(false)
}

/// Explicit Home selection retains hidden groups but drops the cancel snapshot.
pub fn deck_home() {
    if let Some(f) = crate::sync::lock_or_recover(&FOREIGN, "switcher.FOREIGN").as_mut() {
        f.under_overview = false;
    }
    *crate::sync::lock_or_recover(&LAST_HIDE, "switcher.LAST_HIDE") = (Vec::new(), Vec::new(), None);
}

fn wait_for_group_focus(conn: &RustConnection, root: Window, group: u32) -> bool {
    for _ in 0..10 {
        let visible = visible_owned(conn, root, &[group]);
        if foreground_group(conn, root, &visible) == Some(group) { return true; }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    false
}

/// The URL in a browser command line: `--app=<url>`, or the bare URL Firefox gets.
fn page_url(arg: &str) -> Option<&str> {
    let url = arg.strip_prefix("--app=").unwrap_or(arg);
    (url.starts_with("https://") || url.starts_with("http://")).then_some(url)
}

/// What makes two launches the same program: the command's name, or the app id for a Flatpak.
fn program(exec: &[String]) -> Option<&str> {
    let (cmd, args) = exec.split_first()?;
    let name = cmd.rsplit('/').next()?;
    if name != "flatpak" { return Some(name); }
    args.iter().skip_while(|a| *a != "run").skip(1).find(|a| !a.starts_with('-')).map(String::as_str)
}

/// The live apps that run the program `exec` starts.
fn same_program(exec: &[String]) -> Vec<crate::watchdog::LiveApp> {
    let mut apps = crate::watchdog::live_apps();
    apps.retain(|a| program(&a.exec).is_some() && program(&a.exec) == program(exec));
    apps
}

/// Is a copy of the program that `exec` starts open, besides app `group`? Many programs run only
/// once: a second start hands its work to that one and ends, some of them with an error code.
pub(crate) fn other_copy_open(group: u32, exec: &[String]) -> bool {
    same_program(exec).iter().any(|a| a.group != group)
}

/// The web tiles' pages opened so far, as (window name, URL). The name has no query, so two
/// pages can share one, and then nothing says which window shows which.
static PAGES: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// Note that `url` gets opened under `name`. Returns whether a window of that name can only be
/// this page.
fn note_page(pages: &mut Vec<(String, String)>, name: &str, url: &str) -> bool {
    let sure = !pages.iter().any(|(n, u)| n == name && u != url);
    if !pages.iter().any(|(_, u)| u == url) { pages.push((name.into(), url.into())); }
    sure
}

/// The instance part of WM_CLASS that Chromium gives an `--app=<url>` window: host and path,
/// `/` as `_`, without port, query and outer underscores. It keeps it when the page moves on.
fn web_app_instance(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let rest = rest.split(['?', '#']).next()?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.split(':').next()?.to_ascii_lowercase();
    let name = format!("{host}__{}", path.replace('/', "_"));
    Some(name.trim_matches('_').to_string()).filter(|n| !n.is_empty())
}

pub(crate) fn wm_instance(conn: &RustConnection, win: Window) -> Option<String> {
    let prop = conn.get_property(false, win, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256).ok()?.reply().ok()?;
    Some(String::from_utf8_lossy(prop.value.split(|&b| b == 0).next()?).into_owned())
}

/// The window in front shows the page of a Games tile: cloud gaming, where L3 is the game's own
/// (sprinting, mostly). Asked by page, because all web tiles share one browser. Firefox gives
/// its windows no such name, and the cloud gaming sites do not support it on Linux.
pub(crate) fn cloud_game_in_front() -> bool {
    let name = with_x11(|conn, root| wm_instance(conn, gamescope_focused_window(conn, root)?)).flatten();
    name.is_some_and(|n| is_games_page(&crate::config::load_or_create().apps, &n))
}

/// The player of process `pid` was paused just now. Was it a cloud game in the same browser, whose
/// stream has started? The browser takes that for one more page that plays (see
/// `apps::one_page_plays`), but music behind a game plays on. True once per game page: after that it
/// was somebody's wish.
pub(crate) fn cloud_game_paused_it(pid: u32) -> bool {
    static KNOWN: Mutex<Vec<Window>> = Mutex::new(Vec::new());
    let groups = crate::watchdog::live_groups();
    let Some(group) = owning_group(pid, &groups).filter(|_| cloud_game_in_front()) else { return false };
    let game = with_x11(|conn, root| gamescope_focused_window(conn, root).filter(|w| windows_of_group(conn, root, group).contains(w))).flatten();
    let mut known = crate::sync::lock_or_recover(&KNOWN, "switcher.cloud_game_paused_it");
    game.is_some_and(|w| !known.contains(&w) && { known.push(w); true })
}

fn is_games_page(apps: &[crate::apps::App], window: &str) -> bool {
    apps.iter()
        .filter(|a| crate::apps::is_game_tile(a, crate::apps::catalog))
        .any(|a| page_of(&a.exec).and_then(web_app_instance).as_deref() == Some(window))
}

/// Menus, tooltips and notices: windows an app places itself, outside the window manager.
fn is_popup(conn: &RustConnection, win: Window) -> bool {
    conn.get_window_attributes(win).ok().and_then(|c| c.reply().ok()).is_some_and(|a| a.override_redirect)
}

/// The page a launch opens, if it opens one.
fn page_of(exec: &[String]) -> Option<&str> {
    exec.iter().skip(1).find_map(|a| page_url(a))
}

/// Can `app`, which runs the same program, have the window of the tile that starts `exec`? A page
/// can be in any of the browser's launches, and so can the window of a plain browser tile when a
/// web tile started the browser. Anything else is only in what its own tile started: another
/// tile's window of that program is something different.
fn may_have_tile(app: &crate::watchdog::LiveApp, id: Option<&str>, exec: &[String]) -> bool {
    let tile = |id: &str| id.split('#').next().map(str::to_string);
    page_of(exec).is_some()
        || (exec.len() == 1 && page_of(&app.exec).is_some())
        || (id.is_some() && app.id.as_deref().and_then(tile) == id.and_then(tile))
}

/// The tile of something was pressed whose window `win` is open: bring it back. True also if it did
/// not come to the front: then it is still open, and a start would be a second copy. False if the
/// window went away meanwhile. Caller holds TRANSITION for `gen`.
fn bring_back(group: u32, win: Window, gen: u64) -> bool {
    if show_window_locked(group, win, gen) { return true; }
    let open = with_x11(|conn, root| app_windows(conn, root, group).contains(&win)) == Some(true);
    if open { tracing::warn!("switcher: group {group} is open, but did not come to the front"); }
    open
}

/// What `show_if_open` did.
pub(crate) enum Open {
    /// The tile is open and in front now: nothing to start.
    Shown,
    /// Start it. These hidden apps of the same program were frozen and run again, so that they
    /// can answer; pass them to `freeze_again` after the start.
    Start(Vec<u32>),
}

/// Before `exec` is started for the tile of launch id `id`: if it is already open, bring it to
/// the front. Otherwise make sure the program can start.
///
/// Many programs run only once: a second start asks the running one to do the work and exits.
/// All web tiles and a plain browser tile share one browser, and Heroic starts its games that
/// way. One that Guide froze cannot answer; after 20 s Chromium and Electron kill it and take
/// over, so the first app was gone.
///
/// An enhanced tile (enhance.rs) is the page's window too, whatever the tile is set to now, but
/// has a browser of its own: `wake_browser` is false when one is about to start, and opening
/// any other page leaves it asleep.
pub(crate) fn show_if_open(id: Option<&str>, exec: &[String], wake_browser: bool) -> Open {
    if !session_ok() { return Open::Start(Vec::new()); }
    crate::watchdog::wait_while_closing(|| same_program(exec).iter()
        .any(|a| may_have_tile(a, id, exec) && crate::watchdog::group_is_closing(a.group)));
    let same = same_program(exec);
    let url = page_of(exec);
    // The session sees only its gamescope's window, so go by the address it was started with.
    let enhanced = url.and_then(|url| crate::watchdog::live_apps().into_iter()
        .find(|a| page_of(&a.exec) == Some(url) && crate::enhance::is_enhanced(a.group)));
    let name = url.and_then(web_app_instance);
    let (sure, pages) = {
        let mut pages = crate::sync::lock_or_recover(&PAGES, "switcher.PAGES");
        if url.is_some() && same.is_empty() { pages.clear(); } // a new browser has none of them
        let mut noted = pages.clone();
        let sure = name.as_deref().zip(url).is_some_and(|(n, u)| note_page(&mut noted, n, u));
        // An enhanced page, open or about to start, is not in the shared browser.
        if wake_browser && enhanced.is_none() { pages.clone_from(&noted); }
        (sure, noted)
    };
    if same.is_empty() && enhanced.is_none() { return Open::Start(Vec::new()); }
    // Waits for a Guide press still being carried out: it may be about to freeze the app.
    let transition = deliberate();
    let found = with_x11(|conn, root| {
        if let Some(w) = enhanced.as_ref().and_then(|a| Some((a.group, *app_windows(conn, root, a.group).first()?))) {
            return Some(w);
        }
        same.iter().filter(|a| may_have_tile(a, id, exec)).find_map(|a| {
            let wins = app_windows(conn, root, a.group);
            if url.is_some() {
                return wins.into_iter().find(|&w| sure && wm_instance(conn, w) == name).map(|w| (a.group, w));
            }
            // A plain browser tile is not the page that a web tile opened in that browser, nor
            // that page's "To exit full screen" bubble, a window without a name.
            let is_page = |w: Window| wm_instance(conn, w).is_some_and(|i| pages.iter().any(|(n, _)| *n == i));
            let has_page = wins.iter().any(|&w| is_page(w));
            wins.into_iter().find(|&w| !is_page(w) && !(has_page && is_popup(conn, w))).map(|w| (a.group, w))
        })
    }).flatten();
    if found.is_some_and(|(group, win)| bring_back(group, win, transition.gen)) {
        tracing::info!("switcher: {} is already open; showing it", id.unwrap_or("the page"));
        return Open::Shown;
    }
    if !wake_browser { return Open::Start(Vec::new()); }
    Open::Start(thaw_hidden(&same.iter().map(|a| a.group).collect::<Vec<_>>()))
}

/// An app opened a link that frozen app `group` has to show (see `links`): bring it in front of
/// that app, which stays awake behind it, because a login often reports back to it. From Home
/// nothing comes up by itself; there it is only woken.
pub(crate) fn wake_for_link(group: u32) {
    let transition = deliberate();
    let shown = with_x11(deck_is_focused) == Some(false) && if_current(transition.gen, || {
        let mut aside = crate::aside::Aside::default();
        show_group_body(group, true, None, &mut aside)
    }).unwrap_or(false);
    if !shown { thaw_hidden(&[group]); }
}

/// Let frozen groups and paused games run again, without showing them. Returns those.
pub(crate) fn thaw_hidden(groups: &[u32]) -> Vec<u32> {
    let mut thawed = Vec::new();
    for &group in groups {
        let paused = crate::pause::resume(group);
        let frozen = crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED").iter().any(|f| f.group == group);
        if frozen && cont_group(group) {
            tracing::info!("switcher: thawed hidden group {group}");
            crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED").retain(|f| f.group != group);
            thawed.push(group);
        } else if paused {
            thawed.push(group);
        }
    }
    thawed
}

/// A button of the music player `pid` was pressed (card, phone). If it is frozen with its app it
/// hears nothing: wake that app, it stays behind Home. True if it was asleep.
pub(crate) fn wake_player(pid: u32) -> bool {
    let frozen: Vec<u32> = frozen_groups().into_iter().map(|(group, _)| group).collect();
    let Some(group) = owning_group(pid, &frozen) else { return false };
    // Waits for a Guide press still being carried out: it may be about to show or close the app.
    // Not `deliberate`: no window moves, and the guard that keeps Steam off Home goes on.
    let _transition = crate::sync::lock_or_recover(&TRANSITION, "switcher.TRANSITION");
    !thaw_hidden(&[group]).is_empty()
}

/// `launched` was started and `thawed` woken for it. If it handed its work to one of them, it
/// exits and they stay awake. If it opens a window of its own, it is a separate copy (a second
/// game in the same emulator), and the hidden ones go back to sleep.
pub(crate) fn freeze_again(thawed: Vec<u32>, launched: u32) {
    if thawed.is_empty() { return; }
    std::thread::spawn(move || {
        for _ in 0..60 {
            std::thread::sleep(std::time::Duration::from_millis(500));
            if !crate::watchdog::live_groups().contains(&launched) { return; }
            if !has_window(launched) { continue; }
            sleep_again(&thawed);
            return;
        }
    });
}

/// Freeze or pause those of `thawed` again that are still hidden.
fn sleep_again(thawed: &[u32]) {
    if thawed.is_empty() { return; }
    let audible = audible_groups(thawed);
    // No Guide press or launch may show one of them between the look and the freeze.
    let _transition = crate::sync::lock_or_recover(&TRANSITION, "switcher.TRANSITION");
    let live = crate::watchdog::live_groups();
    with_x11(|conn, root| {
        let visible = visible_owned(conn, root, thawed);
        let (games, hidden): (Vec<u32>, Vec<u32>) = thawed.iter().copied()
            .filter(|g| live.contains(g) && !visible.iter().any(|(_, v)| v == g))
            .partition(|&g| crate::watchdog::runs_a_game(g));
        freeze_groups(&hidden, &audible);
        games.into_iter().for_each(crate::watchdog::pause_group);
    });
}

/// Show app `group` with `win` in front of its other windows. Caller holds TRANSITION.
fn show_window_locked(group: u32, win: Window, gen: u64) -> bool {
    {
        let mut hidden = crate::sync::lock_or_recover(&HIDDEN, "switcher.HIDDEN");
        if hidden.contains(&win) { hidden.retain(|&w| w != win); hidden.push(win); } // comes back in front
    }
    let shown = show_group_locked(group, gen);
    if shown { raise_window(win); }
    shown
}

/// The tile of a Lutris or Heroic game was pressed and the game may be running already, `pids`
/// being its processes: then bring it back. An open launcher runs the game in its own group, not
/// in one of the tile's, and it would start the game a second time. True as well while it is still
/// starting and has no window yet.
pub(crate) fn show_library_game(pids: &[(u32, u64)]) -> bool {
    if !session_ok() || pids.is_empty() { return false; }
    // Waits for a Guide press still being carried out: it may be about to hide the game.
    let transition = deliberate();
    let owner = |conn: &RustConnection, w: Window| window_pid(conn, w).filter(|p| pids.iter().any(|(q, _)| q == p));
    let found = with_x11(|conn, root| {
        let ours = crate::watchdog::live_groups().into_iter().find_map(|group| {
            let win = app_windows(conn, root, group).into_iter().find(|&w| owner(conn, w).is_some())?;
            Some((win, Some(group), 0))
        });
        // The launcher was started outside OmniDeck.
        ours.or_else(|| focusable_windows(conn, root).into_iter().find_map(|w| Some((w, None, owner(conn, w)?))))
    }).flatten();
    match found {
        Some((win, Some(group), _)) => bring_back(group, win, transition.gen),
        Some((win, None, pid)) => {
            if with_x11(|conn, root| gamescope_focused_window(conn, root) == Some(win)) == Some(true) { return true; }
            crate::pause::resume_any_of(pids);
            *crate::sync::lock_or_recover(&FOREIGN, "switcher.FOREIGN") =
                Some(Foreign { win, newest: true, under_overview: false, game: Some(pid) });
            // Not in front in time, but still there (gamescope stands still): it comes up when that goes
            // on. A start would be a second copy, see `bring_back`.
            back_to_foreign(transition.gen)
                || with_x11(|conn, _| conn.get_window_attributes(win).is_ok_and(|c| c.reply().is_ok())) == Some(true)
        }
        // Not for long: Wine's helpers can outlive a game, and its tile must work again.
        None => pids.iter().all(|&(_, start)| crate::watchdog::just_started(start)),
    }
}

/// Was the tile of launch id `id` pressed a moment ago, and the launcher it started has not come
/// up with the game yet? Then nothing carries the game's mark so far.
pub(crate) fn tile_is_starting(id: Option<&str>) -> bool {
    session_ok() && comes_up(&crate::watchdog::live_apps(), id, has_window).is_some()
}

/// The same for an app or a web tile: a second start would be a second copy, or one more window of
/// the same page.
pub(crate) fn app_is_starting(id: Option<&str>) -> bool {
    session_ok() && comes_up(&crate::watchdog::live_apps(), id, has_window).is_some_and(is_slow_start)
}

/// Is `app`, which has no window, still on its way to one? Not if it had one already and closed to
/// the tray, or started there: starting it again is how its window opens. A browser has no tray.
/// From a slow disk a big program needs longer than `APP_STARTING`, and then it is busy; one that
/// sits in the tray is not, or not for long: one that works there for ever still opens by its tile.
/// (A game's launcher may show a window before the game does, so games do not ask this.)
fn is_slow_start(app: &crate::watchdog::LiveApp) -> bool {
    !app.had_window
        && (web_tile(None, "", &app.exec).is_some()
            || crate::watchdog::younger_than(app.starttime, crate::watchdog::APP_STARTING)
            || (crate::watchdog::younger_than(app.starttime, LOADING) && is_working(app.group)))
}

/// The longest a program loads before its first window.
const LOADING: std::time::Duration = std::time::Duration::from_secs(120);

/// Do the processes of `group` compute (a tenth of a core or more) or wait for a disk? Takes up to 0.3 s.
fn is_working(group: u32) -> bool {
    let look = || group_members(group).iter().filter_map(|&(pid, _)| {
        let stat = crate::proc::read_proc(pid, "stat")?;
        let mut rest = stat.rsplit_once(')')?.1.split_whitespace();
        let on_disk = rest.next()? == "D";
        // Its own time and that of the commands it ran: fields 14 to 17.
        Some((on_disk, rest.skip(10).take(4).filter_map(|t| t.parse::<u64>().ok()).sum::<u64>()))
    }).fold((false, 0), |(any, sum), (disk, ticks)| (any | disk, sum + ticks));
    let (on_disk, before) = look();
    on_disk || (0..5).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(60));
        let (on_disk, ticks) = look();
        on_disk || ticks >= before + 3
    })
}

/// The launch of the same tile as launch id `id` that was started a moment ago and has no window.
fn comes_up<'a>(apps: &'a [crate::watchdog::LiveApp], id: Option<&str>, has_window: impl Fn(u32) -> bool) -> Option<&'a crate::watchdog::LiveApp> {
    let tile = |id: &str| id.split('#').next().map(str::to_string);
    let tile_id = id.and_then(tile)?;
    apps.iter().find(|a| {
        a.id.as_deref().and_then(tile).as_deref() == Some(&*tile_id)
            // A starter that ended at once has left its program behind, which is still coming up. After a
            // window, what is left are helpers: then it is over.
            && (a.survivors.is_empty() || !a.had_window)
            && !a.closing
            && crate::watchdog::just_started(a.starttime)
            && !has_window(a.group)
    })
}

/// Put `win` in front of its app's other windows: gamescope focuses the one mapped last.
fn raise_window(win: Window) {
    let _ = with_x11(|conn, root| {
        if gamescope_focused_window(conn, root) == Some(win) { return; }
        let _ = set_mapped(conn, &[win], false);
        let _ = set_mapped(conn, &[win], true);
    });
}

/// A failed focus transfer after SIGCONT must not leave a stale STOPPED record for a
/// running process, or lose the only identity-checked handle when its leader vanished.
fn repark_after_failed_focus(conn: &RustConnection, wins: &[Window], group: u32, prior: Option<Frozen>) {
    let Some(prior) = prior else { return };
    let still_viewable = wins.iter().any(|w| conn.get_window_attributes(*w).ok()
        .and_then(|c| c.reply().ok()).is_some_and(|a| a.map_state == MapState::VIEWABLE));
    let refrozen = if still_viewable { None } else { stop_group(group) };
    let mut stopped = crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED");
    stopped.retain(|f| f.group != group);
    if let Some(f) = refrozen { stopped.push(f); }
    else {
        drop(stopped);
        remember_leaderless(&prior); // close-all can still reach verified survivors
        tracing::warn!("switcher: could not re-freeze group {group} after failed focus");
    }
}

fn rollback_show(conn: &RustConnection, wins: &[Window], was_visible: &[Window]) {
    let newly_shown: Vec<Window> = wins.iter().copied().filter(|w| !was_visible.contains(w)).collect();
    let failed_hide = set_mapped(conn, &newly_shown, false);
    if !failed_hide.is_empty() { tracing::warn!("switcher: rollback could not re-hide {} window(s)", failed_hide.len()); }
    let failed_restore = set_mapped(conn, was_visible, true);
    if !failed_restore.is_empty() {
        let mut hidden = crate::sync::lock_or_recover(&HIDDEN, "switcher.HIDDEN");
        for win in failed_restore { if !hidden.contains(&win) { hidden.push(win); } }
        tracing::warn!("switcher: could not restore a previously mapped window");
    }
}

/// Bring ONE launched app group to the front (the deck-switcher's "open this card"): map
/// its toplevels, then resume it if frozen. Other apps stay hidden. Returns true on success.
///
/// Choosing an app is a deliberate move, so it cancels the Home guard the overview's hide
/// armed. Otherwise Steam's late answer to the Guide press maps Big Picture and the guard puts
/// Home over the app just picked. Covers deck cards and Now Playing (`switch_app(id)`) alike.
pub fn show_group(group: u32) -> bool {
    let game = crate::watchdog::steam_game_of(group);
    let transition = deliberate();
    match game {
        Some(game) => show_steam_game_locked(&game, transition.gen),
        None => show_group_locked(group, transition.gen),
    }
}

#[cfg(test)]
static SHOW_BODY_RUNS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A game that an open Lutris or Heroic ran has ended. If Home is in front now: pause the other
/// games of theirs behind it. The launcher was woken for the one that ended, and they with it. The
/// launcher itself runs on, it may be starting the next one.
pub(crate) fn pause_hidden_games() {
    if !session_ok() { return; }
    // No Guide press or launch may show one of them between the look and the pause.
    let _transition = crate::sync::lock_or_recover(&TRANSITION, "switcher.TRANSITION");
    let hidden: Vec<u32> = with_x11(|conn, root| {
        if !deck_is_focused(conn, root) { return Vec::new(); }
        // Not what was told to close a moment ago: it may be saving.
        crate::watchdog::live_groups().into_iter().filter(|&g| !crate::watchdog::group_is_closing(g))
            .flat_map(|g| hidden_of_group(conn, root, g))
            .filter_map(|w| window_pid(conn, w)).collect()
    }).unwrap_or_default();
    for pid in hidden {
        // One that Home was put in front of is stopped already, with its whole group.
        if !is_stopped(pid) { crate::watchdog::pause_handed_off_game(pid); }
    }
}

fn is_stopped(pid: u32) -> bool {
    crate::proc::read_proc(pid, "stat").is_some_and(|s| {
        s.rsplit_once(')').is_some_and(|(_, rest)| rest.trim_start().starts_with('T'))
    })
}

/// How long gamescope may stand still while an app is brought back.
const COMES_BACK_WITHIN: std::time::Duration = std::time::Duration::from_secs(5);

/// `show` brings app `group` back in front of Home. gamescope can stand still for a moment (the
/// picture mode changes, the card is busy), and then no window comes up in time. Given up at once,
/// the app was frozen again, and came up like that as soon as gamescope went on. So try again while
/// Home is still in front and nothing newer was asked for. Caller holds TRANSITION for `gen`.
fn until_it_comes(group: u32, gen: u64, show: impl Fn() -> bool) -> bool {
    let until = std::time::Instant::now() + COMES_BACK_WITHIN;
    while !show() {
        // Not if something was started since (between two attempts a launch does not wait): its window
        // can have the number of one that is gone, and would be put away.
        let waits = if_current(gen, || with_x11(|conn, root| {
            let wins = app_windows(conn, root, group);
            let Some(front) = gamescope_focused_window(conn, root) else { return !wins.is_empty() };
            // Another app that was asked for in the same moment, given up and frozen: it came up late.
            let late = !wins.contains(&front) && crate::sync::lock_or_recover(&HIDDEN, "switcher.HIDDEN").contains(&front);
            if late { let _ = set_mapped(conn, &[front], false); }
            // One of its own in front: gamescope went on just as `show` gave up.
            !wins.is_empty() && (late || wins.contains(&front) || deck_is_focused(conn, root))
        })).flatten();
        if waits != Some(true) || generation() != gen { return false; }
        if std::time::Instant::now() >= until {
            wake_if_it_comes(group, gen);
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    true
}

/// `until_it_comes` has given up on `group` and frozen it again, but gamescope still has the request
/// to show it in its queue, and carries it out when it goes on. Then it was asked for after all:
/// finish what the press began, unless something newer was asked for. In front and frozen it would
/// take no key.
fn wake_if_it_comes(group: u32, gen: u64) {
    std::thread::spawn(move || {
        for _ in 0..240 {
            std::thread::sleep(std::time::Duration::from_millis(250));
            if generation() != gen { return; }
            let came = with_x11(|conn, root| {
                gamescope_focused_window(conn, root).is_some_and(|front| app_windows(conn, root, group).contains(&front))
            });
            if came != Some(true) { continue; }
            let _transition = crate::sync::lock_or_recover(&TRANSITION, "switcher.TRANSITION");
            if show_group_once(group, gen) { tracing::info!("switcher: group {group} came up late"); }
            return;
        }
    });
}

/// `show_group` body. Caller holds TRANSITION (`deliberate`) for generation `gen`.
///
/// The body maps the app AND, on failure, `rollback_show` re-maps what was visible before. Both
/// put windows on screen, so the whole body commits through `if_current(gen)`. A launch that
/// landed first vetoes the show (nothing is touched), and one landing mid-show waits for the
/// show and any rollback to finish (off the UI thread), instead of being covered by them.
fn show_group_locked(group: u32, gen: u64) -> bool {
    until_it_comes(group, gen, || show_group_once(group, gen))
}

fn show_group_once(group: u32, gen: u64) -> bool {
    if_current(gen, || {
        // Hidden last = was in front (see `unmap_front`).
        let front = with_x11(|conn, root| {
            let wins = windows_of_group(conn, root, group);
            crate::sync::lock_or_recover(&HIDDEN, "switcher.HIDDEN").iter().rev().copied().find(|w| wins.contains(w))
        }).flatten();
        crate::pause::resume(group);
        let mut aside = crate::aside::Aside::default();
        let shown = show_group_body(group, false, front, &mut aside);
        if !shown { crate::watchdog::pause_launched_game(group); }
        if let Some(win) = front.filter(|_| shown) { raise_window(win); }
        if shown { aside.until_settled(); }
        shown
    }).unwrap_or(false)
}

/// `over_app`: also when another of our apps is in front.
fn show_group_body(group: u32, over_app: bool, front: Option<Window>, aside: &mut crate::aside::Aside) -> bool {
    #[cfg(test)]
    SHOW_BODY_RUNS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    if !session_ok() || !crate::watchdog::live_groups().contains(&group) { return false; }
    with_x11(|conn, root| {
        let visible = visible_owned(conn, root, &crate::watchdog::live_groups());
        let mut wins = app_windows(conn, root, group);
        if wins.is_empty() { return false; }
        wins.reverse(); // gamescope focuses the one mapped last
        // A game that an open Lutris or Heroic runs comes back alone. The launcher's own window was
        // behind Home before the game; brought back with it, it would be in front after the game.
        let game = front.or(wins.last().copied()).and_then(|w| window_pid(conn, w))
            .and_then(crate::watchdog::handed_off_processes);
        if let Some(game) = game {
            crate::pause::resume_any_of(&game); // paused by itself, see `pause_hidden_games`
            wins.retain(|&w| visible.iter().any(|&(v, _)| v == w)
                || window_pid(conn, w).is_some_and(|pid| game.iter().any(|&(p, _)| p == pid)));
        }
        let already_focused = foreground_group(conn, root, &visible) == Some(group);
        let on_deck = deck_is_focused(conn, root);
        let on_app = over_app && foreground_group(conn, root, &visible).is_some();
        if !on_deck && !already_focused && !on_app { return false; } // never raise over Steam/foreign focus
        let was_visible: Vec<Window> = visible.iter().filter(|&&(_, g)| g == group).map(|&(w, _)| w).collect();
        if on_deck && !was_visible.is_empty() {
            let resisted = set_mapped(conn, &was_visible, false);
            if !resisted.is_empty() {
                rollback_show(conn, &wins, &was_visible);
                return false;
            }
        }
        if let Some(win) = front.or(wins.last().copied()) { aside.make_room(conn, root, win, &wins); }
        let failed = set_mapped(conn, &wins, true);
        if failed.len() == wins.len() {
            rollback_show(conn, &wins, &was_visible);
            return false;
        }
        let prior = crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED")
            .iter().find(|f| f.group == group).cloned();
        if !cont_group(group) {
            rollback_show(conn, &wins, &was_visible);
            return false; // preserve STOPPED and cancel snapshot for retry
        }
        if on_deck && !wait_for_group_focus(conn, root, group) {
            rollback_show(conn, &wins, &was_visible);
            repark_after_failed_focus(conn, &wins, group, prior);
            return false;
        }
        crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED").retain(|f| f.group != group);
        crate::film::go_on(group);
        remember_group(group);
        *crate::sync::lock_or_recover(&LAST_HIDE, "switcher.LAST_HIDE") = (Vec::new(), Vec::new(), None);
        crate::sync::lock_or_recover(&HIDDEN, "switcher.HIDDEN")
            .retain(|w| !wins.contains(w) || failed.contains(w));
        true
    })
    .unwrap_or(false)
}

/// The STEAM_GAME atom (Steam stamps it on Big Picture — 769 — and on every game window;
/// OmniDeck stamps 769 on its own window in a session, which ownership already excludes by
/// pid). `None` only if the X server could not intern it, in which case nothing is skipped.
fn steam_game_atom(conn: &x11rb::rust_connection::RustConnection) -> Option<x11rb::protocol::xproto::Atom> {
    conn.intern_atom(false, b"STEAM_GAME").ok()?.reply().ok().map(|r| r.atom)
}

/// Does `win` carry a STEAM_GAME property? Such windows are never owned (see header).
fn is_steam_window(
    conn: &x11rb::rust_connection::RustConnection,
    win: Window,
    steam_game: Option<x11rb::protocol::xproto::Atom>,
) -> bool {
    steam_appid(conn, win, steam_game).is_some()
}

/// The STEAM_GAME value on `win` (769 = Big Picture / our own stamp, else a game's appid).
fn steam_appid(
    conn: &x11rb::rust_connection::RustConnection,
    win: Window,
    steam_game: Option<x11rb::protocol::xproto::Atom>,
) -> Option<u32> {
    let atom = steam_game?;
    let prop = conn.get_property(false, win, atom, AtomEnum::CARDINAL, 0, 1).ok()?.reply().ok()?;
    prop.value32().and_then(|mut v| v.next())
}

/// All toplevels (any map state) whose process belongs to `group` — used to re-map a
/// specific app's windows after they were unmapped (they're not VIEWABLE, so visible_owned
/// can't find them).
fn windows_of_group(
    conn: &x11rb::rust_connection::RustConnection,
    root: Window,
    group: u32,
) -> Vec<Window> {
    let steam_game = steam_game_atom(conn);
    let Ok(Ok(tree)) = conn.query_tree(root).map(|c| c.reply()) else { return Vec::new() };
    let mut out = Vec::new();
    for &win in &tree.children {
        if is_steam_window(conn, win, steam_game) {
            continue;
        }
        if window_pid(conn, win).is_some_and(|pid| owning_group(pid, &[group]).is_some()) {
            out.push(win);
        }
    }
    out
}

/// Freezing policy: SIGSTOP every just-hidden process group that is NOT audibly playing
/// (see header: background music is a feature; a silent hidden renderer is a space heater).
/// Windows that resisted unmap keep their group running — a still-visible window must not
/// freeze. Split in two so hide can probe audio (`audible_groups`, pactl) outside the X lock.
///
/// The distinct groups of `visible` that may be frozen at all. Exclude the WHOLE group when
/// ANY of its windows resisted unmap — filtering per-window let a two-window group freeze via
/// its unmapped sibling while the resister stayed on screen as a frozen, input-dead window.
fn freeze_candidates(visible: &[(Window, u32)], failed: &[Window]) -> Vec<u32> {
    let failed_groups: Vec<u32> =
        visible.iter().filter(|(w, _)| failed.contains(w)).map(|&(_, g)| g).collect();
    let mut candidates: Vec<u32> = visible
        .iter()
        .map(|&(_, g)| g)
        .filter(|g| !failed_groups.contains(g))
        .collect();
    candidates.sort_unstable();
    candidates.dedup();
    candidates
}

/// SIGSTOP each of `candidates` not in `audible`, recording it in STOPPED. Returns the groups
/// frozen by THIS call. `audible` comes from `audible_groups`, probed by the caller (hide
/// probes it outside the X lock).
fn freeze_groups(candidates: &[u32], audible: &[u32]) -> Vec<u32> {
    let mut frozen = Vec::new();
    let mut stopped = crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED");
    for &g in candidates {
        if audible.contains(&g) {
            tracing::info!("switcher: hidden group {g} is playing audio — left running");
            continue;
        }
        if stopped.iter().any(|f| f.group == g) {
            continue;
        }
        if let Some(record) = stop_group(g) {
            tracing::info!(
                "switcher: froze silent hidden group {g} ({} member(s))",
                record.members.len()
            );
            stopped.push(record);
            frozen.push(g);
        }
    }
    drop(stopped);
    if !frozen.is_empty() { crate::links::watch(); }
    frozen
}

/// The frozen groups with their processes.
pub(crate) fn frozen_groups() -> Vec<(u32, Vec<u32>)> {
    crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED").iter()
        .map(|f| (f.group, f.members.iter().map(|&(pid, _)| pid).collect())).collect()
}

/// SIGCONT everything `freeze_groups` stopped (dead groups just fail the kill).
/// Also the process-exit hook (lib.rs): frozen groups must not outlive the launcher —
/// SIGTERM can't wake a SIGSTOPped process, so exiting without this stranded them forever.
pub(crate) fn resume_stopped_groups() {
    crate::pause::resume_all();
    let stopped: Vec<Frozen> =
        std::mem::take(&mut *crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED"));
    // Put back anything that could NOT be thawed rather than dropping it: on the toggle path a
    // retained record means the next Guide press tries again, and on the exit path it is at
    // least visible in the log instead of silently stranded.
    let mut stuck = Vec::new();
    for f in stopped {
        match cont_frozen(&f) {
            Thaw::Done => {}
            // Left running with no LIVE_GROUPS entry — keep a handle so close-all can reach it.
            Thaw::Leaderless => remember_leaderless(&f),
            Thaw::Stuck => stuck.push(f),
        }
    }
    if !stuck.is_empty() {
        tracing::warn!("switcher: {} frozen group(s) would not thaw — kept for retry", stuck.len());
        crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED").extend(stuck);
    }
}

/// `pactl list sink-inputs`, None when there is no answer.
fn sound_streams() -> Option<String> {
    // Bounded: `.output()` alone waits forever, and a wedged pipewire-pulse would hang the
    // whole deck-open path (this runs on the Guide-tap flow) until pactl exited. Those 3 seconds
    // are paid once a minute, not on every press.
    static NOT_BEFORE: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let mut not_before = crate::sync::lock_or_recover(&NOT_BEFORE, "switcher.NOT_BEFORE");
    if not_before.is_some_and(|t| std::time::Instant::now() < t) {
        return None;
    }
    let mut cmd = std::process::Command::new("pactl");
    cmd.args(["list", "sink-inputs"]).env("LC_ALL", "C");
    let asked = std::time::Instant::now();
    let answer = crate::proc::output_with_timeout(cmd, std::time::Duration::from_secs(3));
    // An error that comes at once costs nothing, so the next press may ask again.
    let costly = answer.as_ref().is_none_or(|o| !o.status.success() && asked.elapsed() > std::time::Duration::from_millis(500));
    *not_before = costly.then(|| std::time::Instant::now() + std::time::Duration::from_secs(60));
    answer.filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Which of `candidates` have an ACTIVE (uncorked) audio stream, via the PipeWire pulse
/// shim: `pactl list sink-inputs` blocks carrying `application.process.id` whose process
/// group matches. Fail-open — if pactl is missing or errors, every candidate counts as
/// audible: leaving a silent app running is recoverable, freezing the user's music is rude.
fn audible_groups(candidates: &[u32]) -> Vec<u32> {
    let Some(out) = sound_streams() else {
        tracing::info!("switcher: pactl unavailable — treating all hidden groups as audible");
        return candidates.to_vec();
    };
    let sandboxed = sandboxed_pids(candidates);
    let mut audible = Vec::new();
    for block in out.split("Sink Input #").skip(1) {
        // "Corked: yes" = the stream exists but is paused — that's silence, freezable.
        if !block.contains("Corked: no") {
            continue;
        }
        let Some(pid) = block
            .split("application.process.id")
            .nth(1)
            .and_then(|r| r.split('"').nth(1))
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        // Match the stream's process to a launched group via ancestry (Electron audio is a
        // setsid'd child — an exact pgid check froze Feishin mid-song, the 2026-07-09 bug).
        // An app in a container reports a pid from inside it. Two containers can share a
        // number; both are then left running, which is the harmless mistake.
        let inside = sandboxed.iter().filter(|&&(p, _)| p == pid).map(|&(_, g)| g);
        for g in owning_group(pid, candidates).into_iter().chain(inside) {
            if !audible.contains(&g) {
                audible.push(g);
            }
        }
    }
    audible
}

/// `(pid inside its container, group)` of every process of `groups` that runs in a pid
/// namespace of its own. The kernel lists a process' pid per namespace, ours first (NSpid).
fn sandboxed_pids(groups: &[u32]) -> Vec<(u32, u32)> {
    let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };
    let pids = entries.flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok());
    pids.filter_map(|pid| {
        let inside = pid_inside(&crate::proc::read_proc(pid, "status")?)?;
        Some((inside, owning_group(pid, groups)?))
    })
    .collect()
}

/// The innermost pid from a `/proc/<pid>/status`, None for a process that is in no container.
fn pid_inside(status: &str) -> Option<u32> {
    let pids = status.lines().find_map(|l| l.strip_prefix("NSpid:"))?;
    pids.split_whitespace().skip(1).last()?.parse().ok()
}

/// Map or unmap `wins` and VERIFY each reached the requested state, re-issuing the request a
/// few times. Fire-and-forget is not enough: map/unmap of foreign toplevels is asynchronous
/// through steamcompmgr (maps are SubstructureRedirect'ed to it), and a request that lands
/// while it is still digesting the previous transition can get swallowed — seen live in the
/// nested-session harness as a re-shown window that never became viewable. Returns the
/// windows that never confirmed (destroyed windows are treated as done — they're gone).
fn set_mapped(
    conn: &x11rb::rust_connection::RustConnection,
    wins: &[Window],
    mapped: bool,
) -> Vec<Window> {
    let want = if mapped { MapState::VIEWABLE } else { MapState::UNMAPPED };
    let mut pending: Vec<Window> = wins.to_vec();
    for attempt in 0..8 {
        pending.retain(|&win| {
            match conn.get_window_attributes(win).map(|c| c.reply()) {
                Ok(Ok(attrs)) => {
                    // UNVIEWABLE counts as hidden too (mapped but ancestor unmapped).
                    !(attrs.map_state == want || (!mapped && attrs.map_state != MapState::VIEWABLE))
                }
                _ => false, // window is gone — nothing left to (un)map
            }
        });
        if pending.is_empty() {
            break;
        }
        for &win in &pending {
            let _ = if mapped { conn.map_window(win) } else { conn.unmap_window(win) };
        }
        let _ = conn.flush();
        // First pass sends the initial request immediately; later passes give steamcompmgr
        // time to process before re-checking.
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
    }
    // Every visibility change funnels through here, so this is THE place to drop navpad's
    // activation cache — a hand-placed call at each caller was one forgotten site away from
    // the stale-cache input bug the cache's generation counter exists to prevent.
    crate::navpad::invalidate();
    pending
}

#[cfg(test)]
mod tests {
    use super::{
        cont_frozen, cont_group, group_members, pgid_of, stop_group, SwitchResult, Thaw, LEADERLESS, STOPPED,
    };

    /// Held by every test that touches the process-wide registries (`STOPPED`, watchdog's
    /// `LIVE_GROUPS`). Cargo runs tests as threads in ONE process, and `return_home` signals
    /// every group in those registries — so without this, the close-all test would SIGTERM the
    /// thaw test's leader out from under it. It is watchdog's lock, not a private one, because
    /// close-all also reaches watchdog's own Steam-close test processes. Poison-tolerant like
    /// the rest of the codebase: a failing test must not turn its neighbour into a second,
    /// misleading failure.
    use crate::watchdog::TEST_REGISTRIES as REGISTRIES;

    /// Held by every test that arms a guard or takes the transition locks. GUARD_EPOCH is
    /// process-wide, so a neighbour's epoch bump would cancel this test's guard for the wrong
    /// reason and hide the result.
    static GUARD_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    use super::{reclaim_with, spawn_guard, GuardOutcome, Reclaim, GUARD_EPOCH};
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
    use std::sync::Arc;
    use std::time::Duration;

    /// A fake Steam (`steam_mapped`: Big Picture holds the screen) and a reclaim that only
    /// counts window operations, armed exactly as `guard_from_steam` arms the real one.
    fn arm_fake_guard(
        steam_mapped: &Arc<AtomicBool>,
        reclaims: &Arc<AtomicU32>,
    ) -> std::thread::JoinHandle<GuardOutcome> {
        let epoch = GUARD_EPOCH.fetch_add(1, SeqCst) + 1;
        let (s, r) = (steam_mapped.clone(), reclaims.clone());
        spawn_guard(epoch, Duration::from_millis(5), 200, move || s.load(SeqCst), counting_reclaim(r))
    }

    /// A reclaim that goes through the real commit protocol (`reclaim_with`) but only counts
    /// the window operation it would make.
    fn counting_reclaim(r: Arc<AtomicU32>) -> impl FnMut(u64) -> Reclaim + Send + 'static {
        move |e| reclaim_with(e, || { r.fetch_add(1, SeqCst); Some(true) }, || true)
    }

    /// What `launch_game` / `launch_command` await before they launch.
    fn launch_cancel() {
        tauri::async_runtime::block_on(super::cancel_home_guard());
    }

    /// Control for the two tests below: with nothing cancelling it, the fake guard DOES reclaim
    /// when Steam maps Big Picture. So a zero count elsewhere means "cancelled", not "harness
    /// cannot observe a reclaim".
    #[test]
    fn guard_reclaims_when_steam_maps_after_home_and_nothing_cancels_it() {
        let _serial = crate::sync::lock_or_recover(&GUARD_TESTS, "switcher.tests.GUARD_TESTS");
        let (steam, reclaims) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU32::new(0)));
        let guard = arm_fake_guard(&steam, &reclaims);
        std::thread::sleep(Duration::from_millis(30));
        steam.store(true, SeqCst);
        assert_eq!(guard.join().unwrap(), GuardOutcome::Reclaimed(true));
        assert_eq!(reclaims.load(SeqCst), 1);
    }

    /// Regression (PR #107 cross-review, finding 1): picking an app card (or a Now Playing
    /// entry, which is the same `show_group`) must cancel the Home guard the overview armed.
    /// Before the fix `show_group` never touched GUARD_EPOCH. Steam's delayed answer to the Guide
    /// press then mapped Big Picture, and the still-valid guard put Home over the chosen app.
    /// Without a gamescope session `show_group` declines to map anything, but it is still
    /// entered, and entering it is the deliberate move that must cancel.
    #[test]
    fn selecting_an_app_card_cancels_the_home_guard_before_steam_remaps() {
        let _serial = crate::sync::lock_or_recover(&GUARD_TESTS, "switcher.tests.GUARD_TESTS");
        let (steam, reclaims) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicU32::new(0)));
        let guard = arm_fake_guard(&steam, &reclaims); // hide_all → guard_from_steam(None)
        let _ = super::show_group(u32::MAX); // the card is picked inside the 2.5 s window
        steam.store(true, SeqCst); // ...and only then does Steam map Big Picture
        assert_eq!(guard.join().unwrap(), GuardOutcome::Cancelled);
        assert_eq!(reclaims.load(SeqCst), 0, "a cancelled guard touched a window");
    }

    /// Regression (finding 2): a guard that has already seen Steam in front, and is paused
    /// right before committing, must not act after a newer launch or cancel. The probe below is
    /// the barrier. It reports "stolen", then blocks until the test has cancelled. Before the fix
    /// the guard's last epoch check sat outside any lock the cancel took, so a guard paused
    /// there went on to remap its stale target.
    #[test]
    fn a_guard_paused_after_detecting_steam_does_nothing_once_cancelled() {
        let _serial = crate::sync::lock_or_recover(&GUARD_TESTS, "switcher.tests.GUARD_TESTS");
        for cancel in [launch_cancel as fn(), || { super::deck_cancel(); }] {
            let reclaims = Arc::new(AtomicU32::new(0));
            let (detected_tx, detected_rx) = std::sync::mpsc::channel();
            let (resume_tx, resume_rx) = std::sync::mpsc::channel::<()>();
            let resume_rx = std::sync::Mutex::new(resume_rx);
            let epoch = GUARD_EPOCH.fetch_add(1, SeqCst) + 1;
            let guard = spawn_guard(epoch, Duration::from_millis(5), 200,
                move || {
                    let _ = detected_tx.send(());
                    let _ = resume_rx.lock().unwrap().recv(); // paused between detect and commit
                    true
                },
                counting_reclaim(reclaims.clone()));
            detected_rx.recv_timeout(Duration::from_secs(5)).expect("guard never probed");
            cancel(); // a launch (cancel_home_guard) or an overview dismissal (deck_cancel)
            resume_tx.send(()).unwrap();
            assert_eq!(guard.join().unwrap(), GuardOutcome::Cancelled);
            assert_eq!(reclaims.load(SeqCst), 0, "stale guard remapped after a newer action");
        }
    }

    /// Finding 2, the other ordering, plus round-2 R2. A guard that already committed holds
    /// GUARD_COMMIT across its window change, so a launch that arrives mid-change is ordered
    /// after it, but the launch must never PARK the thread that runs it. `launch_game` and
    /// `launch_command` used to call a blocking `cancel_home_guard` on the Tauri UI thread, so a
    /// reclaim retrying map requests froze the webview for seconds. The first poll of the
    /// cancellation future must return at once (Pending) while the reclaim is paused; the
    /// future itself completes only after the reclaim finishes.
    #[test]
    fn a_launch_is_ordered_after_a_reclaim_in_progress_without_blocking_its_thread() {
        let _serial = crate::sync::lock_or_recover(&GUARD_TESTS, "switcher.tests.GUARD_TESTS");
        let (in_reclaim_tx, in_reclaim_rx) = std::sync::mpsc::channel();
        let (finish_tx, finish_rx) = std::sync::mpsc::channel::<()>();
        let finish_rx = std::sync::Mutex::new(finish_rx);
        let epoch = GUARD_EPOCH.fetch_add(1, SeqCst) + 1;
        let guard = spawn_guard(epoch, Duration::from_millis(5), 200, || true, move |e| {
            reclaim_with(e, || {
                let _ = in_reclaim_tx.send(());
                let _ = finish_rx.lock().unwrap().recv(); // mid window change
                Some(true)
            }, || true)
        });
        in_reclaim_rx.recv_timeout(Duration::from_secs(5)).expect("guard never committed");

        // The UI thread's view: one poll of the launch's cancellation, which must not block.
        let (polled_tx, polled_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::future::Future as _;
            let mut fut = std::pin::pin!(super::cancel_home_guard());
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            let _ = polled_tx.send(fut.as_mut().poll(&mut cx).is_pending());
        });
        let pending = polled_rx.recv_timeout(Duration::from_millis(500))
            .expect("polling a launch's guard cancellation blocked its thread");
        assert!(pending, "cancellation resolved while a reclaim was still changing windows");

        // ...and the awaited launch is still ordered after the reclaim.
        let (launched_tx, launched_rx) = std::sync::mpsc::channel();
        let launch = std::thread::spawn(move || {
            launch_cancel();
            let _ = launched_tx.send(());
        });
        assert!(launched_rx.recv_timeout(Duration::from_millis(150)).is_err(),
            "launch went ahead while the guard was still changing windows");
        finish_tx.send(()).unwrap();
        assert_eq!(guard.join().unwrap(), GuardOutcome::Reclaimed(true));
        launched_rx.recv_timeout(Duration::from_secs(5)).expect("launch never returned");
        launch.join().unwrap();
    }

    /// Regression (round 2, R1 — guard arming): a launch during an in-flight hide must leave
    /// that hide unable to arm its Home guard. The launch does not wait for TRANSITION (a hide
    /// can hold it for seconds), so it completes while the hide is still running, and the hide
    /// then reaches `guard_from_steam`. Before the fix arming was an unconditional
    /// `fetch_add`: it minted a fresh, valid epoch AFTER the launch, and that guard put Home
    /// over the user's newer choice when Steam mapped Big Picture.
    #[test]
    fn a_launch_during_an_in_flight_hide_stops_it_arming_a_guard() {
        let _serial = crate::sync::lock_or_recover(&GUARD_TESTS, "switcher.tests.GUARD_TESTS");
        let (steam, reclaims) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicU32::new(0)));
        let arm = |gen| {
            let (s, r) = (steam.clone(), reclaims.clone());
            super::arm_guard(gen, Duration::from_millis(5), 200, move || s.load(SeqCst), counting_reclaim(r))
        };

        // Control: an un-superseded hide does arm, and that guard reclaims.
        let hide = super::deliberate();
        let guard = arm(hide.gen).expect("a current transition must be able to arm");
        drop(hide);
        assert_eq!(guard.join().unwrap(), GuardOutcome::Reclaimed(true));
        assert_eq!(reclaims.swap(0, SeqCst), 1);

        // The race: the hide holds TRANSITION; a launch lands; then the hide tries to arm.
        let hide = super::deliberate();
        let (launched_tx, launched_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || { launch_cancel(); let _ = launched_tx.send(()); });
        launched_rx.recv_timeout(Duration::from_secs(2))
            .expect("a launch must not wait for an in-flight hide");
        assert!(arm(hide.gen).is_none(), "a superseded hide armed a Home guard");
        drop(hide);
        std::thread::sleep(Duration::from_millis(50)); // what any stray guard would need
        assert_eq!(reclaims.load(SeqCst), 0, "Home was put back over the newer launch");
    }

    /// Regression (round 2, R1 — direct reclaim and snapshot): a hide's own settle reclaim,
    /// and the Guide-from-Big-Picture branch, used to re-map the deck with no expected
    /// generation (`raise_deck(None)`), so a launch landing between their verdict and the
    /// re-map could not stop it. Both now commit through `reclaim_with(gen)`, and the cancel
    /// snapshot through `if_current(gen)`. After a launch, neither may touch anything.
    #[test]
    fn a_launch_during_an_in_flight_hide_vetoes_its_reclaim_and_snapshot() {
        let _serial = crate::sync::lock_or_recover(&GUARD_TESTS, "switcher.tests.GUARD_TESTS");
        let mutations = Arc::new(AtomicU32::new(0));
        let reclaim = |gen| {
            let m = mutations.clone();
            reclaim_with(gen, move || { m.fetch_add(1, SeqCst); Some(true) }, || true)
        };

        let hide = super::deliberate();
        assert_eq!(reclaim(hide.gen), Reclaim::Done(true), "control: a current hide may reclaim");
        assert_eq!(super::if_current(hide.gen, || ()), Some(()));
        assert_eq!(mutations.swap(0, SeqCst), 1);

        launch_cancel(); // completes although the hide still holds TRANSITION
        assert_eq!(reclaim(hide.gen), Reclaim::Stale);
        assert_eq!(super::if_current(hide.gen, || ()), None, "superseded hide wrote its snapshot");
        assert_eq!(mutations.load(SeqCst), 0, "superseded hide re-mapped the deck");
        drop(hide);
    }

    /// Regression (finding 3): Guide actions are serialized as whole transitions. A second
    /// tap's show (or overview dismiss, or another hide) cannot run between the first tap's
    /// unmap and its freeze. Each entry point waits on TRANSITION while another transition
    /// holds it, and so does a guard's commit.
    #[test]
    fn switcher_transitions_wait_for_the_one_in_flight() {
        let _serial = crate::sync::lock_or_recover(&GUARD_TESTS, "switcher.tests.GUARD_TESTS");
        let entries: [(&str, fn()); 4] = [
            ("show_group", || { super::show_group(u32::MAX); }),
            ("deck_cancel", || { super::deck_cancel(); }),
            ("hide_all", || { super::hide_all(); }),
            ("home_toggle", || { super::home_toggle(); }),
        ];
        for (name, entry) in entries {
            let in_flight = crate::sync::lock_or_recover(&super::TRANSITION, "test"); // hide mid-way
            let (done_tx, done_rx) = std::sync::mpsc::channel();
            let t = std::thread::spawn(move || { entry(); let _ = done_tx.send(()); });
            assert!(done_rx.recv_timeout(Duration::from_millis(100)).is_err(),
                "{name} ran concurrently with an in-flight transition");
            drop(in_flight);
            done_rx.recv_timeout(Duration::from_secs(5)).unwrap_or_else(|_| panic!("{name} never ran"));
            t.join().unwrap();
        }
    }

    /// Finding 3, the freeze side: groups are frozen from a list re-queried at freeze time.
    /// A group restored after phase 1 captured `visible` (it has a viewable window again) is
    /// never SIGSTOPped. This runs on a real process group: hide captured it, then it was
    /// restored, and it must still be running after the freeze step.
    #[test]
    fn a_group_restored_mid_hide_is_never_frozen() {
        let _serial = crate::sync::lock_or_recover(&REGISTRIES, "watchdog.TEST_REGISTRIES");
        let (a, b) = (11, 22);
        // Phase 1 saw both A and B; by phase 3, A has a viewable window again.
        assert_eq!(super::still_hidden(&[(1, a), (2, a), (3, b)], &[a]), vec![(3, b)]);
        assert!(super::still_hidden(&[(1, a)], &[a]).is_empty());

        let (mut leader, mut member, group, _) = spawn_group_with_outside_parented_member();
        let _cleanup = KillGroup(group);
        crate::watchdog::track_group_for_test(group);
        // No group counts as audible here, so only the visibility filter can keep it running.
        let still = super::still_hidden(&[(1, group)], &[group]);
        let frozen = super::freeze_groups(&super::freeze_candidates(&still, &[]), &[]);
        assert!(frozen.is_empty(), "froze a group that is back on screen");
        assert!(!crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED").iter().any(|f| f.group == group));
        std::thread::sleep(Duration::from_millis(50));
        assert_ne!(proc_state(group), Some('T'), "restored app's process was SIGSTOPped");
        crate::watchdog::forget_group_for_test(group);
        unsafe { libc::kill(-(group as i32), libc::SIGKILL) };
        let _ = leader.wait();
        let _ = member.wait();
    }

    /// Names read off real Brave and Chromium windows.
    #[test]
    fn a_web_tiles_window_is_found_by_its_page() {
        for (url, instance) in [
            ("https://www.netflix.com/browse", "www.netflix.com__browse"),
            ("https://Play.Max.com", "play.max.com"),
            ("https://app.plex.tv:32400/desktop/#!/x?y=1", "app.plex.tv__desktop"),
            ("http://127.0.0.1:8096/web/index.html?a=b", "127.0.0.1__web_index.html"),
        ] {
            assert_eq!(super::web_app_instance(url).as_deref(), Some(instance));
        }
        assert_eq!(super::web_app_instance("https://"), None);
        assert_eq!(super::page_url("--app=https://a.b/c"), Some("https://a.b/c"));
        assert_eq!(super::page_url("https://a.b/c"), Some("https://a.b/c"));
        assert_eq!(super::page_url("--kiosk"), None);
    }

    /// L3 opens the on-screen keyboard, but in a cloud game it is the game's button.
    #[test]
    fn the_page_of_a_games_tile_is_a_cloud_game() {
        let apps = crate::apps::catalog();
        let cloud = |window: &str| super::is_games_page(&apps, window);
        assert!(cloud("play.geforcenow.com") && cloud("www.xbox.com__play"));
        assert!(!cloud("www.youtube.com__tv") && !cloud("brave-browser") && !cloud("moonlight") && !cloud(""));
    }

    fn argv(args: &[&str]) -> Vec<String> { args.iter().map(|a| a.to_string()).collect() }

    #[test]
    fn launches_of_one_program_are_recognized() {
        let same = |a: &[&str], b: &[&str]| super::program(&argv(a)) == super::program(&argv(b));
        assert!(same(&["brave"], &["brave", "--start-fullscreen", "--app=https://a.b"]));
        assert!(same(&["heroic"], &["/usr/bin/heroic", "--no-gui", "heroic://launch?appName=x"]));
        assert!(same(&["flatpak", "run", "org.a.App"], &["flatpak", "run", "--branch=stable", "org.a.App", "--x"]));
        assert!(!same(&["flatpak", "run", "org.a.App"], &["flatpak", "run", "org.b.App"]));
        assert!(!same(&["brave"], &["kodi"]));
        assert_eq!(super::program(&[]), None);
    }

    /// The Web tile, pressed again after a web tile had started the browser, opened one more
    /// window every time.
    /// Hulu starts the browser, Jellyfin and the plain browser tile get windows in it.
    #[test]
    fn every_web_tile_has_a_card_of_its_own() {
        let app = |group: u32, name: &str, exec: &[&str]| crate::watchdog::LiveApp {
            group, name: name.into(), id: Some(format!("{name}#1")), starttime: 0, game: false,
            survivors: Vec::new(), exec: argv(exec), closing: false, had_window: false, window: None,
        };
        let tile = |name: &str, exec: &[&str]| super::web_tile(Some(&format!("{name}#1")), name, &argv(exec)).expect("a browser");
        let hulu_exec = ["/usr/bin/brave", "--start-fullscreen", "--app=https://www.hulu.com"];
        let tiles = [tile("hulu", &hulu_exec), tile("jellyfin", &["brave", "--app=https://jf.example"]), tile("web", &["brave"])];
        let win = |w: u32, name: &str| (w, Some(name.to_string()));
        let cards = |app: &crate::watchdog::LiveApp, wins: &[(u32, Option<String>)], tiles: &[super::WebTile]|
            super::split_by_window(app.clone(), wins, tiles).into_iter().map(|c| (c.name, c.id, c.window)).collect::<Vec<_>>();
        let of = |name: &str, w: u32| (name.to_string(), Some(format!("{name}#1")), Some(w));

        let hulu = app(10, "hulu", &hulu_exec);
        let wins = [win(3, "brave-browser"), win(2, "jf.example"), win(1, "www.hulu.com"), win(4, "brave-browser")];
        assert_eq!(cards(&hulu, &wins, &tiles), [of("web", 3), of("jellyfin", 2), of("hulu", 1)]);
        assert_eq!(cards(&hulu, &wins[1..2], &tiles[1..]), [of("jellyfin", 2)], "Hulu was closed, its browser goes on");
        assert_eq!(cards(&hulu, &wins[..1], &tiles[..1]), [("Brave".into(), None, Some(3))], "a window no tile asked for");
        assert_eq!(cards(&hulu, &[], &tiles), [("hulu".into(), Some("hulu#1".into()), None)], "still starting");
        assert!(super::web_tile(None, "x", &argv(&["firefox", "--kiosk", "https://jf.example"])).is_none());
        assert!(super::web_tile(None, "x", &argv(&["gamescope", "--", "brave", "--app=https://jf.example"])).is_none(), "an enhanced tile");

        // Jellyfin, then a game, then Hulu: the browser must not pull both its pages in front of the game.
        let mut all = super::split_by_window(hulu, &wins[1..3], &tiles);
        all.push(app(20, "game", &["game"]));
        all.push(app(30, "new", &["new"]));
        use super::Seen::{Group, Window};
        let order = |recent: &[super::Seen]| super::newest_first(all.clone(), recent).into_iter().map(|c| c.name).collect::<Vec<_>>();
        assert_eq!(order(&[Group(10), Window(1), Group(20), Window(9), Window(2)]), ["hulu", "game", "jellyfin", "new"]);
        assert_eq!(order(&[Group(20), Group(10), Window(2), Window(1)]), ["game", "jellyfin", "hulu", "new"]);
    }

    /// Two web tiles in one browser, which is one player to the system: both cards had the same song.
    #[test]
    fn a_song_belongs_to_the_page_that_plays_it() {
        use super::{page_that_plays, PlayingPage};
        let (music, video) = (1, 2);
        let on = |window, song: &str, sure| Some(PlayingPage { window, song: song.into(), sure });
        let plays = |titles: [&str; 2], song, front, before| page_that_plays(&[(music, titles[0]), (video, titles[1])], song, true, front, before);
        let rests = |titles: [&str; 2], song, front, before| page_that_plays(&[(music, titles[0]), (video, titles[1])], song, false, front, before);

        // The title says it, whatever is in front.
        assert_eq!(plays(["Blue • Band", "Video"], "Blue", Some(video), None), on(music, "Blue", true));
        assert_eq!(plays(["Blue • Band", "A film - Video"], "A film", Some(video), on(music, "Blue", true)), on(video, "A film", true));
        // Paused, the music app takes the song out of its title, and one of the other page's has the word in it.
        assert_eq!(rests(["Music", "Blue planet"], "Blue", Some(video), on(music, "Blue", true)), on(music, "Blue", true));
        // The same song on the other page, after it: that page names it now.
        assert_eq!(plays(["Music", "Blue - Video"], "Blue", Some(video), on(music, "Blue", true)), on(video, "Blue", true));
        // That page's title comes a moment later: not sure until then, so it is looked at again.
        assert_eq!(plays(["Music", "Video"], "Blue", Some(video), on(music, "Blue", true)), on(music, "Blue", false));
        assert_eq!(rests(["Music", "Video"], "Blue", Some(video), on(music, "Blue", true)), on(music, "Blue", true));
        // A page that never names its song: it was in front when it started, and keeps it when it is not any more.
        assert_eq!(plays(["Blue • Band", "Video"], "A film", Some(video), on(music, "Blue", true)), on(video, "A film", false));
        assert_eq!(plays(["Music", "Video"], "A film", Some(music), on(video, "A film", false)), on(video, "A film", false));
        assert_eq!(plays(["Music", "Video"], "Next film", None, on(video, "A film", false)), on(video, "Next film", false));
        // The title comes a moment after the song: looked at again, it is the other page.
        assert_eq!(plays(["Green • Band", "Video"], "Green", Some(video), on(video, "Green", false)), on(music, "Green", true));
        // Nothing tells: both titles name it and OmniDeck is in front, or the page that played is closed.
        assert_eq!(plays(["Home • Band", "Home - Video"], "Home", None, None), None);
        assert_eq!(rests(["Music", "Video"], "Blue", Some(music), on(7, "Blue", true)), None);
        assert!(super::names("(3) Blue - Video", "Blue") && !super::names("Bluebird - Video", "Blue") && !super::names("Video", ""));
    }

    #[test]
    fn a_plain_browser_tile_is_looked_for_in_what_a_web_tile_started() {
        let app = |id: &str, exec: &[&str]| crate::watchdog::LiveApp {
            group: 1, name: "a".into(), id: Some(id.into()), starttime: 0, game: false,
            survivors: Vec::new(), exec: argv(exec), closing: false, had_window: false, window: None,
        };
        let may = |a, id, exec: &[&str]| super::may_have_tile(a, Some(id), &argv(exec));
        let netflix = app("netflix#3", &["brave", "--app=https://a.b"]);
        assert!(may(&netflix, "web#4", &["brave"]));
        assert!(may(&netflix, "hulu#4", &["brave", "--app=https://c.d"]));
        assert!(!may(&netflix, "private#4", &["brave", "--incognito"]), "not just any window");
        let htop = app("htop#1", &["foot", "htop"]);
        assert!(!may(&htop, "terminal#2", &["foot"]), "another tile's window");
        assert!(may(&htop, "htop#2", &["foot", "htop"]));
        assert!(!super::may_have_tile(&htop, None, &argv(&["foot"])));
    }

    #[test]
    fn a_tile_pressed_again_while_it_comes_up_is_starting() {
        let app = |id: &str, starttime: u64| crate::watchdog::LiveApp {
            group: 7, name: "a".into(), id: Some(id.into()), starttime, game: false,
            survivors: Vec::new(), exec: argv(&["a"]), closing: false, had_window: false, window: None,
        };
        let starting = |a: &crate::watchdog::LiveApp, id, window: bool| super::comes_up(std::slice::from_ref(a), Some(id), |_| window).is_some();
        let (now, long_ago) = (u64::MAX, 0);
        assert!(starting(&app("notes#1", now), "notes#2", false));
        assert!(!starting(&app("notes#1", now), "notes#2", true), "its window is there: show it");
        assert!(!starting(&app("notes#1", now), "other#2", false));
        assert!(!starting(&app("notes#1", long_ago), "notes#2", false), "it hangs, or never has a window");
        assert!(!starting(&crate::watchdog::LiveApp { closing: true, ..app("notes#1", now) }, "notes#2", false));
        let forked = crate::watchdog::LiveApp { survivors: vec![(8, 1)], ..app("notes#1", now) };
        assert!(starting(&forked, "notes#2", false), "its starter has ended, the program still comes up");
        assert!(!starting(&crate::watchdog::LiveApp { had_window: true, ..forked }, "notes#2", false), "only helpers are left");

        let up: f64 = std::fs::read_to_string("/proc/uptime").unwrap().split_whitespace().next().unwrap().parse().unwrap();
        let half_a_minute_ago = ((up - 30.0).max(0.0) * unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64) as u64;
        let slow = super::is_slow_start;
        assert!(slow(&app("notes#1", now)));
        let run = |script: &str| {
            use std::os::unix::process::CommandExt;
            let group = std::process::Command::new("sh").args(["-c", script]).process_group(0).spawn().unwrap().id();
            std::thread::sleep(Duration::from_millis(200)); // its own start is work too
            (KillGroup(group), crate::watchdog::LiveApp { group, ..app("notes#1", half_a_minute_ago) })
        };
        let (_end, in_tray) = run("exec sleep 30");
        assert!(!slow(&in_tray), "it started in the tray");
        let (_end, loading) = run("while :; do :; done");
        assert!(slow(&loading), "a big program on a slow machine");
        let long_ago = ((up - 300.0).max(0.0) * unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64) as u64;
        assert!(!slow(&crate::watchdog::LiveApp { starttime: long_ago, ..loading.clone() }), "it works in the tray");
        assert!(!slow(&crate::watchdog::LiveApp { had_window: true, ..loading }), "busy in the tray");
        assert!(slow(&crate::watchdog::LiveApp { exec: argv(&["brave", "--app=https://a.b"]), ..app("page#1", half_a_minute_ago) }), "a browser has no tray");
        assert!(!slow(&crate::watchdog::LiveApp { had_window: true, ..app("notes#1", now) }), "it closed to the tray");
    }

    #[test]
    fn a_page_is_only_reused_when_its_window_can_be_no_other() {
        let mut pages = Vec::new();
        assert!(super::note_page(&mut pages, "v__watch", "https://v/watch?list=A"));
        assert!(super::note_page(&mut pages, "v__watch", "https://v/watch?list=A"));
        assert!(!super::note_page(&mut pages, "v__watch", "https://v/watch?list=B"));
        assert!(!super::note_page(&mut pages, "v__watch", "https://v/watch?list=A"));
        assert!(super::note_page(&mut pages, "other", "https://other/"));
        assert_eq!(pages.len(), 3);
    }

    /// The program that Guide froze must run again before it is started a second time, or the
    /// second one waits 20 s for its answer and then kills it. The stand-in's own command line
    /// says nothing about a browser, like a real one's in a session with a D-Bus bus.
    #[test]
    fn a_frozen_program_runs_again_before_its_next_start() {
        use std::os::unix::process::CommandExt;
        let _serial = crate::sync::lock_or_recover(&REGISTRIES, "watchdog.TEST_REGISTRIES");
        let mut browser = std::process::Command::new("sleep").arg("30").process_group(0).spawn().unwrap();
        let group = browser.id();
        let _cleanup = KillGroup(group);
        crate::watchdog::track_launch_for_test(group, &["brave"]);
        let becomes = |stopped: bool| (0..200).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            (proc_state(group) == Some('T')) == stopped
        });
        assert_eq!(super::freeze_groups(&[group], &[]), vec![group]);
        assert!(becomes(true), "control: it was never frozen");
        let groups = |exec: &[&str]| super::same_program(&argv(exec)).iter().map(|a| a.group).collect::<Vec<_>>();
        assert!(groups(&["kodi"]).is_empty());
        assert_eq!(super::thaw_hidden(&groups(&["/usr/bin/brave", "--app=https://one.example/"])), vec![group]);
        assert!(becomes(false), "still frozen");
        assert!(!crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED").iter().any(|f| f.group == group));
        crate::watchdog::forget_group_for_test(group);
        unsafe { libc::kill(-(group as i32), libc::SIGKILL) };
        let _ = browser.wait();
    }

    /// The Play button of a paused music app that sleeps behind Home wakes that app and no other.
    #[test]
    fn a_players_button_wakes_its_app() {
        use std::os::unix::process::CommandExt;
        let _serial = crate::sync::lock_or_recover(&REGISTRIES, "watchdog.TEST_REGISTRIES");
        let _guards = crate::sync::lock_or_recover(&GUARD_TESTS, "switcher.tests.GUARD_TESTS");
        // The player is often a child of what was launched.
        let start = || std::process::Command::new("sh").args(["-c", "sleep 30 & wait"]).process_group(0).spawn().unwrap();
        let (mut music, mut other) = (start(), start());
        let (group, sleeper) = (music.id(), other.id());
        let _cleanup = (KillGroup(group), KillGroup(sleeper));
        assert!(wait_for(|| super::group_members(group).len() == 2));
        let player = super::group_members(group).into_iter().map(|(pid, _)| pid).find(|&pid| pid != group).unwrap();
        for g in [group, sleeper] { crate::watchdog::track_group_for_test(g); }
        assert!(!super::wake_player(player), "it was awake");
        super::freeze_groups(&[group, sleeper], &[]);
        assert!(wait_for(|| proc_state(player) == Some('T') && proc_state(sleeper) == Some('T')), "control: never frozen");
        let before = super::generation();
        assert!(super::wake_player(player));
        assert_eq!(super::generation(), before, "it switched off the guard that keeps Steam off Home");
        assert!(wait_for(|| proc_state(player) != Some('T')), "still frozen");
        assert_eq!(proc_state(sleeper), Some('T'));
        super::thaw_hidden(&[sleeper]);
        for g in [group, sleeper] {
            crate::watchdog::forget_group_for_test(g);
            unsafe { libc::kill(-(g as i32), libc::SIGKILL) };
        }
        let _ = (music.wait(), other.wait());
    }

    /// Which card gets the song: that of the app the player runs in, also when it is a child of it.
    #[test]
    fn a_player_belongs_to_the_app_it_runs_in() {
        use std::os::unix::process::CommandExt;
        let _serial = crate::sync::lock_or_recover(&REGISTRIES, "watchdog.TEST_REGISTRIES");
        let start = || std::process::Command::new("sh").args(["-c", "sleep 30 & wait"]).process_group(0).spawn().unwrap();
        let (mut music, mut film) = (start(), start());
        let _cleanup = (KillGroup(music.id()), KillGroup(film.id()));
        assert!(wait_for(|| super::group_members(music.id()).len() == 2));
        let player = super::group_members(music.id()).into_iter().map(|(p, _)| p).find(|&p| p != music.id()).unwrap();
        for (child, exec) in [(&music, "music"), (&film, "film")] {
            crate::watchdog::track_launch_for_test(child.id(), &[exec]);
            crate::watchdog::set_launch_id_for_test(child.id(), exec);
        }
        assert_eq!(super::launch_ids_of(Some(player), "", true).0, ["music"]);
        assert_eq!(super::launch_ids_of(Some(film.id()), "", true).0, ["film"]);
        assert!(super::launch_ids_of(Some(std::process::id()), "", true).0.is_empty()); // not one of ours
        for child in [&mut music, &mut film] {
            crate::watchdog::forget_group_for_test(child.id());
            unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
            let _ = child.wait();
        }
    }

    /// Something killed a frozen app. Its other processes stayed behind for good: frozen, in
    /// memory (700 MB for a browser) and without a card.
    #[test]
    fn what_is_left_of_a_killed_frozen_app_is_ended() {
        use std::os::unix::process::CommandExt;
        let _serial = crate::sync::lock_or_recover(&REGISTRIES, "watchdog.TEST_REGISTRIES");
        let mut leader = std::process::Command::new("sh")
            // Without the trap the kernel hangs the others up here. In a session it does not:
            // gamescope's reaper adopts them.
            .args(["-c", "trap '' HUP; sleep 30 & sleep 30; :"]).process_group(0).spawn().unwrap();
        let group = leader.id();
        let _cleanup = KillGroup(group);
        crate::watchdog::track_group_for_test(group);
        assert!((0..200).any(|_| { std::thread::sleep(Duration::from_millis(10)); super::group_members(group).len() == 3 }));
        super::end_frozen_leftovers(group); // not frozen: nothing to do
        assert_eq!(super::group_members(group).len(), 3);
        assert_eq!(super::freeze_groups(&[group], &[]), vec![group]);
        unsafe { libc::kill(group as i32, libc::SIGKILL) };
        let _ = leader.wait();
        crate::watchdog::forget_group_for_test(group);
        assert_eq!(super::group_members(group).len(), 2, "control: the others outlive it");
        super::end_frozen_leftovers(group);
        assert!((0..200).any(|_| { std::thread::sleep(Duration::from_millis(10)); super::group_members(group).is_empty() }));
        assert!(!crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED").iter().any(|f| f.group == group));
    }

    /// With an owned app in front and a Steam game live behind it, that is known before the
    /// unmap: the deck has to cover the app first, or the game flashes up. The game probe is
    /// skipped when nothing owned is in front, since nothing would be unmapped there.
    #[test]
    fn a_game_behind_the_app_is_noticed_before_any_unmap() {
        use super::{hide_start, HideStart};
        assert_eq!(hide_start(Some(7), false, || true), HideStart::GameBehind);
        assert_eq!(hide_start(Some(7), false, || false), HideStart::Unmap);
        assert_eq!(hide_start(None, true, || panic!("probed with nothing to hide")), HideStart::AlreadyHome);
        assert_eq!(hide_start(None, false, || panic!("probed with nothing to hide")), HideStart::NotOurs);
    }

    /// umu starts a Lutris game in a session of its own, a dozen and more processes deep. The
    /// walk to the launched group used to stop at 16.
    #[test]
    fn a_process_deep_below_the_launched_one_is_still_its_app() {
        use std::os::unix::process::CommandExt;
        let nest = r#"if [ "$1" -gt 0 ]; then setsid -w sh -c "$0" "$0" $(($1 - 1)); else sleep 30; fi; :"#;
        let mut root = std::process::Command::new("sh")
            .args(["-c", nest, nest, "20"]).process_group(0).spawn().expect("spawn sh");
        let group = root.id();
        let child_of = |pid: u32| std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).ok()?
            .split_whitespace().next()?.parse::<u32>().ok();
        let chain = || std::iter::successors(Some(group), |&p| child_of(p)).collect::<Vec<u32>>();
        for _ in 0..300 {
            if chain().len() > 21 { break; }
            std::thread::sleep(Duration::from_millis(10));
        }
        let chain = chain();
        let deepest = *chain.last().unwrap();
        assert!(chain.len() > 21, "the chain never got deep enough: {chain:?}");
        assert_ne!(pgid_of(deepest), group);
        assert_eq!(super::owning_group(deepest, &[1, group]), Some(group));
        assert_eq!(super::owning_group(std::process::id(), &[group]), None);
        for &p in chain.iter().rev() { unsafe { libc::kill(p as i32, libc::SIGKILL) }; }
        let _ = root.wait();
    }

    /// PipeWire names a Flatpak app's stream by its pid inside the container.
    #[test]
    fn pid_inside_a_container_is_the_innermost_one() {
        assert_eq!(super::pid_inside("Name:\tspotify\nNSpid:\t55975\t2\nThreads:\t9\n"), Some(2));
        assert_eq!(super::pid_inside("NSpid:\t70\t14\t3\n"), Some(3));
        assert_eq!(super::pid_inside("NSpid:\t55975\n"), None, "not in a container");
        assert_eq!(super::pid_inside("Name:\tx\n"), None);
    }

    /// Holding Guide over a window that is nobody's used to fail. The overview now opens over
    /// it, and nothing of it is hidden, recorded or frozen.
    #[test]
    fn a_hide_over_a_window_that_is_not_ours_covers_it_and_touches_nothing_else() {
        let _serial = crate::sync::lock_or_recover(&GUARD_TESTS, "switcher.tests.GUARD_TESTS");
        let mut ops = FakeHide { unmap: Some(super::HideUnmap::NotOurs), ..Default::default() };
        assert!(super::hide_flow(super::deliberate().gen, &mut ops));
        assert_eq!((ops.covered, ops.recorded, ops.snapshots, ops.armed.len()), (1, 0, 0, 0));
        assert!(ops.restored.is_empty() && ops.kept.is_empty());
    }

    /// Guide in an app with a Steam game behind it: OmniDeck comes to the front first and only
    /// then the app goes away, so the game never shows. If it cannot come to the front, or a
    /// launch got in first, the app is not touched at all.
    #[test]
    fn with_a_game_behind_the_deck_covers_the_app_before_it_is_unmapped() {
        let _serial = crate::sync::lock_or_recover(&GUARD_TESTS, "switcher.tests.GUARD_TESTS");
        let behind = || Some(super::HideUnmap::GameBehind { visible: vec![(11, 7)], front: Some(7) });
        let (cover, settle) = (Some(Reclaim::Done(true)), Some(super::Settle::Home));
        let mut ops = FakeHide { unmap: behind(), cover, settle, ..Default::default() };
        assert!(super::hide_flow(super::deliberate().gen, &mut ops));
        assert_eq!(ops.order, ["cover", "unmap"]);
        assert_eq!((ops.recorded, ops.snapshots, ops.armed.len()), (1, 1, 1));
        for refused in [Reclaim::Done(false), Reclaim::Refused, Reclaim::Stale] {
            let mut ops = FakeHide { unmap: behind(), cover: Some(refused), ..Default::default() };
            assert!(!super::hide_flow(super::deliberate().gen, &mut ops));
            assert_eq!(ops.order, ["cover"], "{refused:?}");
            assert!(ops.restored.is_empty() && ops.kept.is_empty() && ops.recorded == 0);
        }
    }

    /// A desktop window hears the pad only while it has the focus: in a game started from it, every
    /// press also moved the dashboard behind the game, and South started the tile again.
    #[test]
    fn on_a_desktop_the_pad_follows_the_focus() {
        if super::session_ok() { return; } // gamescope answers there
        assert!(super::omnideck_in_front(), "without any word from the window it counts as in front");
        super::note_focus(false);
        assert!(!super::omnideck_in_front());
        super::note_focus(true);
        assert!(super::omnideck_in_front());
    }

    /// Which windows are a Steam game's: stamped with its appid, or a process below Steam's
    /// launch wrapper. Never the Steam client's, whoever started it, and never ours.
    #[test]
    fn a_steam_games_window_is_known_by_its_stamp_or_its_process() {
        let mut wrapper = std::process::Command::new("sh").args(["-c", "sleep 30; :"]).spawn().expect("spawn sh");
        let reaper = wrapper.id();
        let child = || std::fs::read_to_string(format!("/proc/{reaper}/task/{reaper}/children")).ok()
            .and_then(|c| c.split_whitespace().next()?.parse::<u32>().ok());
        assert!(wait_for(|| child().is_some()), "sh never forked");
        let inside = child().unwrap();
        let game = crate::watchdog::SteamGame { reaper, starttime: 0, appid: "570".into() };
        let me = std::process::id();
        let is = |pid, appid| super::is_game_window(pid, appid, &game, me);
        assert!(is(None, Some(570)));
        assert!(is(Some(inside), None), "not stamped, but started by the wrapper");
        assert!(!is(None, Some(5700)));
        assert!(!is(None, None));
        assert!(!is(Some(inside), Some(769)), "a Steam client started from inside the game");
        assert!(!is(Some(me), Some(570)), "never our own window");
        unsafe { libc::kill(inside as i32, libc::SIGKILL) };
        let _ = wrapper.kill();
        let _ = wrapper.wait();
    }

    /// The window an overview was opened on top of is only "the way back" until the user picks
    /// or leaves something else.
    #[test]
    fn moving_on_forgets_what_the_overview_was_opened_over() {
        let _serial = crate::sync::lock_or_recover(&GUARD_TESTS, "switcher.tests.GUARD_TESTS");
        let set = || *crate::sync::lock_or_recover(&super::FOREIGN, "test") =
            Some(super::Foreign { game: None, win: 5, newest: true, under_overview: true });
        let get = || crate::sync::lock_or_recover(&super::FOREIGN, "test").map(|f| (f.newest, f.under_overview));
        set();
        super::deck_home(); // Home picked: a later tap may still go back to it
        assert_eq!(get(), Some((true, false)));
        set();
        super::HideOps::snapshot(&mut super::XHide, Vec::new(), Vec::new(), None); // overview over an app
        assert_eq!(get(), Some((true, false)));
        set();
        super::remember_group(u32::MAX); // an app was shown or left since
        assert_eq!(get(), Some((false, false)));
        super::forget_recent(u32::MAX);
        *crate::sync::lock_or_recover(&super::FOREIGN, "test") = None;
    }

    /// The overview's first card is preselected, and Close acts on it: it must be the app that the
    /// overview was opened from, also right after its start.
    #[test]
    fn the_overview_starts_with_the_app_it_was_opened_from() {
        let _serial = crate::sync::lock_or_recover(&GUARD_TESTS, "switcher.tests.GUARD_TESTS");
        super::remember_group(u32::MAX - 1);
        super::HideOps::snapshot(&mut super::XHide, Vec::new(), Vec::new(), Some(u32::MAX - 2));
        let recent = crate::sync::lock_or_recover(&super::RECENT, "test").clone();
        super::deck_home();
        for g in [u32::MAX - 1, u32::MAX - 2] { super::forget_recent(g); }
        assert_eq!(recent[..2], [super::Seen::Group(u32::MAX - 2), super::Seen::Group(u32::MAX - 1)]);
    }

    /// Home notes which app it came from after it has let the film wait. That must not start it again.
    #[test]
    fn a_film_still_waits_once_home_is_there() {
        let _g = GUARD_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let (mut film, paused) = crate::film::tests::player("home", serde_json::json!(false), false);
        crate::film::wait(film.id());
        super::HideOps::snapshot(&mut super::XHide, Vec::new(), Vec::new(), Some(film.id()));
        super::deck_home();
        super::forget_recent(film.id());
        let waits = *paused.lock().unwrap();
        crate::film::go_on(film.id());
        let went_on = !*paused.lock().unwrap();
        unsafe { libc::kill(-(film.id() as i32), libc::SIGKILL) };
        let _ = film.wait();
        assert!(waits && went_on, "waits: {waits}, went on: {went_on}");
    }

    /// A fake window/process side for the REAL `hide_flow`. Each `on_*` hook runs inside that
    /// step, standing in for a launch landing exactly there. The counters record every window
    /// operation the flow decided on.
    #[derive(Default)]
    struct FakeHide {
        unmap: Option<super::HideUnmap>,
        settle: Option<super::Settle>,
        on_unmap: Option<Box<dyn FnOnce() + Send>>,
        on_settle: Option<Box<dyn FnOnce() + Send>>,
        on_record: Option<Box<dyn FnOnce() + Send>>,
        on_restore: Option<Box<dyn FnOnce() + Send>>,
        recovered: u32,
        restored: Vec<u32>,
        kept: Vec<u32>,
        recorded: u32,
        snapshots: u32,
        armed: Vec<u64>,
        covered: u32,
        cover: Option<Reclaim>,
        order: Vec<&'static str>,
    }

    impl super::HideOps for FakeHide {
        fn cover_foreign(&mut self, _: u64) -> bool { self.covered += 1; true }
        fn cover_app(&mut self, _: u64) -> Reclaim { self.order.push("cover"); self.cover.expect("cover") }
        fn unmap_covered(&mut self, visible: Vec<(u32, u32)>, front: Option<u32>) -> super::HideUnmap {
            self.order.push("unmap");
            let wins = visible.iter().map(|&(w, _)| w).collect();
            super::HideUnmap::Unmapped { visible, front, wins }
        }
        fn recover_deck(&mut self) { self.recovered += 1; }
        fn unmap_front(&mut self) -> super::HideUnmap {
            if let Some(f) = self.on_unmap.take() { f(); }
            self.unmap.take().expect("unmap outcome")
        }
        fn settle(&mut self, _: &[u32], _: u64) -> super::Settle {
            if let Some(f) = self.on_settle.take() { f(); }
            self.settle.take().expect("settle outcome")
        }
        fn restore(&mut self, wins: &[u32]) {
            if let Some(f) = self.on_restore.take() { f(); }
            self.restored.extend_from_slice(wins);
        }
        fn keep_hidden(&mut self, wins: &[u32]) { self.kept.extend_from_slice(wins); }
        fn record_and_freeze(&mut self, _: &[(u32, u32)], _: Option<u32>) -> Option<(Vec<u32>, Vec<u32>)> {
            if let Some(f) = self.on_record.take() { f(); }
            self.recorded += 1;
            Some((Vec::new(), Vec::new()))
        }
        fn snapshot(&mut self, _: Vec<u32>, _: Vec<u32>, _: Option<u32>) { self.snapshots += 1; }
        fn arm(&mut self, gen: u64) { self.armed.push(gen); }
    }

    /// App A (group 7, window 123) unmapped by phase 1, as in Sol's `rollback.rs` replay.
    fn unmapped_a() -> super::HideUnmap {
        super::HideUnmap::Unmapped { visible: vec![(123, 7)], front: Some(7), wins: vec![123] }
    }

    /// Regression (round 3, R3, Sol's `rollback.rs` replay on the production flow): a hide whose
    /// settle step FAILS must not restore its old app once a newer launch has superseded it.
    /// Before the fix the Failed branch re-mapped A unconditionally, under X11 only, which a
    /// launch neither waits for nor invalidates. Two schedules from the review:
    /// - the launch lands before the verdict, and its Steam watch is why settle sees a live
    ///   game and fails;
    /// - a genuine Failed verdict (foreign focus), then the launch lands before the rollback.
    ///
    /// In the fake both inject the launch while settle runs, which is the step before the
    /// rollback's commit. The commit check sits AFTER the verdict, so both reach it superseded.
    #[test]
    fn a_failed_settle_never_restores_the_app_over_a_newer_launch() {
        let _serial = crate::sync::lock_or_recover(&GUARD_TESTS, "switcher.tests.GUARD_TESTS");
        for schedule in ["steam-watch claim, then Failed verdict", "Failed verdict, then launch"] {
            let hide = super::deliberate();
            let mut ops = FakeHide {
                unmap: Some(unmapped_a()),
                settle: Some(super::Settle::Failed),
                on_settle: Some(Box::new(launch_cancel)),
                ..Default::default()
            };
            assert!(!super::hide_flow(hide.gen, &mut ops), "{schedule}: superseded hide claimed Home");
            assert!(ops.restored.is_empty(), "{schedule}: old app re-mapped over the newer launch");
            assert_eq!(ops.recorded, 1, "{schedule}: hidden app not recorded (unrecoverable)");
            assert_eq!((ops.snapshots, ops.armed.len()), (0, 0), "{schedule}: snapshot or guard after launch");
        }
    }

    /// Control for the above: with nothing superseding it, a failed settle DOES put the app
    /// back (and does nothing else), so the zero above means "vetoed".
    #[test]
    fn a_failed_settle_restores_the_app_when_nothing_superseded_it() {
        let _serial = crate::sync::lock_or_recover(&GUARD_TESTS, "switcher.tests.GUARD_TESTS");
        let hide = super::deliberate();
        let mut ops = FakeHide { unmap: Some(unmapped_a()), settle: Some(super::Settle::Failed), ..Default::default() };
        assert!(!super::hide_flow(hide.gen, &mut ops));
        assert_eq!(ops.restored, vec![123]);
        assert_eq!((ops.recorded, ops.snapshots, ops.armed.len()), (0, 0, 0));
    }

    /// R3, the other ordering: a rollback that already committed holds the commit lock across
    /// its re-map, so a launch arriving mid-rollback is ordered after it, without blocking the
    /// thread that polls it.
    #[test]
    fn a_launch_waits_for_a_failed_hides_rollback_already_committing() {
        let _serial = crate::sync::lock_or_recover(&GUARD_TESTS, "switcher.tests.GUARD_TESTS");
        let (in_restore_tx, in_restore_rx) = std::sync::mpsc::channel();
        let (finish_tx, finish_rx) = std::sync::mpsc::channel::<()>();
        let hide = std::thread::spawn(move || {
            let t = super::deliberate();
            let mut ops = FakeHide {
                unmap: Some(unmapped_a()),
                settle: Some(super::Settle::Failed),
                on_restore: Some(Box::new(move || {
                    let _ = in_restore_tx.send(());
                    let _ = finish_rx.recv(); // mid re-map
                })),
                ..Default::default()
            };
            (super::hide_flow(t.gen, &mut ops), ops.restored)
        });
        in_restore_rx.recv_timeout(Duration::from_secs(5)).expect("rollback never committed");
        let (polled_tx, polled_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            use std::future::Future as _;
            let mut fut = std::pin::pin!(super::cancel_home_guard());
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            let _ = polled_tx.send(fut.as_mut().poll(&mut cx).is_pending());
        });
        let pending = polled_rx.recv_timeout(Duration::from_millis(500))
            .expect("polling a launch's cancellation blocked its thread");
        assert!(pending, "launch went ahead while the rollback was still re-mapping");
        let (launched_tx, launched_rx) = std::sync::mpsc::channel();
        let launch = std::thread::spawn(move || { launch_cancel(); let _ = launched_tx.send(()); });
        assert!(launched_rx.recv_timeout(Duration::from_millis(150)).is_err(),
            "launch went ahead while the rollback was still re-mapping");
        finish_tx.send(()).unwrap();
        assert_eq!(hide.join().unwrap(), (false, vec![123]));
        launched_rx.recv_timeout(Duration::from_secs(5)).expect("launch never returned");
        launch.join().unwrap();
    }

    /// Sweep (round 3, S1): phase 1's partial-unmap rollback is a restore too. A launch that
    /// lands during the unmap must not have the half-hidden app put back over it. The windows
    /// that did unmap stay hidden AND recorded (recoverable from a card). Before the fix the
    /// rollback ran unconditionally inside the phase-1 X closure.
    #[test]
    fn a_partial_unmap_is_not_rolled_back_over_a_newer_launch() {
        let _serial = crate::sync::lock_or_recover(&GUARD_TESTS, "switcher.tests.GUARD_TESTS");
        let hide = super::deliberate();
        let mut ops = FakeHide {
            unmap: Some(super::HideUnmap::Partial(vec![1, 2])),
            on_unmap: Some(Box::new(launch_cancel)),
            ..Default::default()
        };
        assert!(!super::hide_flow(hide.gen, &mut ops));
        assert!(ops.restored.is_empty(), "partial unmap rolled back over the newer launch");
        assert_eq!(ops.kept, vec![1, 2], "unmapped windows left unrecorded");
        drop(hide);

        // Control: un-superseded, the partial unmap is rolled back and nothing is kept hidden.
        let hide = super::deliberate();
        let mut ops = FakeHide { unmap: Some(super::HideUnmap::Partial(vec![1, 2])), ..Default::default() };
        assert!(!super::hide_flow(hide.gen, &mut ops));
        assert_eq!((ops.restored, ops.kept), (vec![1, 2], vec![]));
    }

    /// Sweep (S2): re-mapping a deck window an earlier reclaim lost, at the start of a hide, is
    /// a restore of OUR window, so it obeys the generation too (skipped after a launch,
    /// retried on the next Guide press; DECK_WINS keeps the handle).
    #[test]
    fn deck_recovery_is_skipped_once_a_launch_superseded_the_hide() {
        let _serial = crate::sync::lock_or_recover(&GUARD_TESTS, "switcher.tests.GUARD_TESTS");
        let hide = super::deliberate();
        launch_cancel();
        let mut ops = FakeHide { unmap: Some(super::HideUnmap::Done(false)), ..Default::default() };
        let _ = super::hide_flow(hide.gen, &mut ops);
        assert_eq!(ops.recovered, 0, "deck re-mapped over a newer launch");
        drop(hide);

        let hide = super::deliberate();
        let mut ops = FakeHide { unmap: Some(super::HideUnmap::Done(false)), ..Default::default() };
        let _ = super::hide_flow(hide.gen, &mut ops);
        assert_eq!(ops.recovered, 1, "control: a current hide recovers the deck");
    }

    /// R1 at the production-flow level (round 2's tests used the helpers directly): a launch
    /// landing while the hide records and freezes vetoes the snapshot and the guard. Home was
    /// still reached, so the hide reports true.
    #[test]
    fn a_launch_during_the_freeze_vetoes_snapshot_and_guard_in_the_real_flow() {
        let _serial = crate::sync::lock_or_recover(&GUARD_TESTS, "switcher.tests.GUARD_TESTS");
        let hide = super::deliberate();
        let mut ops = FakeHide {
            unmap: Some(unmapped_a()),
            settle: Some(super::Settle::Home),
            on_record: Some(Box::new(launch_cancel)),
            ..Default::default()
        };
        assert!(super::hide_flow(hide.gen, &mut ops));
        assert_eq!((ops.snapshots, ops.armed.len(), ops.restored.len()), (0, 0, 0));
        drop(hide);

        let hide = super::deliberate();
        let mut ops = FakeHide { unmap: Some(unmapped_a()), settle: Some(super::Settle::Home), ..Default::default() };
        assert!(super::hide_flow(hide.gen, &mut ops));
        assert_eq!((ops.snapshots, ops.armed.clone()), (1, vec![hide.gen]), "control: snapshot + guard");
    }

    /// Sweep (S3): a card show maps the app and, on failure, `rollback_show` re-maps what was
    /// visible before. Both are restores. After a launch the show body must not run at all.
    /// (Without a session the body maps nothing either way, so the test observes whether it
    /// was entered.)
    #[test]
    fn a_card_show_is_vetoed_by_a_launch_that_landed_first() {
        let _serial = crate::sync::lock_or_recover(&GUARD_TESTS, "switcher.tests.GUARD_TESTS");
        let runs = || super::SHOW_BODY_RUNS.load(SeqCst);
        let show = super::deliberate();
        launch_cancel();
        let before = runs();
        assert!(!super::show_group_locked(u32::MAX, show.gen));
        assert_eq!(runs(), before, "show (and its rollback) ran after a newer launch");
        drop(show);

        let show = super::deliberate();
        let _ = super::show_group_locked(u32::MAX, show.gen);
        assert_eq!(runs(), before + 1, "control: a current show runs");
    }

    /// Sweep (S4): dismissing the overview re-shows the app it hid, which is a restore. After a
    /// launch it must not run (the snapshot is kept, and the app stays hidden and recoverable).
    #[test]
    fn an_overview_dismissal_is_vetoed_by_a_launch_that_landed_first() {
        let _serial = crate::sync::lock_or_recover(&GUARD_TESTS, "switcher.tests.GUARD_TESTS");
        let runs = || super::CANCEL_BODY_RUNS.load(SeqCst);
        let cancel = super::deliberate();
        launch_cancel();
        let before = runs();
        assert!(!super::deck_cancel_locked(cancel.gen));
        assert_eq!(runs(), before, "overview dismissal restored the app after a newer launch");
        drop(cancel);

        let cancel = super::deliberate();
        let _ = super::deck_cancel_locked(cancel.gen);
        assert_eq!(runs(), before + 1, "control: a current dismissal runs");
    }

    #[test]
    fn guide_tap_result_reports_direction_for_dashboard_reset() {
        assert_eq!(serde_json::to_string(&SwitchResult::Home).unwrap(), "\"home\"");
        assert_eq!(serde_json::to_string(&SwitchResult::App).unwrap(), "\"app\"");
        assert_eq!(serde_json::to_string(&SwitchResult::Nothing).unwrap(), "\"nothing\"");
        assert_eq!(serde_json::to_string(&SwitchResult::Unchanged).unwrap(), "\"unchanged\"");
    }

    /// Guide on Home with nothing open showed "Couldn't switch app". Only an open app that
    /// would not come forward is a failure.
    #[test]
    fn guide_tap_with_no_app_open_is_not_a_failure() {
        assert_eq!(super::no_app_shown(0), SwitchResult::Nothing);
        assert_eq!(super::no_app_shown(1), SwitchResult::Unchanged);
    }

    #[test]
    fn pgid_of_self_is_nonzero_and_bogus_pid_is_zero() {
        assert_ne!(pgid_of(std::process::id()), 0);
        assert_eq!(pgid_of(0), 0); // /proc/0 never exists
    }

    /// Run state from /proc/<pid>/stat field 3 — 'T' is SIGSTOPped. None once the pid is gone.
    fn proc_state(pid: u32) -> Option<char> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        stat.rsplit_once(')')?.1.split_whitespace().next()?.chars().next()
    }

    /// Poll `f` for up to ~2s. Process state changes are asynchronous, so the alternative is
    /// a flaky fixed sleep.
    fn wait_for(mut f: impl FnMut() -> bool) -> bool {
        for _ in 0..200 {
            if f() {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        false
    }

    /// SIGKILLs the whole test group on the way out, however the test ends — a SIGSTOPped
    /// `sleep` left behind by a failed assertion would otherwise never wake up to exit.
    struct KillGroup(u32);
    impl Drop for KillGroup {
        fn drop(&mut self) {
            unsafe { libc::kill(-(self.0 as i32), libc::SIGKILL) };
        }
    }

    /// Regression (review 2026-09-10, finding 1): a frozen process group whose LEADER dies
    /// must still be thawable.
    ///
    /// The freeze/thaw path verified identity only through the group leader — a LIVE_GROUPS
    /// record plus a readable leader start time. But a process group outlives its leader, and
    /// `watch_child`'s reaper removes the record the moment the leader exits. So: hide an app
    /// (group SIGSTOPped), leader dies, record removed — and every surviving member stayed in
    /// state 'T' forever, because the thaw now refused to signal a group it could no longer
    /// identify. This walks that exact lifecycle against real processes.
    ///
    /// **The member is deliberately OUR child, `setpgid`'d into the leader's group, not a
    /// child of the leader.** That detail is what makes this test test anything. If every
    /// survivor were a child of the leader, killing the leader would leave the group with no
    /// member whose parent is in another group in the same session — i.e. *orphaned* — and
    /// POSIX then has the kernel send SIGHUP+SIGCONT to the whole group. The survivors get
    /// thawed (and usually killed by the SIGHUP) by the kernel, which masks the bug entirely:
    /// written that way, this test passes against the unfixed code. Keeping a live parent
    /// outside the group is what holds the group un-orphaned and reproduces the real strand.
    #[test]
    fn frozen_group_is_thawed_after_its_leader_dies() {
        use std::os::unix::process::CommandExt as _;
        let _serial = crate::sync::lock_or_recover(&REGISTRIES, "watchdog.TEST_REGISTRIES");

        // `exec`: dash starts a command with vfork and sits in state 'D' until the child runs. A
        // SIGSTOP in that instant holds both, but the leader then never reads 'T' (seen in CI).
        let mut leader = std::process::Command::new("sh")
            .args(["-c", "exec sleep 30"])
            .process_group(0) // its own group, the way every launch spawns
            .spawn()
            .expect("spawn test group leader");
        let group = leader.id();
        let _cleanup = KillGroup(group);

        // A second member of the SAME group whose parent is this test process — see above.
        let mut member_child = std::process::Command::new("sleep")
            .arg("30")
            .process_group(group as i32)
            .spawn()
            .expect("spawn group member");
        let member_pid = member_child.id();

        assert!(wait_for(|| group_members(group).len() >= 2), "second member never appeared");
        crate::watchdog::track_group_for_test(group); // what a launch records

        // Hide → freeze. The roster is captured here, while the group cannot fork.
        let frozen = stop_group(group).expect("SIGSTOP should land on a live tracked group");
        assert!(frozen.members.len() >= 2, "roster missed a member: {:?}", frozen.members);
        assert!(frozen.members.iter().any(|&(p, _)| p == member_pid), "member not in roster");
        assert!(wait_for(|| frozen.members.iter().all(|&(p, _)| proc_state(p) == Some('T'))));

        // The leader dies and is reaped, and the watcher drops its record.
        let member = frozen
            .members
            .iter()
            .find(|&&(p, _)| p == member_pid)
            .copied()
            .expect("a non-leader member");
        unsafe { libc::kill(group as i32, libc::SIGKILL) };
        leader.wait().unwrap();
        crate::watchdog::forget_group_for_test(group);
        assert!(wait_for(|| proc_state(group).is_none()), "leader was not reaped");

        // The survivor is still frozen, and the leader-based check can no longer vouch for it
        // — this is precisely the state the old code called "done".
        assert_eq!(proc_state(member.0), Some('T'));
        assert!(
            !crate::watchdog::signal_group_verified(group, libc::SIGCONT),
            "leader-based verification should fail once the leader is gone"
        );

        // The fix: per-member identity recorded at freeze time thaws the survivor. The outcome
        // is `Leaderless`, not `Done` — the distinction is what tells the re-show path this
        // group is now running with nothing in LIVE_GROUPS able to hide or close it.
        assert_eq!(
            cont_frozen(&frozen),
            Thaw::Leaderless,
            "leaderless group reported as un-thawable"
        );
        assert!(
            wait_for(|| proc_state(member.0) != Some('T')),
            "surviving member left SIGSTOPped"
        );

        unsafe { libc::kill(member_pid as i32, libc::SIGKILL) };
        let _ = member_child.wait();
    }

    /// The other half of the same guard: per-member thawing must stay recycle-safe. A recorded
    /// pid whose start time no longer matches is a DIFFERENT process, and signalling it is
    /// exactly the bug the leader check existed to prevent — so the fallback must refuse it
    /// rather than trade one stranding bug for one stray-signal bug.
    #[test]
    fn member_thaw_refuses_a_recycled_pid() {
        use super::Frozen;

        // Our own pid with a deliberately wrong start time stands in for a recycled member:
        // same pid, different process. If the check were dropped, this would SIGSTOP the test
        // runner itself — which is why it asserts on a signal that would be very obvious.
        let me = std::process::id();
        let real = crate::watchdog::proc_start_time(me).unwrap();
        assert!(!crate::watchdog::signal_pid_verified(me, real ^ 0xffff, libc::SIGSTOP));

        // ...and a group with nothing verifiable left is reported as settled, not retried
        // forever (there is no one to strand).
        let dead = Frozen { group: u32::MAX, members: vec![(u32::MAX, 1)] };
        assert_eq!(cont_frozen(&dead), Thaw::Done);

        // pid 0 (kill's "our own group") and pid 1 (init) are never valid targets.
        assert!(!crate::watchdog::signal_pid_verified(0, 0, libc::SIGCONT));
        assert!(!crate::watchdog::signal_pid_verified(1, 1, libc::SIGCONT));
    }

    /// Spawn `sh -c "sleep 30"` as its own group leader plus a second member of that group whose
    /// parent is THIS test process. That parentage is load-bearing everywhere it is used: a group
    /// made only of the leader's own children becomes *orphaned* when the leader dies, and POSIX
    /// then has the kernel SIGHUP+SIGCONT it — which thaws the survivor for us and makes these
    /// tests pass against unfixed code. A live parent outside the group holds it un-orphaned.
    fn spawn_group_with_outside_parented_member(
    ) -> (std::process::Child, std::process::Child, u32, u32) {
        use std::os::unix::process::CommandExt as _;
        let leader = std::process::Command::new("sh")
            .args(["-c", "sleep 30"])
            .process_group(0) // its own group, the way every launch spawns
            .spawn()
            .expect("spawn test group leader");
        let group = leader.id();
        let member = std::process::Command::new("sleep")
            .arg("30")
            .process_group(group as i32)
            .spawn()
            .expect("spawn group member");
        let member_pid = member.id();
        assert!(wait_for(|| group_members(group).len() >= 2), "second member never appeared");
        (leader, member, group, member_pid)
    }

    /// Regression (leaderless session test, 2026-09-10): re-showing a leaderless survivor must
    /// not hand the user a window nothing can close.
    ///
    /// Dismissing the deck thaws the group and maps its windows back. For a group whose leader
    /// has been reaped that is a one-way door: `LIVE_GROUPS` will never list it again, so the
    /// re-shown window is invisible to `return_home` — the Guide hold, the user's last escape
    /// hatch, would run and reach nothing. Fixing the strand without this just moves it from
    /// "frozen and invisible" to "running and unclosable".
    #[test]
    fn a_leaderless_group_re_shown_from_the_deck_can_still_be_closed() {
        let _serial = crate::sync::lock_or_recover(&REGISTRIES, "watchdog.TEST_REGISTRIES");
        let (mut leader, mut member_child, group, member_pid) =
            spawn_group_with_outside_parented_member();
        let _cleanup = KillGroup(group);

        crate::watchdog::track_group_for_test(group);
        let frozen = stop_group(group).expect("SIGSTOP should land on a live tracked group");
        let member = *frozen.members.iter().find(|&&(p, _)| p == member_pid).expect("in roster");
        assert!(wait_for(|| proc_state(member.0) == Some('T')), "member never froze");
        crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED").push(frozen);

        unsafe { libc::kill(group as i32, libc::SIGKILL) };
        leader.wait().unwrap();
        crate::watchdog::forget_group_for_test(group);
        assert!(wait_for(|| proc_state(group).is_none()), "leader was not reaped");

        // Deck dismissed: the thaw lands and the caller drops the STOPPED record (deck_cancel
        // and show_group both do exactly this on a `true`).
        assert!(cont_group(group), "leaderless thaw should report the record as droppable");
        crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED").retain(|f| f.group != group);
        assert!(wait_for(|| proc_state(member.0) != Some('T')), "survivor left SIGSTOPped");
        assert!(
            crate::sync::lock_or_recover(&LEADERLESS, "switcher.LEADERLESS")
                .iter()
                .any(|f| f.group == group),
            "a re-shown leaderless group must leave a handle behind"
        );

        // Guide hold. With no LIVE_GROUPS entry and no STOPPED record, this handle is all there is.
        assert!(crate::watchdog::return_home(), "close-all reported that it reached nothing");
        assert!(
            wait_for(|| matches!(proc_state(member.0), None | Some('Z'))),
            "re-shown survivor was not closed (state {:?})",
            proc_state(member.0)
        );
        let _ = member_child.wait();
        assert!(
            crate::sync::lock_or_recover(&LEADERLESS, "switcher.LEADERLESS")
                .iter()
                .all(|f| f.group != group),
            "closed group left a leaderless handle behind"
        );
    }

    /// Regression (leaderless session test, 2026-09-10): the Guide HOLD — "close everything" —
    /// must reach a frozen group whose leader has already exited.
    ///
    /// Same lifecycle as the thaw test above, and the same reason it was broken: `return_home`
    /// walks `LIVE_GROUPS`, which is keyed on the launch leader, and `watch_child`'s reaper
    /// drops that entry the moment the leader exits. The group's members keep the pgid and stay
    /// SIGSTOPped behind an unmapped window — invisible to close-all, so the hold ran, signalled
    /// nobody, reported false, and the survivor sat in state 'T' behind a window the user could
    /// neither see nor close. Having the per-group helper (`forget_stopped`) did not cover this:
    /// nothing on the Guide-hold path called it.
    ///
    /// The member is our child `setpgid`'d into the leader's group, NOT a child of the leader —
    /// see the thaw test for why that topology is load-bearing (a group of the leader's own
    /// children becomes orphaned on its death and the kernel SIGHUP+SIGCONTs it, which makes
    /// this test pass against unfixed code).
    #[test]
    fn close_all_reaches_a_frozen_group_that_lost_its_leader() {
        use std::os::unix::process::CommandExt as _;
        let _serial = crate::sync::lock_or_recover(&REGISTRIES, "watchdog.TEST_REGISTRIES");

        let mut leader = std::process::Command::new("sh")
            .args(["-c", "sleep 30"])
            .process_group(0)
            .spawn()
            .expect("spawn test group leader");
        let group = leader.id();
        let _cleanup = KillGroup(group);

        let mut member_child = std::process::Command::new("sleep")
            .arg("30")
            .process_group(group as i32)
            .spawn()
            .expect("spawn group member");
        let member_pid = member_child.id();
        assert!(wait_for(|| group_members(group).len() >= 2), "second member never appeared");

        // Launch → hide: the group is tracked, then frozen and recorded exactly as hide_all
        // records it (freeze_groups pushes the roster into STOPPED).
        crate::watchdog::track_group_for_test(group);
        let frozen = stop_group(group).expect("SIGSTOP should land on a live tracked group");
        let member = frozen
            .members
            .iter()
            .find(|&&(p, _)| p == member_pid)
            .copied()
            .expect("member not in roster");
        assert!(wait_for(|| proc_state(member.0) == Some('T')), "member never froze");
        crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED").push(frozen);

        // The leader exits and is reaped — the group leaves LIVE_GROUPS, survivor and all.
        unsafe { libc::kill(group as i32, libc::SIGKILL) };
        leader.wait().unwrap();
        crate::watchdog::forget_group_for_test(group);
        assert!(wait_for(|| proc_state(group).is_none()), "leader was not reaped");
        assert!(
            !crate::watchdog::live_groups().contains(&group),
            "the reaped group must be invisible to the LIVE_GROUPS close loop"
        );
        assert_eq!(proc_state(member.0), Some('T'), "survivor should still be frozen");

        // The Guide hold. Before the fix this walked an empty list and returned false, so the
        // caller never even logged a close.
        assert!(crate::watchdog::return_home(), "close-all reported that it reached nothing");
        // 'Z' counts: TERM landed and the survivor is ours to reap. Anything but 'T' would be a
        // weaker assertion — it would also pass on a bare thaw that never closed anything.
        assert!(
            wait_for(|| matches!(proc_state(member.0), None | Some('Z'))),
            "surviving member was not closed (state {:?})",
            proc_state(member.0)
        );
        let _ = member_child.wait();

        // Closed means forgotten: a record left behind would have the exit hook blanket-CONT a
        // pgid that may since have been recycled.
        assert!(
            !crate::sync::lock_or_recover(&STOPPED, "switcher.STOPPED")
                .iter()
                .any(|f| f.group == group),
            "closed group left a frozen record behind"
        );
    }
}
