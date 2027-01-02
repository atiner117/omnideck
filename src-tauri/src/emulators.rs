// OmniDeck — emulator games in the Games rail: RetroArch, PCSX2, Dolphin, Cemu and Azahar.
//
// No game folder of our own to set up: each emulator already knows where its games are, so we
// read that from its config, native (`$XDG_CONFIG_HOME/<dir>`) and Flatpak
// (`~/.var/app/<id>/config/<dir>`, the same layout below it):
//   RetroArch  retroarch.cfg        rgui_browser_directory (the "start directory"), playlists/*.lpl
//   PCSX2      inis/PCSX2.ini       [GameList] Paths, RecursivePaths
//   Dolphin    Dolphin.ini          [General] ISOPath0…, RecursiveISOPaths
//   Cemu       settings.xml         <GamePaths><Entry>
//   Azahar     qt-config.ini        Paths\gamedirs\N\path, deep_scan
//
// A game is a file (Cemu: also an unpacked folder), known by its FILE NAME and not its path:
// `pcsx2:<file name>`. So a favorite survives when the library moves to another drive.
//
// The game folders are often on a network drive. Each is read on a thread with a deadline
// (`library::start_reading`), so one that is gone costs its own games and nothing else.
//
// RetroArch needs a core for each game. A playlist names it; a file from the start directory gets
// the first installed core that plays its type (`CORES`). Without one it is no tile: it would
// not start.
//
// Art is local: PCSX2's `covers/` (by the disc's serial or the file's name) and RetroArch's
// thumbnails. The rest goes the way of every other import without art, SteamGridDB by title.
use crate::library::{start_reading, tile_id, Game, GameSource, LaunchSpec, DRIVE_TIMEOUT};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

struct Emulator {
    source: GameSource,
    name: &'static str,
    flatpak: &'static str,
    /// Native program names, the first one that is installed is used.
    programs: &'static [&'static str],
    /// The config dir's name, under `~/.config` and the Flatpak's own.
    dir: &'static str,
}

const EMULATORS: [Emulator; 5] = [
    Emulator { source: GameSource::Retroarch, name: "RetroArch", flatpak: "org.libretro.RetroArch", programs: &["retroarch"], dir: "retroarch" },
    Emulator { source: GameSource::Pcsx2, name: "PCSX2", flatpak: "net.pcsx2.PCSX2", programs: &["pcsx2-qt", "pcsx2"], dir: "PCSX2" },
    Emulator { source: GameSource::Dolphin, name: "Dolphin", flatpak: "org.DolphinEmu.dolphin-emu", programs: &["dolphin-emu"], dir: "dolphin-emu" },
    Emulator { source: GameSource::Cemu, name: "Cemu", flatpak: "info.cemu.Cemu", programs: &["cemu", "Cemu"], dir: "Cemu" },
    Emulator { source: GameSource::Azahar, name: "Azahar", flatpak: "org.azahar_emu.Azahar", programs: &["azahar"], dir: "azahar-emu" },
];

/// RetroArch cores by file type, the best first.
const CORES: [(&[&str], &[&str]); 11] = [
    (&["gba"], &["mgba", "vbam", "gpsp"]),
    (&["gb", "gbc"], &["gambatte", "sameboy", "mgba"]),
    (&["nes", "fds"], &["mesen", "nestopia", "fceumm"]),
    (&["sfc", "smc", "snes"], &["snes9x", "bsnes"]),
    (&["nds"], &["melondsds", "melonds", "desmume"]),
    (&["n64", "z64", "v64"], &["mupen64plus_next", "parallel_n64"]),
    (&["md", "gen", "smd", "sms", "gg", "genesis", "megadrive"], &["genesis_plus_gx", "picodrive"]),
    (&["pce"], &["mednafen_pce", "mednafen_pce_fast"]),
    (&["psx", "ps1"], &["swanstation", "mednafen_psx_hw", "pcsx_rearmed", "mednafen_psx"]),
    (&["psp"], &["ppsspp"]),
    (&["dreamcast", "dc"], &["flycast"]),
];
/// Types that many consoles share. The folder (`psx/`, `gba/`) says which one it is.
const SHARED_TYPES: [&str; 7] = ["cue", "chd", "pbp", "m3u", "iso", "zip", "7z"];

struct Install {
    emulator: &'static Emulator,
    dir: PathBuf,
    /// What starts the emulator: `pcsx2-qt`, or `flatpak run <id>`.
    command: Vec<String>,
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute())
}

/// The emulators that are installed and have been set up, native first.
fn installs() -> Vec<Install> {
    let flatpaks = crate::apps::installed_flatpaks();
    let mut found = Vec::new();
    for emulator in &EMULATORS {
        let native = emulator.programs.iter().find(|p| crate::apps::has_bin(p));
        if let (Some(program), Some(config)) = (native, crate::config::config_base()) {
            found.push(Install { emulator, dir: config.join(emulator.dir), command: vec![program.to_string()] });
        }
        if let Some(home) = home().filter(|_| flatpaks.contains(emulator.flatpak)) {
            let dir = home.join(".var/app").join(emulator.flatpak).join("config").join(emulator.dir);
            found.push(Install { emulator, dir, command: vec!["flatpak".into(), "run".into(), emulator.flatpak.into()] });
        }
    }
    found.retain(|i| i.dir.is_dir());
    found
}

