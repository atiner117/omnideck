// OmniDeck — Heroic games (Epic, GOG, Amazon) in the Games rail.
//
// Heroic keeps everything as JSON under its config dir (native `$XDG_CONFIG_HOME/heroic`,
// Flatpak `~/.var/app/com.heroicgameslauncher.hgl/config/heroic`):
//   Epic   (legendary): legendaryConfig/legendary/installed.json  {appName: {title, install_path, is_dlc}}
//                        (older Heroic: ~/.config/legendary/installed.json)
//                       store_cache/legendary_library.json        {library: [{app_name, title, art_*}]}
//   GOG    (gogdl):     gog_store/installed.json                   {installed: [{appName, install_path, is_dlc}]}
//                       store_cache/gog_library.json               {games: [{app_name, title, art_*}]}
//   Amazon (nile):      nile_config/nile/installed.json            [{id, path}]
//                       store_cache/nile_library.json              {library: [{app_name, title, art_*}]}
//   Hidden:             store/config.json                          {games: {hidden: [{appName}]}}
//   Last played:        store/timestamp.json                       {appName: {lastPlayed: ISO 8601}}
// Only INSTALLED games are imported; titles and art URLs come from the library caches.
//
// Art: Heroic's renderer loads every cover through its `imagecache://` protocol, which stores
// the download as `images-cache/<sha256(url)>` (no extension). The URL it hashes is the cover
// with Heroic's resize params appended (`<art_square>?h=400&resize=1&w=300`) — verified
// against a real cache on the couch box, 29/29 hits. So the art is local, no network: we hash
// the same URLs and look the files up. The `omnideck://` protocol sniffs these extensionless
// files' magic bytes (asset.rs).
//
// Each store is its own `GameSource` (`epic:<appName>`, `gog:<id>`, `amazon:<id>`), because
// the store id is what later per-game features key off (achievements, theme music). Heroic is
// only the launcher: `heroic --no-gui heroic://launch?appName=<id>&runner=<runner>` — the
// form Heroic's own desktop shortcuts use. Cold, `--no-gui` Heroic stays alive as the game's
// parent and exits after it (backend `launchEventCallback`: `if (isCLINoGui) app.exit()`), so
// the launch is owned like any other. A running Heroic takes the URL over its single-instance
// lock instead; the watchdog then follows `HEROIC_APP_NAME`, which Heroic sets on the game.
use crate::library::{tile_id, Game, GameSource, LaunchSpec};
use crate::watchdog::GameMarker;
use serde_json::Value;
use std::path::{Path, PathBuf};

const FLATPAK_ID: &str = "com.heroicgameslauncher.hgl";
/// The resize params Heroic's frontend appends to a box-art URL before caching it.
const BOX_PARAMS: &str = "?h=400&resize=1&w=300";

#[derive(Clone, Debug)]
struct Install {
    dir: PathBuf,
    flatpak: bool,
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute())
}

fn config_home() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home().map(|h| h.join(".config")))
}

/// Heroic config dirs that exist, native first.
fn installs() -> Vec<Install> {
    let mut v = Vec::new();
    if let Some(c) = config_home() {
        v.push(Install { dir: c.join("heroic"), flatpak: false });
    }
    if let Some(h) = home() {
        v.push(Install { dir: h.join(".var/app").join(FLATPAK_ID).join("config/heroic"), flatpak: true });
    }
    v.retain(|i| i.dir.is_dir());
    v
}

/// `images-cache/` of each Heroic install — the only Heroic dir the asset protocol may serve.
pub fn art_roots() -> Vec<PathBuf> {
    installs().into_iter().map(|i| i.dir.join("images-cache")).filter(|d| d.is_dir()).collect()
}

/// A store id that is safe to put inside the launch URL's query and a tile id: Epic hex
/// names, GOG numbers, Amazon `amzn1.adg.product.<uuid>`. Anything else (`&`, `=`, spaces…)
/// could smuggle extra query parameters into `heroic://launch`, so it is skipped.
pub(crate) fn valid_app_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn read_json(p: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()
}

/// One installed game before it becomes a `Game`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Installed {
    pub source: GameSource,
    pub app_name: String,
    pub title: Option<String>,
    pub install_path: String,
}

