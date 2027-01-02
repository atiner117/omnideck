// OmniDeck — non-Steam app/media tiles (the "media" half of the launcher).
// Each entry carries a category (video | music | games | apps) so the UI can group
// them in the category rail. v1 auto-detects installed apps from PATH/flatpak; a
// user-editable ~/.config/omnideck/config.toml is the source of truth at runtime.
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct App {
    // Optional in a hand-written entry: `normalize` derives it from `name` on load.
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub icon: String,
    pub exec: Vec<String>,
    #[serde(default)]
    pub accent: String,
    #[serde(default)]
    pub category: String, // "video" | "music" | "games" | "apps"
    // Local artwork under $XDG_DATA_HOME/omnideck/art (or ~/.local/share/omnideck/art).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub art_icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub art_box: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub art_hero: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub enhancement: Option<crate::enhance::Enhancement>,
}

/// Give every entry without an `id` one made from its name ("Big Picture" → "big-picture"), so
/// one forgotten line does not make the whole config unreadable. The same name always gets the
/// same id, because favorites and recents refer to it. An id that is already set only changes if
/// an entry above has it too.
pub fn normalize(apps: &mut [App]) {
    for i in 0..apps.len() {
        apps[i].category = apps[i].category.trim().to_lowercase();
        let taken = apps[..i].iter().any(|a| a.id == apps[i].id);
        if !apps[i].id.trim().is_empty() && !taken {
            continue;
        }
        let words: Vec<String> = apps[i]
            .name
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect();
        let base = if taken { apps[i].id.clone() } else if words.is_empty() { "app".to_string() } else { words.join("-") };
        let mut id = base.clone();
        let mut n = 2;
        while apps.iter().any(|a| a.id == id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        apps[i].id = id;
    }
}

fn app(id: &str, name: &str, icon: &str, accent: &str, category: &str, exec: Vec<String>) -> App {
    App {
        id: id.into(),
        name: name.into(),
        icon: icon.into(),
        exec,
        accent: accent.into(),
        category: category.into(),
        art_icon: None,
        art_box: None,
        art_hero: None,
        enhancement: None,
    }
}

/// OmniDeck's persistent data directory: `$XDG_DATA_HOME/omnideck`, else ~/.local/share/omnideck.
pub fn data_dir() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share")))?;
    Some(base.join("omnideck"))
}

/// Persistent user-supplied artwork, independent of the evictable download caches.
pub fn art_dir() -> Option<std::path::PathBuf> {
    Some(data_dir()?.join("art"))
}

/// True when `bin` is on PATH (shared with commands::media_play's player pick).
pub fn has_bin(bin: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
        .unwrap_or(false)
}
fn has(bin: &str) -> bool {
    has_bin(bin)
}

/// First available browser, preferring Chromium-family (needed for `--app=` PWA mode).
/// Browsers that name an `--app` window after its page.
const CHROMIUM: [&str; 9] = ["brave", "brave-browser", "chromium", "chromium-browser", "google-chrome-stable", "google-chrome",
    "vivaldi-stable", "vivaldi", "microsoft-edge"];

pub fn is_chromium(program: &str) -> bool { CHROMIUM.contains(&program) }

/// With this, a page that starts to play pauses the one that plays. To the system a browser is one
/// player, whatever its pages do, so mpris.rs (one at a time) cannot do it.
const ONE_PAGE_PLAYS: &str = "AudioFocusEnforcement";

/// The argument that turns this on for the command `cmd` with `args`, None if that is no such browser.
/// Only the last `--enable-features` counts, so ours repeats the list that it replaces: the one in
/// `args`, or else in the file of flags that the start script of the package puts before them.
pub fn one_page_plays(cmd: &str, args: &[String]) -> Option<String> {
    let program = cmd.rsplit('/').next().filter(|p| is_chromium(p))?;
    let (system, user) = flags_files(program);
    let read = |p: std::path::PathBuf| std::fs::read_to_string(p).unwrap_or_default();
    let file = system.map(|p| read(p.into())).unwrap_or_default() + "\n" + &crate::config::config_base().map(|b| read(b.join(user))).unwrap_or_default();
    with_one_page_plays(&file, args)
}

