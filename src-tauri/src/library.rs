// OmniDeck — the game library: one Games rail fed by several launchers.
//
// Sources: Steam (this file), Lutris (`lutris.rs`), Heroic's Epic/GOG/Amazon stores
// (`heroic.rs`) and the game folders of emulators (`emulators.rs`). Every game is identified by
// `(source, source_id)` — the key later per-game features hang off (theme music, achievements:
// Steam appid, Epic/GOG ids, RetroAchievements) — and its tile id is `<source>:<source_id>`.
// `steam:<appid>` is byte-for-byte what the UI used before this was generalised, so stored
// favorites/recents keep working.
//
// Steam: parses Steam's VDF/ACF files (no Steam running required):
//   <root>/steamapps/libraryfolders.vdf   -> the set of library paths + their appids
//   <lib>/steamapps/appmanifest_<id>.acf   -> per-game name / installdir / StateFlags
// "installed" = StateFlags & 4. Libraries on unmounted paths (e.g. /mnt/games) are
// reported as unavailable and their games are skipped rather than shown as launchable.
//
// Art uses the new per-appid hashed-dir layout:
//   <root>/appcache/librarycache/<appid>/<hash>/library_capsule.jpg  (box / portrait)
//                                               library_hero.jpg     (wide background)
//                                        <appid>/logo.png            (transparent logo)
// Steam still has the older names for most games: library_600x900.jpg and header.jpg.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Which store/launcher a game was imported from. Serialized lowercase ("steam", "lutris",
/// "epic", "gog", "amazon", "retroarch", …) — it is also the tile-id prefix. Heroic games are keyed by their
/// STORE (Heroic is just the launcher), since the store id is what achievements, theme music
/// and the like are looked up by.
#[derive(Clone, Copy, Serialize, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum GameSource {
    Steam,
    Lutris,
    Epic,
    Gog,
    Amazon,
    Retroarch,
    Pcsx2,
    Dolphin,
    Cemu,
    Azahar,
}

impl GameSource {
    pub fn as_str(self) -> &'static str {
        match self {
            GameSource::Steam => "steam",
            GameSource::Lutris => "lutris",
            GameSource::Epic => "epic",
            GameSource::Gog => "gog",
            GameSource::Amazon => "amazon",
            GameSource::Retroarch => "retroarch",
            GameSource::Pcsx2 => "pcsx2",
            GameSource::Dolphin => "dolphin",
            GameSource::Cemu => "cemu",
            GameSource::Azahar => "azahar",
        }
    }

    /// The program these games come from, as `settings.launcher_only` names it (`LAUNCHERS`).
    pub fn launcher(self) -> &'static str {
        match self {
            GameSource::Epic | GameSource::Gog | GameSource::Amazon => "heroic",
            other => other.as_str(),
        }
    }
}

/// What `settings.launcher_only` may hold (LAUNCHERS in settings-defs.ts has the same).
pub const LAUNCHERS: [&str; 8] = ["steam", "lutris", "heroic", "retroarch", "pcsx2", "dolphin", "cemu", "azahar"];

/// How a game is started. Always argv, never a shell string: imported names and paths are
/// data from other programs' files and must never reach a shell (NOTES-SECURITY).
#[derive(Clone, Serialize, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub enum LaunchSpec {
    /// `steam steam://rungameid/<appid>`, watched by the Steam reaper watchdog.
    Steam { appid: String },
    /// Spawned in its own process group and watched like any launched app; `marker` lets the
    /// watchdog follow the game when the launcher hands it to an already-running instance.
    Command {
        argv: Vec<String>,
        #[serde(skip)]
        #[cfg_attr(test, ts(skip))]
        marker: Option<crate::watchdog::GameMarker>,
    },
}