/// Installed entries of one store, from its `installed.json` value. DLC is skipped.
pub(crate) fn parse_installed(source: GameSource, v: &Value) -> Vec<Installed> {
    let is_dlc = |e: &Value| e.get("is_dlc").and_then(Value::as_bool).unwrap_or(false);
    let s = |e: &Value, k: &str| e.get(k).and_then(Value::as_str).map(str::to_string);
    match source {
        // {appName: {app_name, title, install_path, is_dlc}}
        GameSource::Epic => v
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, e)| !is_dlc(e))
            .map(|(k, e)| Installed {
                source,
                app_name: s(e, "app_name").unwrap_or_else(|| k.clone()),
                title: s(e, "title"),
                install_path: s(e, "install_path").unwrap_or_default(),
            })
            .collect(),
        // {installed: [{appName, install_path, is_dlc}]}
        GameSource::Gog => v
            .get("installed")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|e| !is_dlc(e))
            .filter_map(|e| {
                Some(Installed {
                    source,
                    app_name: s(e, "appName")?,
                    title: None,
                    install_path: s(e, "install_path").unwrap_or_default(),
                })
            })
            .collect(),
        // [{id, path}]
        GameSource::Amazon => v
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| {
                Some(Installed {
                    source,
                    app_name: s(e, "id")?,
                    title: None,
                    install_path: s(e, "path").unwrap_or_default(),
                })
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// A library-cache entry: (title, art_square, art_cover).
pub(crate) type LibEntry = (Option<String>, Option<String>, Option<String>);

/// Library-cache entries by app name. The caches are `{library: [...]}` (Epic, Amazon) or
/// `{games: [...]}` (GOG).
pub(crate) fn parse_library(v: &Value) -> std::collections::HashMap<String, LibEntry> {
    let list = v.get("library").or_else(|| v.get("games")).and_then(Value::as_array);
    list.into_iter()
        .flatten()
        .filter_map(|e| {
            let s = |k: &str| e.get(k).and_then(Value::as_str).filter(|x| !x.is_empty()).map(str::to_string);
            Some((s("app_name")?, (s("title"), s("art_square"), s("art_cover"))))
        })
        .collect()
}

/// App names in Heroic's own hidden list (`store/config.json` → `games.hidden[].appName`).
pub(crate) fn parse_hidden(v: &Value) -> std::collections::HashSet<String> {
    v.pointer("/games/hidden")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|e| e.get("appName").and_then(Value::as_str).map(str::to_string))
        .collect()
}

/// When Heroic last ran `app_name`, in epoch seconds (0 = never, like the other importers).
pub(crate) fn last_played(timestamps: &Value, app_name: &str) -> u64 {
    timestamps
        .get(app_name)
        .and_then(|e| e.get("lastPlayed"))
        .and_then(Value::as_str)
        .and_then(|s| time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok())
        .and_then(|t| u64::try_from(t.unix_timestamp()).ok())
        .unwrap_or(0)
}