/// Where Arch's and the AUR's packages look for flags.
fn flags_files(program: &str) -> (Option<&'static str>, &'static str) {
    match program {
        "chromium" | "chromium-browser" => (Some("/etc/chromium-flags.conf"), "chromium-flags.conf"),
        "google-chrome" | "google-chrome-stable" => (None, "chrome-flags.conf"),
        "vivaldi" | "vivaldi-stable" => (None, "vivaldi-stable.conf"),
        "microsoft-edge" => (None, "microsoft-edge-stable-flags.conf"),
        _ => (None, "brave-flags.conf"),
    }
}

fn with_one_page_plays(file: &str, args: &[String]) -> Option<String> {
    if args.iter().any(|a| a == "--") { return None; } // everything behind it is an address
    let list = |flag: &str| flag.trim_matches(['"', '\'']).strip_prefix("--enable-features=").map(|l| l.trim_matches(['"', '\'']).to_string());
    let in_file = || file.lines().filter(|l| !l.trim_start().starts_with('#')).flat_map(str::split_whitespace).filter_map(list).next_back();
    let mut features = args.iter().filter_map(|a| list(a)).next_back().or_else(in_file).unwrap_or_default();
    if features.split(',').any(|f| f == ONE_PAGE_PLAYS) { return None; }
    if !features.is_empty() { features.push(','); }
    Some(format!("--enable-features={features}{ONE_PAGE_PLAYS}"))
}

/// What to call a window of `program`: "Brave", "Google Chrome".
pub fn browser_name(program: &str) -> String {
    program.trim_end_matches("-stable").trim_end_matches("-browser").split('-')
        .map(|w| w[..1].to_uppercase() + &w[1..]).collect::<Vec<_>>().join(" ")
}

pub fn detect_browser() -> Option<String> {
    for b in [
        "brave", "brave-browser", "chromium", "google-chrome-stable", "google-chrome",
        "vivaldi-stable", "microsoft-edge", "firefox",
    ] {
        if has(b) {
            return Some(b.to_string());
        }
    }
    None
}

/// Steam and Heroic themselves, if installed.
fn launchers() -> Vec<App> {
    let mut v = Vec::new();
    if has("steam") {
        v.push(app("steam-bpm", "Big Picture", "🎮", "#1b2a44", "games",
            vec!["steam".into(), "steam://open/bigpicture".into()]));
    }
    if has("heroic") {
        v.push(app("heroic", "Heroic", "🦸", "#2a2250", "games", vec!["heroic".into()]));
    }
    v
}

/// Sensible default tiles for a fresh install (detected from what's present).
pub fn list() -> Vec<App> {
    let mut v = launchers();
    // jellyfin-mpv-shim is cast plumbing — it parks in the background as a cast target and
    // shows no UI, so it must never BE the tile (M2 finding: "Jellyfin" launched a tray
    // icon). The tile opens something browsable: the desktop client when installed
    // (detected_apps covers it), else the server's web client as a PWA — the shim's own
    // config knows the server address, so casting to the shim still works from there.
    if has("jellyfin-mpv-shim") && !has("jellyfinmediaplayer") {
        let url = jellyfin_server_url().unwrap_or_else(|| "http://localhost:8096".into());
        v.push(app("jellyfin", "Jellyfin", "🪼", "#005a8c", "video",
            vec!["BROWSER".into(), format!("--app={url}")]));
    }
    if has("brave") {
        v.push(app("web", "Web", "🌐", "#5a2d12", "apps", vec!["brave".into()]));
    }
    v
}

/// The Jellyfin server address from jellyfin-mpv-shim's own config
/// (`~/.config/jellyfin-mpv-shim/cred.json`, first `"address"` string found). The shim is
/// already paired with the user's server, so this beats guessing localhost. None on any
/// parse trouble — the caller falls back.
fn jellyfin_server_url() -> Option<String> {
    let path = crate::config::config_base()?.join("jellyfin-mpv-shim/cred.json");
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    fn find_address(v: &serde_json::Value) -> Option<String> {
        match v {
            serde_json::Value::Object(m) => m.iter().find_map(|(k, v)| {
                if k.eq_ignore_ascii_case("address") {
                    v.as_str().filter(|s| s.starts_with("http")).map(str::to_string)
                } else {
                    find_address(v)
                }
            }),
            serde_json::Value::Array(a) => a.iter().find_map(find_address),
            _ => None,
        }
    }
    find_address(&v)
}