/// The folders with cover art that the asset protocol may serve.
pub fn art_roots() -> Vec<PathBuf> {
    let art = |i: Install| match i.emulator.source {
        GameSource::Pcsx2 => Some(i.dir.join("covers")),
        GameSource::Retroarch => Some(i.dir.join("thumbnails")),
        _ => None,
    };
    installs().into_iter().filter_map(art).filter(|d| d.is_dir()).collect()
}

/// A folder that an emulator looks for games in.
#[derive(Debug, PartialEq, Clone)]
struct Folder {
    path: PathBuf,
    recursive: bool,
}

/// `key = value` lines, in order, `"` around the value taken off. `section`: only the lines of it.
fn ini_lines<'a>(text: &'a str, section: Option<&'a str>) -> impl Iterator<Item = (&'a str, &'a str)> {
    let mut inside = section.is_none();
    text.lines().filter_map(move |line| {
        let line = line.trim();
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            inside = section.is_none_or(|s| s == name);
            return None;
        }
        let (key, value) = line.split_once('=').filter(|_| inside)?;
        Some((key.trim(), value.trim().trim_matches('"')))
    })
}

fn pcsx2_folders(ini: &str, dir: &Path) -> Vec<Folder> {
    let folder = |(key, value): (&str, &str)| {
        let recursive = match key {
            "Paths" => false,
            "RecursivePaths" => true,
            _ => return None,
        };
        // A relative one starts at the config dir; `join` leaves an absolute one alone.
        (!value.is_empty()).then(|| Folder { path: dir.join(value), recursive })
    };
    ini_lines(ini, Some("GameList")).filter_map(folder).collect()
}

fn dolphin_folders(ini: &str) -> Vec<Folder> {
    let general: Vec<_> = ini_lines(ini, Some("General")).collect();
    let recursive = general.iter().any(|(k, v)| *k == "RecursiveISOPaths" && v.eq_ignore_ascii_case("true"));
    let path = |k: &str| k.strip_prefix("ISOPath").is_some_and(|n| n.parse::<u32>().is_ok());
    general.iter().filter(|(k, _)| path(k)).map(|(_, v)| Folder { path: v.into(), recursive }).collect()
}