/// Heroic's cache file name for `url`: lowercase hex sha256 of the exact URL string.
pub(crate) fn cache_name(url: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(url.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// First of `urls` that Heroic has already cached, as a local path.
fn cached(images: &Path, urls: &[String]) -> Option<String> {
    urls.iter().map(|u| images.join(cache_name(u))).find(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned())
}

fn runner(source: GameSource) -> &'static str {
    match source {
        GameSource::Gog => "gog",
        GameSource::Amazon => "nile",
        _ => "legendary",
    }
}

pub(crate) fn game_from(
    inst: &Installed,
    lib: Option<&LibEntry>,
    images: &Path,
    flatpak: bool,
    last_played: u64,
) -> Game {
    let (lib_title, square, cover) = lib.cloned().unwrap_or_default();
    let url = format!("heroic://launch?appName={}&runner={}", inst.app_name, runner(inst.source));
    let mut argv: Vec<String> = if flatpak {
        vec!["flatpak".into(), "run".into(), FLATPAK_ID.into()]
    } else {
        vec!["heroic".into()]
    };
    argv.extend(["--no-gui".into(), url.clone()]);
    let mut box_urls = Vec::new();
    if let Some(sq) = &square {
        box_urls.push(format!("{sq}{BOX_PARAMS}"));
        box_urls.push(sq.clone());
    }
    let hero_urls: Vec<String> = cover.iter().cloned().collect();
    Game {
        id: tile_id(inst.source, &inst.app_name),
        source: inst.source,
        source_id: inst.app_name.clone(),
        launch: LaunchSpec::Command {
            argv,
            marker: Some(GameMarker::new(
                &["heroic", "heroic-games-launcher/app.asar"],
                vec![("HEROIC_APP_NAME".into(), Some(inst.app_name.clone()))],
            )),
        },
        aliases: vec![
            url,
            format!("heroic://launch/{}/{}", runner(inst.source), inst.app_name),
        ],
        appid: String::new(),
        name: inst.title.clone().or(lib_title).unwrap_or_else(|| inst.app_name.clone()),
        installdir: inst.install_path.clone(),
        library_path: String::new(),
        installed: true,
        is_tool: false,
        last_played,
        art_box: cached(images, &box_urls),
        art_header: None,
        art_hero: cached(images, &hero_urls),
        art_logo: None,
    }
}

/// Where this Heroic keeps its Epic installs. Before it had its own legendary config dir it used
/// the standalone legendary's; one that has its own never launches games from there.
fn epic_installed_path(inst: &Install, config_home: Option<PathBuf>) -> PathBuf {
    let own = inst.dir.join("legendaryConfig");
    match config_home {
        Some(c) if !inst.flatpak && !own.exists() => c.join("legendary/installed.json"),
        _ => own.join("legendary/installed.json"),
    }
}

/// Everything installed in one Heroic config dir.
fn scan_install(inst: &Install) -> Vec<Game> {
    let d = &inst.dir;
    let hidden = read_json(&d.join("store/config.json")).map(|v| parse_hidden(&v)).unwrap_or_default();
    let timestamps = read_json(&d.join("store/timestamp.json")).unwrap_or_default();
    let images = d.join("images-cache");
    let epic_installed = read_json(&epic_installed_path(inst, config_home()));
    let stores = [
        (GameSource::Epic, epic_installed, "store_cache/legendary_library.json"),
        (GameSource::Gog, read_json(&d.join("gog_store/installed.json")), "store_cache/gog_library.json"),
        (GameSource::Amazon, read_json(&d.join("nile_config/nile/installed.json")), "store_cache/nile_library.json"),
    ];
    let mut out = Vec::new();
    for (source, installed, cache) in stores {
        let Some(installed) = installed else { continue };
        let lib = read_json(&d.join(cache)).map(|v| parse_library(&v)).unwrap_or_default();
        for i in parse_installed(source, &installed) {
            if !valid_app_name(&i.app_name) || hidden.contains(&i.app_name) {
                continue;
            }
            let played = last_played(&timestamps, &i.app_name);
            out.push(game_from(&i, lib.get(&i.app_name), &images, inst.flatpak, played));
        }
    }
    out
}

/// All installed Heroic games across native and Flatpak installs (native wins a duplicate).
pub fn scan() -> Vec<Game> {
    let mut games: Vec<Game> = Vec::new();
    for inst in installs() {
        for g in scan_install(&inst) {
            if !games.iter().any(|x| x.id == g.id) {
                games.push(g);
            }
        }
    }
    games
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fixture: a Heroic 2.22 config dir with the real file shapes from the couch box (titles
    /// kept, ids/paths/URLs replaced) plus GOG/Amazon/hidden/DLC cases. See README there.
    fn fixture() -> Install {
        Install { dir: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/heroic"), flatpak: false }
    }

    #[test]
    fn imports_installed_epic_gog_amazon_and_respects_hidden_and_dlc() {
        let games = scan_install(&fixture());
        let ids: Vec<&str> = games.iter().map(|g| g.id.as_str()).collect();
        assert!(ids.contains(&"epic:fa4240e57a3c46b39f169041b7811293"), "{ids:?}");
        assert!(ids.contains(&"gog:1207658924"), "{ids:?}");
        assert!(ids.contains(&"amazon:amzn1.adg.product.0000-test"), "{ids:?}");
        assert!(!ids.contains(&"epic:HiddenEpicGame"), "Heroic's hidden list is respected");
        assert!(!ids.contains(&"epic:SomeDlc"), "DLC is not a game tile");
        assert!(!ids.iter().any(|i| i.contains('&')), "unsafe app names are skipped");
        assert_eq!(games.len(), 3, "{ids:?}");

        let epic = games.iter().find(|g| g.source == GameSource::Epic).unwrap();
        assert_eq!(epic.name, "Hogwarts Legacy");
        assert_eq!(epic.source_id, "fa4240e57a3c46b39f169041b7811293");
        let gog = games.iter().find(|g| g.source == GameSource::Gog).unwrap();
        assert_eq!(gog.name, "The Witcher: Enhanced Edition", "GOG titles come from the library cache");
        let amazon = games.iter().find(|g| g.source == GameSource::Amazon).unwrap();
        assert_eq!(amazon.name, "Amazon Test Game");
    }

    #[test]
    fn standalone_legendary_games_are_only_for_a_heroic_without_its_own_dir() {
        let cfg = || Some(PathBuf::from("/cfg"));
        let own = fixture().dir.join("legendaryConfig/legendary/installed.json");
        assert_eq!(epic_installed_path(&fixture(), cfg()), own);
        let old = Install { dir: PathBuf::from("/nonexistent/heroic"), flatpak: false };
        assert_eq!(epic_installed_path(&old, cfg()), PathBuf::from("/cfg/legendary/installed.json"));
        let flat = Install { flatpak: true, ..old };
        assert!(epic_installed_path(&flat, cfg()).starts_with("/nonexistent"), "a Flatpak never sees ~/.config/legendary");
    }

    #[test]
    fn last_played_comes_from_heroics_timestamps() {
        let games = scan_install(&fixture());
        let played = |s| games.iter().find(|g| g.source == s).unwrap().last_played;
        assert_eq!(played(GameSource::Epic), 1_797_712_245, "2026-12-19T20:30:45.123Z");
        assert_eq!(played(GameSource::Gog), 0, "an unreadable date is 'never', not an error");
        assert_eq!(played(GameSource::Amazon), 0, "no entry");
    }

    #[test]
    fn launch_is_heroic_no_gui_protocol_argv() {
        let games = scan_install(&fixture());
        let gog = games.iter().find(|g| g.source == GameSource::Gog).unwrap();
        let LaunchSpec::Command { argv, marker } = &gog.launch else { panic!("command launch") };
        assert_eq!(argv, &["heroic", "--no-gui", "heroic://launch?appName=1207658924&runner=gog"]);
        assert!(marker.is_some());
        let amazon = games.iter().find(|g| g.source == GameSource::Amazon).unwrap();
        let LaunchSpec::Command { argv, .. } = &amazon.launch else { panic!() };
        assert!(argv[2].ends_with("&runner=nile"));

        let flat = Install { flatpak: true, ..fixture() };
        let g = scan_install(&flat).into_iter().find(|g| g.source == GameSource::Epic).unwrap();
        let LaunchSpec::Command { argv, .. } = &g.launch else { panic!() };
        assert_eq!(&argv[..4], &["flatpak", "run", "com.heroicgameslauncher.hgl", "--no-gui"]);
    }

    /// The cache file name scheme, pinned to a value computed from a real Heroic cache entry's
    /// URL shape, and the lookup that finds the fixture's cached cover.
    #[test]
    fn art_comes_from_heroics_own_image_cache() {
        assert_eq!(cache_name("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let games = scan_install(&fixture());
        let epic = games.iter().find(|g| g.source == GameSource::Epic).unwrap();
        let want = fixture().dir.join("images-cache").join(cache_name(
            "https://cdn.example.invalid/epic/square.jpg?h=400&resize=1&w=300",
        ));
        assert_eq!(epic.art_box.as_deref(), Some(want.to_string_lossy().as_ref()));
        assert!(epic.art_hero.is_none(), "uncached cover → no hero, not a dangling path");
    }

    #[test]
    fn app_names_are_checked_before_they_reach_a_url() {
        assert!(valid_app_name("fa4240e57a3c46b39f169041b7811293"));
        assert!(valid_app_name("1207658924"));
        assert!(valid_app_name("amzn1.adg.product.0b1c-77"));
        assert!(!valid_app_name("x&runner=evil"));
        assert!(!valid_app_name("a b"));
        assert!(!valid_app_name(""));
        assert!(!valid_app_name("../x"));
    }
}