pub(crate) fn installed_flatpaks() -> std::collections::HashSet<String> {
    // Cached for the process lifetime: `get_apps` runs at every mount and `flatpak list`
    // shells out (a slow flatpak remote can stall it) — pay that once, not per paint.
    // Installing an app mid-session just needs an app restart to show up, same as before
    // the tile would have needed a rescan anyway.
    static FLATPAKS: std::sync::OnceLock<std::collections::HashSet<String>> =
        std::sync::OnceLock::new();
    FLATPAKS
        .get_or_init(|| {
            let mut cmd = std::process::Command::new("flatpak");
            cmd.args(["list", "--app", "--columns=application"]);
            match crate::proc::output_with_timeout(cmd, std::time::Duration::from_secs(10)) {
                Some(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .map(|s| s.trim().to_string())
                    .collect(),
                _ => std::collections::HashSet::new(),
            }
        })
        .clone()
}

/// Native/flatpak media+music+game apps that are ACTUALLY installed (flatpak preferred,
/// native binary fallback). Only installed apps are returned — no broken tiles.
fn detected_apps() -> Vec<App> {
    let flatpaks = installed_flatpaks();
    // (id, name, icon, accent, flatpak_id, native_binary, category)
    let candidates = [
        ("spotify-app", "Spotify", "🎵", "#1db954", "com.spotify.Client", "spotify", "music"),
        ("feishin", "Feishin", "🎼", "#3478f6", "io.github.jeffvli.feishin", "feishin", "music"),
        ("plexamp", "Plexamp", "🎼", "#e5a00d", "", "plexamp", "music"),
        ("strawberry", "Strawberry", "🍓", "#ff6b6b", "org.strawberrymusicplayer.strawberry", "strawberry", "music"),
        ("tidal-hifi", "Tidal HiFi", "🌊", "#1a1a1a", "com.mastermindzh.tidal-hifi", "tidal-hifi", "music"),
        ("jellyfin-mp", "Jellyfin", "🪼", "#aa5cc3", "com.github.iwalton3.jellyfin-media-player", "jellyfinmediaplayer", "video"),
        ("plex-app", "Plex", "🎞️", "#e5a00d", "tv.plex.PlexDesktop", "plex-desktop", "video"),
        ("kodi", "Kodi", "📽️", "#17b2e7", "tv.kodi.Kodi", "kodi", "video"),
        ("vlc", "VLC", "🔶", "#ff8800", "org.videolan.VLC", "vlc", "video"),
        ("lutris", "Lutris", "🍷", "#ff5900", "net.lutris.Lutris", "lutris", "games"),
        ("retroarch", "RetroArch", "🕹️", "#222222", "org.libretro.RetroArch", "retroarch", "games"),
        ("esde", "EmulationStation", "👾", "#5b46f3", "org.es_de.frontend", "es-de", "games"),
        ("dolphin", "Dolphin", "🐬", "#5078ff", "org.DolphinEmu.dolphin-emu", "dolphin-emu", "games"),
        ("pcsx2", "PCSX2", "🎮", "#1a6fb5", "net.pcsx2.PCSX2", "pcsx2-qt", "games"),
        ("cemu", "Cemu", "🎮", "#00a3c7", "info.cemu.Cemu", "cemu", "games"),
        ("azahar", "Azahar", "🎮", "#c8332b", "org.azahar_emu.Azahar", "azahar", "games"),
        ("moonlight", "Moonlight", "🌙", "#5fb0e5", "com.moonlight_stream.Moonlight", "moonlight", "games"),
        ("steamlink", "Steam Link", "🔗", "#1b2a44", "com.valvesoftware.SteamLink", "steamlink", "games"),
        // System / desktop (detection-gated; KDE here, but generic binaries work elsewhere)
        ("systemsettings", "System Settings", "🛠️", "#3daee9", "", "systemsettings", "apps"),
        ("files", "Files", "📁", "#f2c14e", "", "dolphin", "apps"),
        ("terminal", "Terminal", "⌨️", "#2a2a2a", "", "konsole", "apps"),
    ];
    let mut out = Vec::new();
    for (id, name, icon, accent, fid, bin, category) in candidates {
        let exec = if !fid.is_empty() && flatpaks.contains(fid) {
            Some(vec!["flatpak".into(), "run".into(), fid.into()])
        } else if has(bin) {
            Some(vec![bin.into()])
        } else {
            None
        };
        if let Some(exec) = exec {
            out.push(app(id, name, icon, accent, category, exec));
        }
    }
    out
}

/// Is this tile in the Games category? `category` is optional in the config, so an entry without
/// one falls back like the UI's `catOf` (+page.svelte): the catalog's, then the two ids it knows.
/// `catalog` is only consulted for such an entry.
pub fn is_game_tile(a: &App, catalog: impl FnOnce() -> Vec<App>) -> bool {
    if !a.category.is_empty() {
        return a.category == "games";
    }
    match catalog().into_iter().find(|c| c.id == a.id) {
        Some(c) => c.category == "games",
        None => a.id == "steam-bpm" || a.id == "heroic",
    }
}

/// Built-in catalog: installed native/flatpak apps first, then browser app-mode entries
/// for mainstream services (the "BROWSER" token resolves to the host browser at launch).
pub fn catalog() -> Vec<App> {
    fn web(id: &str, name: &str, icon: &str, url: &str, accent: &str, category: &str) -> App {
        app(id, name, icon, accent, category, vec!["BROWSER".into(), format!("--app={url}")])
    }
    let mut v = launchers();
    v.extend(detected_apps());
    v.extend([
        // Video
        web("netflix", "Netflix", "🎬", "https://www.netflix.com", "#e50914", "video"),
        web("disney", "Disney+", "🏰", "https://www.disneyplus.com", "#113ccf", "video"),
        web("max", "Max", "🅷", "https://play.max.com", "#0046ff", "video"),
        web("hulu", "Hulu", "🟢", "https://www.hulu.com", "#1ce783", "video"),
        web("prime", "Prime Video", "📦", "https://www.primevideo.com", "#1f9fe5", "video"),
        web("crunchyroll", "Crunchyroll", "🍥", "https://www.crunchyroll.com", "#f47521", "video"),
        web("youtube", "YouTube", "▶️", "https://www.youtube.com", "#ff0000", "video"),
        web("appletv", "Apple TV+", "🍏", "https://tv.apple.com", "#333333", "video"),
        web("plex-web", "Plex", "🎞️", "https://app.plex.tv", "#e5a00d", "video"),
        web("twitch", "Twitch", "🟣", "https://www.twitch.tv", "#9146ff", "video"),
        web("peacock", "Peacock", "🦚", "https://www.peacocktv.com", "#0a0a0a", "video"),
        web("paramount", "Paramount+", "⛰️", "https://www.paramountplus.com", "#0064ff", "video"),
        web("tubi", "Tubi", "📺", "https://tubitv.com", "#fa382b", "video"),
        // Music
        web("spotify-web", "Spotify", "🎵", "https://open.spotify.com", "#1db954", "music"),
        web("ytmusic", "YT Music", "🎧", "https://music.youtube.com", "#ff0000", "music"),
        web("tidal", "Tidal", "🌊", "https://listen.tidal.com", "#1a1a1a", "music"),
        web("deezer", "Deezer", "🎶", "https://www.deezer.com", "#a238ff", "music"),
        web("applemusic", "Apple Music", "🍎", "https://music.apple.com", "#fa2d48", "music"),
        web("soundcloud", "SoundCloud", "🔊", "https://soundcloud.com", "#ff5500", "music"),
        web("bandcamp", "Bandcamp", "🟦", "https://bandcamp.com", "#629aa9", "music"),
        web("qobuz", "Qobuz", "🎼", "https://www.qobuz.com", "#0070ef", "music"),
        // Cloud gaming
        web("gfn", "GeForce NOW", "☁️", "https://play.geforcenow.com", "#76b900", "games"),
        web("xcloud", "Xbox Cloud", "🟩", "https://www.xbox.com/play", "#107c10", "games"),
    ]);
    v
}

#[cfg(test)]
mod artwork_tests {
    use super::App;

    #[test]
    fn a_tile_without_a_category_is_classed_like_the_ui_does() {
        let tile = |id: &str, category: &str| super::app(id, id, "", "", category, vec![]);
        let catalog = || vec![tile("retroarch", "games"), tile("kodi", "video")];
        assert!(super::is_game_tile(&tile("x", "games"), || panic!("no lookup needed")));
        assert!(!super::is_game_tile(&tile("retroarch", "apps"), catalog), "an explicit category wins");
        assert!(super::is_game_tile(&tile("retroarch", ""), catalog));
        assert!(!super::is_game_tile(&tile("kodi", ""), catalog));
        assert!(super::is_game_tile(&tile("heroic", ""), catalog));
        assert!(!super::is_game_tile(&tile("my-app", ""), catalog));
    }

    #[test]
    fn entries_without_an_id_get_a_stable_unique_one() {
        let mut apps: Vec<App> = [
            ("", "Big Picture"), ("kodi", "Kodi"), ("", "Big  Picture!"), ("", "🎮"), ("", "Kodi"), ("  ", "Größe"),
        ]
        .into_iter()
        .map(|(id, name)| super::app(id, name, "", "", "", vec![]))
        .collect();
        super::normalize(&mut apps);
        let ids = |apps: &[App]| apps.iter().map(|a| a.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&apps), ["big-picture", "kodi", "big-picture-2", "app", "kodi-2", "größe"]);
        let before = ids(&apps);
        super::normalize(&mut apps);
        assert_eq!(ids(&apps), before, "a second load must not rename anything");
    }

    #[test]
    fn legacy_launchers_and_local_artwork_round_trip() {
        let legacy = r##"id = "lutris:5"
name = "Horizon Forbidden West"
icon = "game"
exec = ["lutris", "lutris:rungameid/5"]
accent = "#f5a524"
category = "games"
"##;
        let mut app: App = toml::from_str(legacy).unwrap();
        assert!(app.art_icon.is_none() && app.art_box.is_none() && app.art_hero.is_none());
        assert!(!toml::to_string(&app).unwrap().contains("art_"));
        app.art_icon = Some("/data/omnideck/art/icon.png".into());
        app.art_box = Some("/data/omnideck/art/box.jpg".into());
        app.art_hero = Some("/data/omnideck/art/hero.jpg".into());
        let restored: App = toml::from_str(&toml::to_string(&app).unwrap()).unwrap();
        assert_eq!(restored.exec, app.exec);
        assert_eq!(restored.art_icon, app.art_icon);
        assert_eq!(restored.art_box, app.art_box);
        assert_eq!(restored.art_hero, app.art_hero);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the last `--enable-features` counts: ours must not switch off what the user has on.
    #[test]
    fn one_page_plays_keeps_the_users_own_features() {
        let with = |file: &str, args: &[&str]| with_one_page_plays(file, &args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
        let app = "--app=https://a.b";
        assert_eq!(with("", &[app]).as_deref(), Some("--enable-features=AudioFocusEnforcement"));
        let file = "# mine\n--ozone-platform=x11\n#--enable-features=Off\n--enable-features=A,B<C\n";
        assert_eq!(with(file, &[app]).as_deref(), Some("--enable-features=A,B<C,AudioFocusEnforcement"));
        assert_eq!(with("--x --enable-features=\"A\" '--enable-features=B'", &[app]).as_deref(), Some("--enable-features=B,AudioFocusEnforcement"));
        assert_eq!(with(file, &["--enable-features=D"]).as_deref(), Some("--enable-features=D,AudioFocusEnforcement"), "the tile's list replaces the file's today");
        assert_eq!(with("--enable-features=A,AudioFocusEnforcement", &[app]), None);
        assert_eq!(with("", &["--", "https://a.b"]), None);
        assert_eq!(one_page_plays("/usr/bin/gamescope", &[]), None);
        assert_eq!(one_page_plays("firefox", &[]), None);
    }
}