fn azahar_folders(ini: &str) -> Vec<Folder> {
    let lines: HashMap<_, _> = ini_lines(ini, None).collect();
    let mut folders: Vec<_> = lines
        .iter()
        .filter_map(|(k, v)| {
            let n = k.strip_prefix(r"Paths\gamedirs\")?.strip_suffix(r"\path")?;
            let recursive = lines.get(format!(r"Paths\gamedirs\{n}\deep_scan").as_str()) == Some(&"true");
            Some(Folder { path: v.into(), recursive })
        })
        .collect();
    folders.sort_by(|a, b| a.path.cmp(&b.path));
    folders // `INSTALLED` and `SYSTEM` are no folders: not absolute, dropped by the caller
}

fn cemu_folders(xml: &str) -> Vec<Folder> {
    let paths = xml.split_once("<GamePaths>").and_then(|(_, rest)| rest.split_once("</GamePaths>")).map_or("", |(p, _)| p);
    let entries = paths.split("<Entry>").skip(1).filter_map(|e| e.split_once("</Entry>"));
    entries.map(|(path, _)| Folder { path: unescape(path).into(), recursive: true }).collect()
}

fn unescape(xml: &str) -> String {
    xml.trim().replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

/// RetroArch writes `~` for the home folder and `default` for a path that is not set.
fn retroarch_path(cfg: &str, key: &str) -> Option<PathBuf> {
    let value = ini_lines(cfg, None).find(|(k, _)| *k == key)?.1;
    let path = match value.strip_prefix("~/") {
        Some(rest) => home()?.join(rest),
        None => value.into(),
    };
    path.is_absolute().then_some(path)
}

/// A game file before it becomes a `Game`.
#[derive(Debug, Clone, PartialEq)]
struct Found {
    path: PathBuf,
    /// What the id is made from: the file's name, or an unpacked Wii U game's folder.
    file: String,
    title: String,
    core: Option<PathBuf>,
    art: Option<PathBuf>,
}

impl Found {
    fn new(path: PathBuf) -> Option<Self> {
        let file = path.file_name()?.to_str()?.to_string();
        let title = path.file_stem()?.to_str()?.to_string();
        Some(Self { path, file, title, core: None, art: None })
    }
}

/// All files below `dir`, `depth` folders down. Names that start with a dot are left out.
fn files(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
    /// More is no game folder, but a whole drive.
    const MOST: usize = 50_000;
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        if out.len() >= MOST { return; }
        if entry.file_name().as_encoded_bytes().starts_with(b".") { continue; }
        let path = entry.path();
        // The entry knows its type without another question to a network drive, a link does not.
        let is_dir = entry.file_type().is_ok_and(|t| if t.is_symlink() { path.is_dir() } else { t.is_dir() });
        if !is_dir { out.push(path); } else if depth > 0 { files(&path, depth - 1, out); }
    }
}

fn extension(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase()
}

/// The games of one folder, or None if it is not there.
fn games_in(source: GameSource, folder: &Folder, cores: &[PathBuf]) -> Option<Vec<Found>> {
    if !folder.path.is_dir() { return None; }
    let mut all = Vec::new();
    files(&folder.path, if folder.recursive { 5 } else { 0 }, &mut all);
    all.sort();
    let found = |path: &PathBuf| Found::new(path.clone());
    Some(match source {
        GameSource::Pcsx2 => {
            // A folder can hold the BIOS too, also `.bin`: a disc has a `.cue` next to it.
            let disc = |p: &&PathBuf| match extension(p).as_str() {
                "iso" | "chd" | "cso" | "zso" => true,
                "bin" => all.binary_search(&p.with_extension("cue")).is_ok(),
                _ => false,
            };
            all.iter().filter(disc).filter_map(found).collect()
        }
        GameSource::Dolphin => {
            let types = ["iso", "gcm", "gcz", "ciso", "wbfs", "rvz", "wia"];
            all.iter().filter(|p| types.contains(&extension(p).as_str())).filter_map(found).collect()
        }
        GameSource::Azahar => {
            let types = ["3ds", "cci", "cxi", "3dsx", "zcci", "zcxi", "z3dsx"];
            all.iter().filter(|p| types.contains(&extension(p).as_str())).filter_map(found).collect()
        }
        GameSource::Cemu => all.iter().filter_map(|p| wii_u_game(p)).collect(),
        GameSource::Retroarch => {
            // The discs that a list of discs (`.m3u`) plays are not games of their own.
            let in_list: Vec<PathBuf> = all.iter().filter(|p| extension(p) == "m3u").flat_map(|p| discs(p)).collect();
            let game = |p: &PathBuf| {
                if in_list.contains(p) { return None; }
                let core = core_for(p, &folder.path, cores)?;
                Some(Found { core: Some(core), ..found(p)? })
            };
            all.iter().filter_map(game).collect()
        }
        _ => Vec::new(),
    })
}

fn discs(m3u: &Path) -> Vec<PathBuf> {
    let text = std::fs::read_to_string(m3u).unwrap_or_default();
    let dir = m3u.parent().unwrap_or(Path::new("/"));
    text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(|l| dir.join(l)).collect()
}

/// A packed game, or the program of an unpacked one: `<game>/code/<name>.rpx`, next to
/// `<game>/meta/meta.xml` with its title. An update or DLC looks the same, but for its number.
fn wii_u_game(path: &Path) -> Option<Found> {
    match extension(path).as_str() {
        "wua" | "wud" | "wux" | "wuhb" => Found::new(path.to_path_buf()),
        "rpx" => {
            let code = path.parent().filter(|d| d.file_name().is_some_and(|n| n == "code"))?;
            let game = code.parent()?;
            let meta = std::fs::read_to_string(game.join("meta/meta.xml")).unwrap_or_default();
            let tag = |name: &str| {
                let (_, rest) = meta.split_once(&format!("<{name} "))?;
                let text = rest.split_once('>')?.1.split_once('<')?.0;
                Some(unescape(text).split_whitespace().collect::<Vec<_>>().join(" ")).filter(|t| !t.is_empty())
            };
            if tag("title_id").is_some_and(|id| ["0005000e", "0005000c"].iter().any(|k| id.to_ascii_lowercase().starts_with(k))) {
                return None;
            }
            let file = game.file_name()?.to_str()?.to_string();
            let title = tag("longname_en").unwrap_or_else(|| file.clone());
            Some(Found { path: path.to_path_buf(), file, title, core: None, art: None })
        }
        _ => None,
    }
}

/// The core for `path`, which was found below the start directory `root`.
fn core_for(path: &Path, root: &Path, cores: &[PathBuf]) -> Option<PathBuf> {
    let named = |system: &str| {
        let wanted = CORES.iter().find(|(types, _)| types.contains(&system))?.1;
        wanted.iter().find_map(|core| cores.iter().find(|c| c.file_name().is_some_and(|f| f == format!("{core}_libretro.so").as_str())))
    };
    let kind = extension(path);
    if !SHARED_TYPES.contains(&kind.as_str()) {
        return named(&kind).cloned();
    }
    // The nearest folder that is named after a console, the start directory itself included.
    let folders = path.ancestors().skip(1).take_while(|d| d.starts_with(root));
    folders.filter_map(|d| d.file_name()?.to_str()).find_map(|name| named(&name.to_ascii_lowercase())).cloned()
}

fn cores_in(dir: &Path) -> Vec<PathBuf> {
    let mut all = Vec::new();
    files(dir, 0, &mut all);
    all.retain(|p| p.to_str().is_some_and(|p| p.ends_with("_libretro.so")));
    all
}

/// The games of RetroArch's own playlists. Its history and favorites are lists of the same games.
fn playlist_games(playlists: &Path, thumbnails: &Path, cores: &[PathBuf]) -> Vec<Found> {
    let mut lists = Vec::new();
    files(playlists, 0, &mut lists);
    lists.retain(|p| extension(p) == "lpl" && !p.file_name().is_some_and(|f| f.as_encoded_bytes().starts_with(b"content_")));
    lists.sort();
    let mut out = Vec::new();
    for list in lists {
        let Some(json) = std::fs::read_to_string(&list).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) else { continue };
        let text = |v: &serde_json::Value, key: &str| v.get(key).and_then(|s| s.as_str()).unwrap_or_default().to_string();
        let core = |v: &serde_json::Value, key: &str| {
            let path = text(v, key);
            let path = match path.strip_prefix("~/") {
                Some(rest) => home()?.join(rest),
                None => path.into(),
            };
            path.is_absolute().then_some(path) // `DETECT` and nothing at all are not
        };
        let boxes = list.file_stem().map(|name| thumbnails.join(name).join("Named_Boxarts"));
        for item in json.get("items").and_then(|i| i.as_array()).into_iter().flatten() {
            // `<archive>#<file in it>` is how RetroArch names a game in an archive.
            let path = PathBuf::from(text(item, "path"));
            let on_disk = PathBuf::from(text(item, "path").split_once('#').map_or(text(item, "path"), |(archive, _)| archive.into()));
            if !on_disk.is_absolute() || !on_disk.is_file() { continue; }
            let core = core(item, "core_path").or_else(|| core(&json, "default_core_path"));
            let Some(core) = core.or_else(|| core_for(&on_disk, on_disk.parent()?, cores)) else { continue };
            let Some(mut game) = Found::new(on_disk) else { continue };
            game.path = path;
            game.core = Some(core);
            let label = text(item, "label");
            if !label.is_empty() {
                let file: String = label.chars().map(|c| if "&*/:`<>?\\|\"".contains(c) { '_' } else { c }).collect();
                game.art = boxes.as_ref().map(|b| b.join(format!("{file}.png"))).filter(|p| p.is_file());
                game.title = label;
            }
            out.push(game);
        }
    }
    out
}