#[derive(Clone, Serialize, Debug)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct Game {
    /// Tile id: `<source>:<source_id>` — the favorites/recents/launch-override key.
    pub id: String,
    pub source: GameSource,
    /// The launcher's own stable id: Steam appid, Lutris game id (`lutris:rungameid/<id>`),
    /// Epic app name, GOG product id, Amazon product id, an emulator game's file name.
    pub source_id: String,
    pub launch: LaunchSpec,
    /// Steam appid; empty for non-Steam sources.
    pub appid: String,
    pub name: String,
    /// Steam: the `steamapps/common/` dir name. Other sources: the game's install directory.
    pub installdir: String,
    /// Steam: the library root. Empty for other sources.
    pub library_path: String,
    pub installed: bool,
    pub is_tool: bool,
    // serde_json emits a plain JSON number (ts-rs would otherwise type u64 as bigint)
    #[cfg_attr(test, ts(type = "number"))]
    pub last_played: u64,
    pub art_box: Option<String>,
    pub art_header: Option<String>,
    pub art_hero: Option<String>,
    pub art_logo: Option<String>,
    /// Launcher URIs that mean "this game" (e.g. `lutris:rungameid/5`). A hand-made launcher
    /// tile whose argv contains one of these already IS this game — see `dedupe_against_apps`.
    #[serde(skip)]
    #[cfg_attr(test, ts(skip))]
    pub aliases: Vec<String>,
}

/// The tile id for `(source, source_id)`. For Steam this is exactly the pre-generalisation
/// `steam:<appid>`, which favorites and recents have stored for a long time.
pub fn tile_id(source: GameSource, source_id: &str) -> String {
    format!("{}:{source_id}", source.as_str())
}

#[derive(Clone, Serialize, Debug)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct LibrarySummary {
    pub path: String,
    pub label: String,
    pub available: bool,
    #[cfg_attr(test, ts(type = "number"))]
    pub app_count: usize,
}

#[derive(Clone, Serialize, Debug, Default)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct Library {
    pub steam_root: Option<String>,
    pub games: Vec<Game>,
    pub libraries: Vec<LibrarySummary>,
    pub errors: Vec<String>,
}