/// "Kingdom Hearts II - Final Mix [English Patch]" and "Zelda, The (USA) (Rev 1)" as a title:
/// without what collections add in brackets, except which disc it is.
fn clean_title(name: &str) -> String {
    let (mut title, mut disc, mut rest) = (String::new(), String::new(), name);
    while let Some(open) = rest.find(['(', '[']) {
        let close = if rest[open..].starts_with('(') { ')' } else { ']' };
        let Some(len) = rest[open..].find(close) else { break };
        title.push_str(&rest[..open]);
        let inside = &rest[open + 1..open + len];
        if inside.to_ascii_lowercase().starts_with("disc ") { disc = format!(" ({inside})"); }
        rest = &rest[open + len + 1..];
    }
    title.push_str(rest);
    let title = title.replace('_', " ").split_whitespace().collect::<Vec<_>>().join(" ");
    let title = ["The", "A", "An"].iter().find_map(|article| {
        // "Legend of Zelda, The - Twilight Princess"
        let (before, after) = title.split_once(&format!(", {article}"))?;
        (after.is_empty() || after.starts_with(" -")).then(|| format!("{article} {before}{after}"))
    }).unwrap_or(title);
    if title.is_empty() { name.to_string() } else { title + &disc }
}

fn arguments(source: GameSource, game: &Found) -> Vec<String> {
    let path = game.path.to_string_lossy().into_owned();
    let flags: Vec<String> = match source {
        GameSource::Retroarch => vec!["-f".into(), "-L".into(), game.core.as_ref().map(|c| c.to_string_lossy().into_owned()).unwrap_or_default()],
        GameSource::Pcsx2 => vec!["-batch".into(), "-fullscreen".into(), "--".into()],
        GameSource::Dolphin => vec!["-b".into(), "-C".into(), "Dolphin.Display.Fullscreen=True".into(), "-e".into()],
        GameSource::Cemu => vec!["-f".into(), "-g".into()],
        _ => vec!["-f".into()],
    };
    flags.into_iter().chain([path]).collect()
}

fn game_from(source: GameSource, command: &[String], found: &Found) -> Game {
    let path = found.path.to_string_lossy().into_owned();
    // The part of a launch id behind a `#` is a counter (launchId.ts), so an id has none.
    let source_id = found.file.replace('#', "%23");
    Game {
        id: tile_id(source, &source_id),
        source,
        source_id,
        launch: LaunchSpec::Command { argv: command.iter().cloned().chain(arguments(source, found)).collect(), marker: None },
        aliases: vec![path], // a hand-made tile that opens this file is this game
        appid: String::new(),
        name: clean_title(&found.title),
        installdir: found.path.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default(),
        library_path: String::new(),
        installed: true,
        is_tool: false,
        last_played: 0,
        art_box: found.art.as_ref().map(|p| p.to_string_lossy().into_owned()),
        art_header: None,
        art_hero: None,
        art_logo: None,
    }
}

/// The serial of a PS2 disc image (`SLUS-20370`), which PCSX2 files its covers under. It is in the
/// name of the program that the disc's `SYSTEM.CNF` starts: `BOOT2 = cdrom0:\SLUS_203.70;1`.
fn read_serial(iso: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    const SECTOR: u64 = 2048;
    let mut file = std::fs::File::open(iso).ok()?;
    let mut read = |sector: u32, len: usize| {
        let mut bytes = Vec::new();
        file.seek(SeekFrom::Start(u64::from(sector) * SECTOR)).ok()?;
        (&mut file).take(len as u64).read_to_end(&mut bytes).ok()?;
        Some(bytes)
    };
    let number = |b: &[u8], at: usize| Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?));
    let volume = read(16, SECTOR as usize)?;
    if volume.get(1..6)? != b"CD001" { return None; }
    let root = volume.get(156..190)?;
    let folder = read(number(root, 2)?, (number(root, 10)? as usize).min(64 * 1024))?;
    let mut at = 0;
    while at < folder.len() {
        let len = folder[at] as usize;
        if len == 0 {
            at = (at / SECTOR as usize + 1) * SECTOR as usize; // no entry crosses a sector
            continue;
        }
        let entry = folder.get(at..at + len)?;
        let name = entry.get(33..33 + *entry.get(32)? as usize)?;
        if name.eq_ignore_ascii_case(b"SYSTEM.CNF;1") {
            let text = read(number(entry, 2)?, (number(entry, 10)? as usize).min(4096))?;
            return serial_in(&String::from_utf8_lossy(&text));
        }
        at += len;
    }
    None
}