// ---- VDF deserialization targets (keyvalues-serde discards the root key) ----
#[derive(Deserialize)]
struct LibFolder {
    path: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    apps: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct AppManifest {
    appid: String,
    name: String,
    #[serde(rename = "StateFlags", default)]
    state_flags: String,
    #[serde(default)]
    installdir: String,
    #[serde(rename = "LastPlayed", default)]
    last_played: String,
}

/// Discover the active Steam root — the first standard location with a
/// `steamapps/libraryfolders.vdf`, or None if Steam isn't installed. Reused by the
/// `omnideck://` asset allowlist (`asset.rs`) as well as the library scan.
pub fn steam_root() -> Option<String> {
    let home = std::env::var("HOME").ok()?;
    [
        format!("{home}/.steam/steam"),
        format!("{home}/.local/share/Steam"),
        format!("{home}/.steam/root"),
    ]
    .into_iter()
    .find(|p| Path::new(&format!("{p}/steamapps/libraryfolders.vdf")).exists())
}

/// The title of one Steam game, from its manifest in whichever library folder holds it.
pub(crate) fn steam_title(appid: &str) -> Option<String> {
    let folders = fs::read_to_string(format!("{}/steamapps/libraryfolders.vdf", steam_root()?)).ok()?;
    title_in(keyvalues_serde::from_str(&folders).ok()?, appid)
}

fn title_in(folders: BTreeMap<String, LibFolder>, appid: &str) -> Option<String> {
    folders.values().filter(|f| f.apps.contains_key(appid)).find_map(|f| {
        let text = fs::read_to_string(format!("{}/steamapps/appmanifest_{appid}.acf", f.path)).ok()?;
        let manifest: AppManifest = keyvalues_serde::from_str(&text).ok()?;
        Some(manifest.name)
    })
}

/// Every source, merged into one list sorted by name. A source that isn't installed adds
/// nothing (Steam reports itself in `errors`; Lutris stays silent unless its DB is unreadable).
pub fn scan() -> Library {
    scan_without(&[])
}

/// `scan` without the games of the launchers in `launcher_only` (`settings.launcher_only`): those
/// have only their own tile. They are not read at all, so a problem there is none either.
pub fn scan_without(launcher_only: &[String]) -> Library {
    let wanted = |launcher: &str| !launcher_only.iter().any(|l| l == launcher);
    let mut lib = if wanted("steam") { scan_steam() } else { Library { steam_root: steam_root(), ..Default::default() } };
    if wanted("lutris") {
        let lutris = crate::lutris::scan();
        lib.games.extend(lutris.games);
        lib.errors.extend(lutris.errors);
    }
    if wanted("heroic") {
        lib.games.extend(crate::heroic::scan());
    }
    let emulators = crate::emulators::scan(launcher_only);
    lib.games.extend(emulators.games);
    lib.errors.extend(emulators.errors);
    one_per_id(&mut lib.games);
    lib.games.sort_by_key(|g| g.name.to_lowercase());
    lib
}

/// A Steam game can be in two library folders (a copied one, a drive shared with another PC). The
/// installed one stays. The dashboard draws nothing at all when an id comes twice.
fn one_per_id(games: &mut Vec<Game>) {
    games.sort_by_key(|g| !g.installed);
    let mut seen = std::collections::HashSet::new();
    games.retain(|g| seen.insert(g.id.clone()));
}

/// Drop imported games that a configured launcher tile already covers, so the same game never
/// shows twice. A tile covers a game when it has the game's tile id (the hand-made
/// `lutris:<N>` launchers predate the importer and use the same id scheme on purpose), or when
/// any of its argv is one of the game's launcher URIs (`lutris:rungameid/<N>`), whatever the
/// tile's own id. The hand-made tile wins: it may carry custom art or launch overrides.
/// A Steam game has no aliases, so only a tile with its very id replaces it.
pub fn dedupe_against_apps(games: &mut Vec<Game>, apps: &[crate::apps::App]) {
    games.retain(|g| {
        !apps.iter().any(|a| a.id == g.id || a.exec.iter().any(|arg| g.aliases.contains(arg)))
    });
}

/// The mark on the processes of the game that a hand-made tile starts, if one of its arguments is
/// the Lutris or Heroic address of an installed game.
pub fn marker_of(exec: &[String]) -> Option<crate::watchdog::GameMarker> {
    let has = |scheme: &str| exec.iter().any(|a| a.starts_with(scheme));
    let games = if has("lutris:") {
        crate::lutris::scan().games
    } else if has("heroic://") {
        crate::heroic::scan()
    } else {
        return None;
    };
    marker_among(games, exec)
}

fn marker_among(games: Vec<Game>, exec: &[String]) -> Option<crate::watchdog::GameMarker> {
    let flatpak = |argv: &[String]| argv.first().is_some_and(|cmd| cmd.rsplit('/').next() == Some("flatpak"));
    games.into_iter().find_map(|g| match g.launch {
        LaunchSpec::Command { argv, marker }
            if flatpak(&argv) == flatpak(exec) && g.aliases.iter().any(|a| exec.contains(a)) => marker,
        _ => None,
    })
}

fn scan_steam() -> Library {
    // One scan at a time: a folder that is still being read when the next one starts hangs.
    static SCANNING: Mutex<()> = Mutex::new(());
    let _one = crate::sync::lock_or_recover(&SCANNING, "library.SCANNING");
    let mut lib = Library::default();

    let steam_root = match steam_root() {
        Some(r) => r,
        None => {
            lib.errors
                .push("Steam not found (HOME unset or no steamapps/libraryfolders.vdf)".into());
            return lib;
        }
    };
    lib.steam_root = Some(steam_root.clone());

    let lf_path = format!("{steam_root}/steamapps/libraryfolders.vdf");
    let lf_text = match fs::read_to_string(&lf_path) {
        Ok(t) => t,
        Err(e) => {
            lib.errors.push(format!("read {lf_path}: {e}"));
            return lib;
        }
    };
    let folders: BTreeMap<String, LibFolder> = match keyvalues_serde::from_str(&lf_text) {
        Ok(f) => f,
        Err(e) => {
            lib.errors.push(format!("parse libraryfolders.vdf: {e}"));
            return lib;
        }
    };

    let art_root = format!("{steam_root}/appcache/librarycache");
    // Side by side, so two drives that are waking up are waited for once.
    let folders: Vec<_> = folders
        .into_values()
        .map(|f| {
            let (path, label, app_count, art_root) = (f.path.clone(), f.label.clone(), f.apps.len(), art_root.clone());
            (start_reading(&path, move || scan_folder(f, &art_root)), path, label, app_count)
        })
        .collect();
    let deadline = Instant::now() + DRIVE_TIMEOUT;
    for (found, path, label, app_count) in folders {
        let left = deadline.saturating_duration_since(Instant::now());
        match found.as_ref().and_then(|found| found.recv_timeout(left).ok()) {
            Some(there) => {
                lib.libraries.extend(there.libraries);
                lib.games.extend(there.games);
                lib.errors.extend(there.errors);
            }
            None => {
                if found.is_some() {
                    tracing::warn!("library: the drive of {path} does not answer, {app_count} games left out");
                }
                lib.errors.push(format!("library '{label}' at {path} does not answer, {app_count} games skipped"));
                lib.libraries.push(LibrarySummary { path, label, available: false, app_count });
            }
        }
    }

    lib
}

/// How long a drive with games may take. One that was asleep needs up to ten seconds.
pub(crate) const DRIVE_TIMEOUT: Duration = Duration::from_secs(12);

/// Read a library folder on a thread of its own: a read from a network drive that is gone can
/// hang for good, and the games of the other drives must not wait for it. None while the last
/// read of this folder still hangs: no wait, and never a second thread that hangs too.
pub(crate) fn start_reading<T: Send + 'static>(path: &str, read: impl FnOnce() -> T + Send + 'static) -> Option<Receiver<T>> {
    static READING: Mutex<Vec<String>> = Mutex::new(Vec::new());
    /// Takes the folder off the list, also when the read panics.
    struct Done(String);
    impl Drop for Done {
        fn drop(&mut self) {
            crate::sync::lock_or_recover(&READING, "library.READING").retain(|p| *p != self.0);
        }
    }
    let mut reading = crate::sync::lock_or_recover(&READING, "library.READING");
    if reading.iter().any(|p| p == path) {
        return None;
    }
    reading.push(path.to_string());
    let done = Done(path.to_string());
    let (send, found) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = read();
        drop(done);
        let _ = send.send(result);
    });
    Some(found)
}

/// The games of one Steam library folder.
fn scan_folder(folder: LibFolder, art_root: &str) -> Library {
    let mut lib = Library::default();
    let steamapps = format!("{}/steamapps", folder.path);
    let available = Path::new(&steamapps).is_dir();
    lib.libraries.push(LibrarySummary {
        path: folder.path.clone(),
        label: folder.label.clone(),
        available,
        app_count: folder.apps.len(),
    });
    if !available {
        lib.errors.push(format!(
            "library '{}' at {} is unavailable (not mounted?) — {} games skipped",
            folder.label,
            folder.path,
            folder.apps.len()
        ));
        return lib;
    }
    for appid in folder.apps.keys() {
        let manifest = format!("{steamapps}/appmanifest_{appid}.acf");
        let text = match fs::read_to_string(&manifest) {
            Ok(t) => t,
            Err(e) => {
                lib.errors.push(format!("read {manifest}: {e}"));
                continue;
            }
        };
        let m: AppManifest = match keyvalues_serde::from_str(&text) {
            Ok(m) => m,
            Err(e) => {
                lib.errors.push(format!("parse {manifest}: {e}"));
                continue;
            }
        };
        let installed = m
            .state_flags
            .parse::<u32>()
            .map(|f| f & 4 != 0)
            .unwrap_or(false);
        let is_tool = is_tool_name(&m.name);
        let last_played = m.last_played.parse::<u64>().unwrap_or(0);
        let (art_box, art_header, art_hero, art_logo) = resolve_art(art_root, appid);
        lib.games.push(Game {
            id: tile_id(GameSource::Steam, &m.appid),
            source: GameSource::Steam,
            source_id: m.appid.clone(),
            launch: LaunchSpec::Steam { appid: m.appid.clone() },
            aliases: Vec::new(),
            appid: m.appid,
            name: m.name,
            installdir: m.installdir,
            library_path: folder.path.clone(),
            installed,
            is_tool,
            last_played,
            art_box,
            art_header,
            art_hero,
            art_logo,
        });
    }

    lib
}