fn serial_in(system_cnf: &str) -> Option<String> {
    let program = ini_lines(system_cnf, None).find(|(k, _)| k.eq_ignore_ascii_case("BOOT2"))?.1;
    let name = program.rsplit(['\\', ':', '/']).next()?.split(';').next()?;
    let serial: String = name.trim().to_ascii_uppercase().replace('.', "").replace('_', "-");
    let (letters, digits) = serial.split_once('-')?;
    let good = letters.len() == 4 && letters.bytes().all(|b| b.is_ascii_uppercase()) && digits.len() == 5 && digits.bytes().all(|b| b.is_ascii_digit());
    good.then_some(serial)
}

/// PCSX2's cover of a game: by serial, by title or by file name, as PCSX2 itself looks for it.
fn pcsx2_cover(covers: &Path, iso: &Path) -> Option<PathBuf> {
    /// Every scan asks for every disc, and the discs can be on a slow drive.
    static SERIALS: Mutex<Option<HashMap<PathBuf, Option<String>>>> = Mutex::new(None);
    let picture = |name: &str| ["jpg", "jpeg", "png", "webp"].iter().map(|e| covers.join(format!("{name}.{e}"))).find(|p| p.is_file());
    if !covers.is_dir() { return None; }
    if let Some(art) = iso.file_stem().and_then(|s| s.to_str()).and_then(picture) { return Some(art); }
    if extension(iso) != "iso" { return None; }
    let known = crate::sync::lock_or_recover(&SERIALS, "emulators.SERIALS").get_or_insert_default().get(iso).cloned();
    let serial = known.unwrap_or_else(|| {
        let serial = read_serial(iso);
        crate::sync::lock_or_recover(&SERIALS, "emulators.SERIALS").get_or_insert_default().insert(iso.into(), serial.clone());
        serial
    });
    picture(&serial?)
}

/// The folders in the config of one emulator. Relative ones are not folders (see `azahar_folders`).
fn folders_of(install: &Install) -> Vec<Folder> {
    let read = |file: &str| std::fs::read_to_string(install.dir.join(file)).unwrap_or_default();
    let mut folders = match install.emulator.source {
        GameSource::Pcsx2 => pcsx2_folders(&read("inis/PCSX2.ini"), &install.dir),
        GameSource::Dolphin => dolphin_folders(&read("Dolphin.ini")),
        GameSource::Cemu => cemu_folders(&read("settings.xml")),
        GameSource::Azahar => azahar_folders(&read("qt-config.ini")),
        GameSource::Retroarch => retroarch_path(&read("retroarch.cfg"), "rgui_browser_directory")
            .map(|path| Folder { path, recursive: true }).into_iter().collect(),
        _ => Vec::new(),
    };
    folders.retain(|f| f.path.is_absolute() && f.path.parent().is_some()); // never all of `/`
    let mut seen = Vec::new();
    folders.retain(|f| !seen.contains(&f.path) && { seen.push(f.path.clone()); true });
    folders
}

#[derive(Default)]
pub struct Scan {
    pub games: Vec<Game>,
    pub errors: Vec<String>,
}

/// The games of every emulator whose launcher id is not in `launcher_only`.
pub fn scan(launcher_only: &[String]) -> Scan {
    let mut installs = installs();
    installs.retain(|i| !launcher_only.iter().any(|l| l == i.emulator.source.launcher()));
    scan_installs(installs)
}