/// Walk `<art_root>/<appid>` (a few levels deep) and pick out the named art files.
/// Returns (box/capsule, header, hero, logo).
fn resolve_art(
    art_root: &str,
    appid: &str,
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let mut files = Vec::new();
    collect_files(Path::new(&format!("{art_root}/{appid}")), &mut files, 0);
    let pick = |name: &str| {
        files
            .iter()
            .find(|p| p.file_name().map(|f| f == name).unwrap_or(false))
            .map(|p| p.to_string_lossy().into_owned())
    };
    (
        pick("library_capsule.jpg").or_else(|| pick("library_600x900.jpg")),
        pick("library_header.jpg").or_else(|| pick("header.jpg")),
        pick("library_hero.jpg"),
        pick("logo.png"),
    )
}

/// Steam runtimes / redistributables are listed as "installed" but aren't games.
fn is_tool_name(name: &str) -> bool {
    const PATTERNS: [&str; 4] =
        ["Steam Linux Runtime", "Steamworks Common Redistributables", "EasyAntiCheat Runtime", "Steam Runtime"];
    // "Proton 9.0 (Beta)", "Proton - Experimental", "Proton Hotfix": a game can have the word in
    // its title too.
    let proton = name.strip_prefix("Proton ").map(|v| v.trim_start_matches("- "));
    proton.is_some_and(|v| {
        v.starts_with(|c: char| c.is_ascii_digit())
            || v.ends_with("Runtime")
            || ["Experimental", "Hotfix", "Next"].iter().any(|n| v.starts_with(n))
    }) || PATTERNS.iter().any(|p| name.contains(p))
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>, depth: u8) {
    if depth > 3 {
        return;
    }
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                collect_files(&p, out, depth + 1);
            } else {
                out.push(p);
            }
        }
    }
}

pub fn report(lib: &Library) -> String {
    let mut s = String::from("OmniDeck library scan\n");
    s.push_str(&format!(
        "  steam root:  {}\n",
        lib.steam_root.as_deref().unwrap_or("(not found)")
    ));
    s.push_str("  libraries:\n");
    for l in &lib.libraries {
        s.push_str(&format!(
            "    - [{}] {} ({} apps)  {}\n",
            if l.available { "ok " } else { "N/A" },
            l.path,
            l.app_count,
            if l.label.is_empty() {
                String::new()
            } else {
                format!("\"{}\"", l.label)
            }
        ));
    }
    s.push_str(&format!("  games found: {}\n", lib.games.len()));
    for g in &lib.games {
        let id = if g.source == GameSource::Steam { g.appid.clone() } else { g.id.clone() };
        let (b, hd, h, l) = (&g.art_box, &g.art_header, &g.art_hero, &g.art_logo);
        let art = format!(
            "box:{} header:{} hero:{} logo:{}",
            if b.is_some() { "✓" } else { "·" },
            if hd.is_some() { "✓" } else { "·" },
            if h.is_some() { "✓" } else { "·" },
            if l.is_some() { "✓" } else { "·" },
        );
        s.push_str(&format!(
            "    - {:>9}  {:<40} {}\n",
            id,
            truncate(&g.name, 40),
            art
        ));
    }
    if !lib.errors.is_empty() {
        s.push_str("  notes:\n");
        for e in &lib.errors {
            s.push_str(&format!("    - {e}\n"));
        }
    }
    s
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(n - 1).collect();
        t.push('…');
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, exec: &[&str]) -> crate::apps::App {
        toml::from_str(&format!(
            "id = {id:?}\nname = \"x\"\nicon = \"\"\naccent = \"\"\nexec = {:?}",
            exec
        ))
        .unwrap()
    }

    fn lutris(id: i64) -> Game {
        let row = crate::lutris::Row {
            id,
            name: format!("Game {id}"),
            slug: format!("game-{id}"),
            runner: "wine".into(),
            service: String::new(),
            directory: String::new(),
            lastplayed: 0,
        };
        crate::lutris::game_from_row(&row, &[], false)
    }

    fn steam(appid: &str) -> Game {
        Game {
            id: tile_id(GameSource::Steam, appid),
            source: GameSource::Steam,
            source_id: appid.into(),
            launch: LaunchSpec::Steam { appid: appid.into() },
            appid: appid.into(),
            name: appid.into(),
            installdir: String::new(),
            library_path: String::new(),
            installed: true,
            is_tool: false,
            last_played: 0,
            art_box: None,
            art_header: None,
            art_hero: None,
            art_logo: None,
            aliases: Vec::new(),
        }
    }

    /// Favorites and recents have stored `steam:<appid>` for a long time — the generic id
    /// must produce exactly that.
    /// A tile the user made for a game the import knows starts, follows and finds the same game.
    #[test]
    fn a_hand_made_tile_has_the_mark_of_its_game() {
        let mark = |v: &str| crate::watchdog::GameMarker::new(&["lutris"], vec![("GAME_NAME".into(), Some(v.into()))]);
        let game = |argv: &[&str], uri: &str, name: &str| {
            let mut g = steam("1");
            g.launch = LaunchSpec::Command { argv: argv.iter().map(|a| a.to_string()).collect(), marker: Some(mark(name)) };
            g.aliases = vec![uri.into()];
            g
        };
        let of = |exec: &[&str]| {
            let games = vec![
                game(&["lutris"], "lutris:rungameid/5", "native"),
                game(&["flatpak", "run"], "lutris:rungameid/5", "flatpak"),
            ];
            marker_among(games, &exec.iter().map(|a| a.to_string()).collect::<Vec<_>>())
        };
        assert_eq!(of(&["/usr/bin/lutris", "lutris:rungameid/5"]), Some(mark("native")));
        assert_eq!(of(&["flatpak", "run", "net.lutris.Lutris", "lutris:rungameid/5"]), Some(mark("flatpak")));
        assert_eq!(of(&["lutris", "lutris:rungameid/50"]), None);
        assert_eq!(marker_of(&["brave".into(), "https://example.org".into()]), None);
    }

    #[test]
    fn steam_tile_ids_are_unchanged() {
        assert_eq!(tile_id(GameSource::Steam, "1245620"), "steam:1245620");
        assert_eq!(steam("570").id, "steam:570");
        let json = serde_json::to_value(steam("570")).unwrap();
        assert_eq!(json["id"], "steam:570");
        assert_eq!(json["source"], "steam");
        assert_eq!(json["launch"], serde_json::json!({ "kind": "steam", "appid": "570" }));
        assert!(json.get("aliases").is_none(), "internal fields stay off the IPC shape");
    }

    #[test]
    fn a_game_in_two_library_folders_is_one_tile() {
        let at = |appid: &str, path: &str, installed| Game { library_path: path.into(), installed, ..steam(appid) };
        let mut games = vec![at("1", "a", false), at("2", "a", true), at("1", "b", true), at("2", "b", true)];
        one_per_id(&mut games);
        let left: Vec<_> = games.iter().map(|g| (g.id.as_str(), g.library_path.as_str())).collect();
        assert_eq!(left, [("steam:2", "a"), ("steam:1", "b")]);
    }

    #[test]
    fn covers_are_found_under_the_new_and_the_older_names() {
        let root = std::env::temp_dir().join(format!("omnideck-art-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for f in ["1/ab/library_capsule.jpg", "1/library_600x900.jpg", "1/cd/library_header.jpg", "1/header.jpg",
                  "2/library_600x900.jpg", "2/header.jpg", "2/library_hero.jpg", "3/logo.png"] {
            fs::create_dir_all(root.join(f).parent().unwrap()).unwrap();
            fs::write(root.join(f), "").unwrap();
        }
        let art = |id| resolve_art(root.to_str().unwrap(), id);
        let at = |f: &str| Some(root.join(f).to_string_lossy().into_owned());
        assert_eq!(art("1"), (at("1/ab/library_capsule.jpg"), at("1/cd/library_header.jpg"), None, None));
        assert_eq!(art("2"), (at("2/library_600x900.jpg"), at("2/header.jpg"), at("2/library_hero.jpg"), None));
        assert_eq!(art("3"), (None, None, None, at("3/logo.png")));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn every_source_belongs_to_a_launcher_that_the_settings_page_lists() {
        use GameSource::*;
        for source in [Steam, Lutris, Epic, Gog, Amazon, Retroarch, Pcsx2, Dolphin, Cemu, Azahar] {
            assert!(LAUNCHERS.contains(&source.launcher()), "{source:?}");
        }
        let page = include_str!("../../src/lib/settings-defs.ts");
        let listed: Vec<&str> = page.split("  { id: \"").skip(1).filter_map(|l| l.split('"').next()).collect();
        assert_eq!(listed, LAUNCHERS);
    }

    #[test]
    fn proton_versions_are_tools_and_games_named_proton_are_not() {
        for tool in ["Proton 9.0", "Proton 9.0 (Beta)", "Proton 3.16", "Proton Experimental", "Proton - Experimental",
                     "Proton Hotfix", "Proton Next", "Proton BattlEye Runtime", "Proton EasyAntiCheat Runtime",
                     "Steam Linux Runtime 3.0 (sniper)", "Steamworks Common Redistributables"] {
            assert!(is_tool_name(tool), "{tool}");
        }
        for game in ["Proton Pulse", "Protoncore", "Mega Proton 3", "Proton"] {
            assert!(!is_tool_name(game), "{game}");
        }
    }

    #[test]
    fn a_drive_that_hangs_is_given_up_and_read_again_when_it_answers() {
        let (answer, wait) = std::sync::mpsc::channel::<()>();
        let read = |r: Option<Receiver<u8>>| r.and_then(|r| r.recv_timeout(Duration::from_millis(500)).ok());
        assert_eq!(read(start_reading("/dead", move || wait.recv().map(|_| 1).unwrap_or(0))), None);
        assert!(start_reading("/dead", || 2).is_none(), "no second thread while the first one hangs");
        assert_eq!(read(start_reading("/good", || 3)), Some(3), "the other drives are read");
        answer.send(()).unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            if read(start_reading("/dead", || 4)) == Some(4) { return; }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("still given up after it answered");
    }

    #[test]
    fn command_launch_serializes_argv_but_never_the_marker() {
        let json = serde_json::to_value(lutris(5)).unwrap();
        assert_eq!(json["id"], "lutris:5");
        assert_eq!(json["launch"], serde_json::json!({ "kind": "command", "argv": ["lutris", "lutris:rungameid/5"] }));
    }

    /// The couch box has hand-made `lutris:5`… launcher tiles (exec `lutris lutris:rungameid/5`)
    /// from before the importer. The import must not show a second tile for those games.
    #[test]
    fn hand_made_launcher_tiles_win_over_imports() {
        let apps = vec![
            app("lutris:5", &["/usr/bin/lutris", "lutris:rungameid/5"]), // same id
            app("my-dw3", &["lutris", "lutris:rungameid/6"]),            // other id, same game
            app("cod", &["lutris", "lutris:rungame/game-7"]),            // by slug
            app("lutris:99", &["something-else"]),                       // id only
            app("steam:570", &["steam", "steam://rungameid/570"]),       // same id
            app("my-440", &["steam", "steam://rungameid/440"]),          // other id: both stay
        ];
        let mut games = vec![lutris(5), lutris(6), lutris(7), lutris(8), lutris(99), steam("570"), steam("440")];
        dedupe_against_apps(&mut games, &apps);
        let ids: Vec<&str> = games.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, ["lutris:8", "steam:440"]);
        // `lutris:rungameid/5` must not swallow `lutris:rungameid/50`
        let mut games = vec![lutris(50)];
        dedupe_against_apps(&mut games, &[app("x", &["lutris", "lutris:rungameid/5"])]);
        assert_eq!(games.len(), 1);
    }
}