fn scan_installs(installs: Vec<Install>) -> Scan {
    // One at a time: a folder that is still being read when the next scan starts counts as hanging.
    static SCANNING: Mutex<()> = Mutex::new(());
    let _one = crate::sync::lock_or_recover(&SCANNING, "emulators.SCANNING");
    // All folders side by side, so drives that are waking up are waited for once.
    let mut reads = Vec::new();
    for install in &installs {
        let source = install.emulator.source;
        let mut cores = Vec::new();
        if source == GameSource::Retroarch {
            let cfg = std::fs::read_to_string(install.dir.join("retroarch.cfg")).unwrap_or_default();
            let dir = |key: &str, default: &str| retroarch_path(&cfg, key).unwrap_or_else(|| install.dir.join(default));
            cores = cores_in(&dir("libretro_directory", "cores"));
            let (lists, pictures, have) = (dir("playlist_directory", "playlists"), dir("thumbnails_directory", "thumbnails"), cores.clone());
            let key = format!("{}:{}", source.as_str(), lists.display());
            let found = start_reading(&key, move || Some(playlist_games(&lists, &pictures, &have)));
            reads.push((install, "its playlists".to_string(), false, found));
        }
        let covers = install.dir.join("covers");
        for folder in folders_of(install) {
            let shown = folder.path.display().to_string();
            // What the file dialog of a Flatpak gave it. Many of these are old and gone for good.
            let lent = shown.starts_with("/run/user/");
            let (cores, covers) = (cores.clone(), covers.clone());
            let found = start_reading(&format!("{}:{shown}", source.as_str()), move || {
                let mut games = games_in(source, &folder, &cores)?;
                if source == GameSource::Pcsx2 {
                    games.iter_mut().for_each(|g| g.art = pcsx2_cover(&covers, &g.path));
                }
                Some(games)
            });
            reads.push((install, shown, lent, found));
        }
    }
    let deadline = Instant::now() + DRIVE_TIMEOUT;
    let mut scan = Scan::default();
    for (install, folder, lent, found) in reads {
        let left = deadline.saturating_duration_since(Instant::now());
        match found.and_then(|f| f.recv_timeout(left).ok()) {
            Some(Some(games)) => {
                let source = install.emulator.source;
                for game in games.iter().map(|g| (game_from(source, &install.command, g), g)) {
                    if !scan.games.iter().any(|g| g.id == game.0.id) { scan.games.push(game.0); }
                }
            }
            Some(None) if lent => {}
            Some(None) => scan.errors.push(format!("{}: {folder} is not there (not mounted?)", install.emulator.name)),
            None => {
                tracing::warn!("emulators: {folder} does not answer, its games are left out");
                scan.errors.push(format!("{}: {folder} does not answer, its games are left out", install.emulator.name));
            }
        }
    }
    tell_apart(&mut scan.games);
    scan
}

/// Two versions of a game have one title without what was in the brackets. Then that stays.
fn tell_apart(games: &mut [Game]) {
    let mut count: HashMap<(GameSource, String), u32> = HashMap::new();
    for g in games.iter() { *count.entry((g.source, g.name.to_lowercase())).or_default() += 1; }
    for g in games.iter_mut().filter(|g| count[&(g.source, g.name.to_lowercase())] > 1) {
        let file = g.source_id.replace("%23", "#");
        g.name = Path::new(&file).file_stem().and_then(|s| s.to_str()).unwrap_or(&file).to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emulator(source: GameSource) -> &'static Emulator {
        EMULATORS.iter().find(|e| e.source == source).unwrap()
    }

    /// A folder of its own for each test, gone at the end.
    struct Temp(PathBuf);
    impl Temp {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("omnideck-emulators-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        fn file(&self, path: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            path
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    fn names(games: &[Found]) -> Vec<&str> { games.iter().map(|g| g.file.as_str()).collect() }

    #[test]
    fn game_folders_come_from_each_emulators_own_config() {
        let folder = |path: &str, recursive| Folder { path: path.into(), recursive };
        let pcsx2 = "[UI]\nPaths = /not/this\n[GameList]\nRecursivePaths = /nas/ps2\nPaths = /one\nRecursivePaths = games\nRecursivePaths = \n[Other]\nPaths = /nor/this\n";
        assert_eq!(pcsx2_folders(pcsx2, Path::new("/cfg")), [folder("/nas/ps2", true), folder("/one", false), folder("/cfg/games", true)]);
        let dolphin = "[General]\nISOPaths = 2\nISOPath0 = /nas/gc\nISOPath1 = /nas/wii\n[Display]\nFullscreen = True\n";
        assert_eq!(dolphin_folders(dolphin), [folder("/nas/gc", false), folder("/nas/wii", false)]);
        assert_eq!(dolphin_folders("[General]\nRecursiveISOPaths = True\nISOPath0 = /g\n"), [folder("/g", true)]);
        let azahar = "[UI]\nPaths\\gamedirs\\1\\deep_scan=false\nPaths\\gamedirs\\1\\path=INSTALLED\nPaths\\gamedirs\\3\\deep_scan\\default=false\nPaths\\gamedirs\\3\\deep_scan=true\nPaths\\gamedirs\\3\\path=/nas/3ds\n";
        assert_eq!(azahar_folders(azahar), [folder("/nas/3ds", true), folder("INSTALLED", false)]);
        let cemu = "<content>\n<GamePaths><Entry>/nas/wiiu</Entry><Entry>/a &amp; b</Entry></GamePaths><Entry>/no</Entry></content>";
        assert_eq!(cemu_folders(cemu), [folder("/nas/wiiu", true), folder("/a & b", true)]);
        assert!(cemu_folders("<GamePaths/>").is_empty());
        let retroarch = "rgui_browser_directory = \"/nas/roms\"\nlibretro_directory = \"default\"\n";
        assert_eq!(retroarch_path(retroarch, "rgui_browser_directory"), Some("/nas/roms".into()));
        assert_eq!(retroarch_path(retroarch, "libretro_directory"), None, "not set");
    }

    #[test]
    fn a_ps2_folder_lists_discs_and_not_the_bios() {
        let t = Temp::new("ps2");
        for f in ["God of War.iso", "bios/scph39001.bin", "bios/rom1.bin", "Shark/Shark.bin", "Shark/Shark.cue", "Ico.CHD", "cheats.pnach", ".hidden.iso"] {
            t.file(f, "");
        }
        let all = games_in(GameSource::Pcsx2, &Folder { path: t.0.clone(), recursive: true }, &[]).unwrap();
        assert_eq!(names(&all), ["God of War.iso", "Ico.CHD", "Shark.bin"]);
        let top = games_in(GameSource::Pcsx2, &Folder { path: t.0.clone(), recursive: false }, &[]).unwrap();
        assert_eq!(names(&top), ["God of War.iso", "Ico.CHD"]);
        assert!(games_in(GameSource::Pcsx2, &Folder { path: t.0.join("gone"), recursive: true }, &[]).is_none());
    }

    #[test]
    fn retroarch_games_get_an_installed_core_or_are_left_out() {
        let t = Temp::new("retroarch");
        for f in ["roms/gba/Emerald.gba", "roms/nds/Black.nds", "roms/snes/Metroid.sfc", "roms/psx/FF7.m3u", "roms/psx/FF7 (Disc 1).cue",
                  "roms/psx/FF7 (Disc 1).bin", "roms/gba/Zipped.zip", "roms/Loose.zip", "roms/gba/notes.txt", "cores/mgba_libretro.so",
                  "cores/melonds_libretro.so", "cores/swanstation_libretro.so", "cores/readme.txt"] {
            t.file(f, if f.ends_with("m3u") { "FF7 (Disc 1).cue\n" } else { "" });
        }
        let cores = cores_in(&t.0.join("cores"));
        assert_eq!(cores.len(), 3);
        let games = games_in(GameSource::Retroarch, &Folder { path: t.0.join("roms"), recursive: true }, &cores).unwrap();
        let with_core: Vec<_> = games.iter().map(|g| (g.file.as_str(), g.core.as_ref().unwrap().file_name().unwrap().to_str().unwrap())).collect();
        assert_eq!(with_core, [
            ("Emerald.gba", "mgba_libretro.so"),
            ("Zipped.zip", "mgba_libretro.so"),        // the folder says what it is
            ("Black.nds", "melonds_libretro.so"),      // the second choice, the first is not installed
            ("FF7.m3u", "swanstation_libretro.so"),    // and not its discs
        ]); // no SNES core here; nothing says what Loose.zip is
    }

    #[test]
    fn playlists_name_the_game_its_core_and_its_art() {
        let t = Temp::new("playlists");
        let rom = t.file("roms/x1.gba", "");
        let zip = t.file("roms/pack.zip", "");
        let list = serde_json::json!({ "default_core_path": "/c/gpsp_libretro.so", "items": [
            { "path": rom, "label": "Advance: Wars", "core_path": "DETECT" },
            { "path": format!("{}#inner.gba", zip.display()), "label": "", "core_path": "/c/mgba_libretro.so" },
            { "path": "/gone/away.gba", "label": "Gone", "core_path": "DETECT" },
        ]});
        t.file("playlists/GBA.lpl", list.to_string());
        t.file("playlists/content_history.lpl", list.to_string());
        t.file("playlists/broken.lpl", "{");
        let art = t.file("thumbnails/GBA/Named_Boxarts/Advance_ Wars.png", "");
        let games = playlist_games(&t.0.join("playlists"), &t.0.join("thumbnails"), &[]);
        assert_eq!(games.len(), 2);
        assert_eq!((games[0].title.as_str(), games[0].core.as_deref(), games[0].art.as_ref()), ("Advance: Wars", Some(Path::new("/c/gpsp_libretro.so")), Some(&art)));
        assert_eq!((games[1].file.as_str(), games[1].core.as_deref()), ("pack.zip", Some(Path::new("/c/mgba_libretro.so"))));
        assert!(games[1].path.to_str().unwrap().ends_with("pack.zip#inner.gba"));
    }

    #[test]
    fn unpacked_wii_u_games_are_listed_by_their_title_without_updates() {
        let t = Temp::new("wiiu");
        let meta = |id: &str| format!("<menu><title_id type=\"hexBinary\" length=\"8\">{id}</title_id><longname_en type=\"string\" length=\"512\">SUPER MARIO\n3D WORLD</longname_en></menu>");
        t.file("Mario [ARDE01]/code/Kinopio.rpx", "");
        t.file("Mario [ARDE01]/meta/meta.xml", meta("0005000010145C00"));
        t.file("Mario [ARDE01] update/code/Kinopio.rpx", "");
        t.file("Mario [ARDE01] update/meta/meta.xml", meta("0005000E10145C00"));
        t.file("Yoshi.wua", "");
        t.file("stray.rpx", "");
        let games = games_in(GameSource::Cemu, &Folder { path: t.0.clone(), recursive: true }, &[]).unwrap();
        assert_eq!(names(&games), ["Mario [ARDE01]", "Yoshi.wua"]);
        assert_eq!(games[0].title, "SUPER MARIO 3D WORLD");
        assert!(games[0].path.ends_with("code/Kinopio.rpx"));
    }

    #[test]
    fn titles_lose_what_collections_add() {
        for (file, title) in [
            ("Kingdom Hearts II - Final Mix [English Patch]", "Kingdom Hearts II - Final Mix"),
            ("Pokemon - Leaf Green Version (U) (V1.1)", "Pokemon - Leaf Green Version"),
            ("Legend of Zelda, The - Twilight Princess (USA)", "The Legend of Zelda - Twilight Princess"),
            ("Final Fantasy VII (USA) (Disc 2)", "Final Fantasy VII (Disc 2)"),
            ("Metal_Gear_Solid", "Metal Gear Solid"),
            ("(Proto)", "(Proto)"),
            ("Half (open", "Half (open"),
            ("Pokémon – Édition (É)", "Pokémon – Édition"),
        ] {
            assert_eq!(clean_title(file), title, "{file}");
        }
    }

    #[test]
    fn a_game_is_started_without_a_shell_and_known_by_its_file_name() {
        let flatpak = ["flatpak".to_string(), "run".into(), "net.pcsx2.PCSX2".into()];
        let found = Found::new("/nas/ps2/Ratchet #2; rm -rf (USA).iso".into()).unwrap();
        let game = game_from(GameSource::Pcsx2, &flatpak, &found);
        assert_eq!(game.id, "pcsx2:Ratchet %232; rm -rf (USA).iso");
        assert_eq!(game.name, "Ratchet #2; rm -rf");
        let LaunchSpec::Command { argv, .. } = &game.launch else { panic!() };
        assert_eq!(argv[..], ["flatpak", "run", "net.pcsx2.PCSX2", "-batch", "-fullscreen", "--", "/nas/ps2/Ratchet #2; rm -rf (USA).iso"]);
        let moved = game_from(GameSource::Pcsx2, &flatpak, &Found::new("/other/Ratchet #2; rm -rf (USA).iso".into()).unwrap());
        assert_eq!(moved.id, game.id, "a favorite stays one when the library moves");
        let rom = Found { core: Some("/c/mgba_libretro.so".into()), ..Found::new("/r/a.gba".into()).unwrap() };
        assert_eq!(arguments(GameSource::Retroarch, &rom), ["-f", "-L", "/c/mgba_libretro.so", "/r/a.gba"]);
    }

    /// The smallest disc image that has what `read_serial` reads.
    fn disc(boot: &str) -> Vec<u8> {
        let mut iso = vec![0u8; 2048 * 20];
        let entry = |sector: u32, len: u32, name: &[u8]| {
            let mut e = vec![0u8; 33 + name.len() + (name.len() + 1) % 2];
            e[0] = e.len() as u8;
            e[2..6].copy_from_slice(&sector.to_le_bytes());
            e[10..14].copy_from_slice(&len.to_le_bytes());
            e[32] = name.len() as u8;
            e[33..33 + name.len()].copy_from_slice(name);
            e
        };
        let volume = 16 * 2048;
        iso[volume..volume + 6].copy_from_slice(b"\x01CD001");
        let root = entry(18, 2048, b"\0");
        iso[volume + 156..volume + 156 + root.len()].copy_from_slice(&root);
        let list = [root, entry(30, 9, b"IOPRP.IMG;1"), entry(19, boot.len() as u32, b"SYSTEM.CNF;1")].concat();
        iso[18 * 2048..18 * 2048 + list.len()].copy_from_slice(&list);
        iso[19 * 2048..19 * 2048 + boot.len()].copy_from_slice(boot.as_bytes());
        iso
    }

    #[test]
    fn covers_are_found_by_the_discs_serial_or_the_file_name() {
        let t = Temp::new("covers");
        let iso = t.file("games/Kingdom Hearts.iso", disc("BOOT2 = cdrom0:\\SLUS_203.70;1\r\nVER = 1.00\r\n"));
        assert_eq!(read_serial(&iso).as_deref(), Some("SLUS-20370"));
        assert_eq!(pcsx2_cover(&t.0.join("covers"), &iso), None, "no covers folder");
        let cover = t.file("covers/SLUS-20370.jpg", "");
        assert_eq!(pcsx2_cover(&t.0.join("covers"), &iso), Some(cover));
        let own = t.file("covers/Kingdom Hearts.png", "");
        assert_eq!(pcsx2_cover(&t.0.join("covers"), &iso), Some(own), "one with the file's name was put there by hand");
        for (name, bytes) in [("empty", vec![]), ("text", b"no disc".to_vec()), ("ps1", disc("BOOT = cdrom:\\SLUS_000.01;1")), ("path", disc("BOOT2 = cdrom0:\\..\\..\\X;1"))] {
            assert_eq!(read_serial(&t.file(&format!("games/{name}.iso"), bytes)), None, "{name}");
        }
    }

    #[test]
    fn a_whole_scan_keeps_going_past_a_missing_folder_and_tells_versions_apart() {
        let t = Temp::new("scan");
        for f in ["ps2/Ico (USA).iso", "ps2/Ico (Japan).iso", "ps2/Okami (USA).iso"] { t.file(f, ""); }
        t.file("PCSX2/inis/PCSX2.ini", format!("[GameList]\nRecursivePaths = {0}/ps2\nRecursivePaths = {0}/gone\nRecursivePaths = /run/user/1/doc/x/gone\n", t.0.display()));
        let install = Install { emulator: emulator(GameSource::Pcsx2), dir: t.0.join("PCSX2"), command: vec!["pcsx2-qt".into()] };
        let scan = scan_installs(vec![install]);
        let mut names: Vec<_> = scan.games.iter().map(|g| g.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["Ico (Japan)", "Ico (USA)", "Okami"]);
        assert_eq!(scan.errors.len(), 1, "a folder from the Flatpak file dialog that is gone is no news: {:?}", scan.errors);
        assert!(scan.errors[0].contains("/gone is not there"));
    }
}
