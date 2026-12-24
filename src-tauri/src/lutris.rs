// OmniDeck — Lutris games in the Games rail.
//
// Lutris keeps its library in SQLite (`pga.db`, table `games`). It is locked while Lutris
// runs, so the scan copies it to a private temp file first (O_EXCL, 0600) and opens the COPY
// read-only; Lutris's own file is never opened by SQLite. One row per installed game becomes a
// `Game` with:
//   - id `lutris:<games.id>` — the numeric id `lutris lutris:rungameid/<id>` takes, and the id
//     the hand-made `lutris:<N>` launcher tiles already use (see `library::dedupe_against_apps`).
//     `games.id` is a row number private to each pga.db, so Flatpak games are
//     `lutris:flatpak-<id>`: row 5 there is not the native install's row 5;
//   - art from Lutris's own cache: `coverart/<slug>.jpg` (2:3 box) and `banners/<slug>.jpg`;
//   - a launch argv of `lutris lutris:rungameid/<id>` (or the Flatpak equivalent) plus an env
//     marker (`GAME_NAME` + `LUTRIS_GAME_UUID`, which Lutris stamps on the game's processes)
//     so the watchdog can follow the game if Lutris hands it to an already-running instance.
// Skipped: uninstalled rows, games in Lutris's own `.hidden` category, and Steam-runner/
// Steam-service rows (the Steam importer already lists those games, with better art).
//
// Locations: native `$XDG_DATA_HOME/lutris` (Lutris ≥ 0.5.12 keeps art there too), the older
// `~/.cache/lutris/{coverart,banners}`, and Flatpak `~/.var/app/net.lutris.Lutris/{data,cache}/lutris`.
use crate::library::{tile_id, Game, GameSource, LaunchSpec};
use crate::watchdog::GameMarker;
use std::path::{Path, PathBuf};

const FLATPAK_ID: &str = "net.lutris.Lutris";

/// One discovered Lutris install: where its DB lives, which art dirs belong to it, and how
/// to start it.
#[derive(Clone, Debug)]
struct Install {
    db: PathBuf,
    art_dirs: Vec<PathBuf>, // dirs that may hold coverart/ and banners/
    flatpak: bool,
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute())
}

fn xdg(var: &str, fallback: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home().map(|h| h.join(fallback)))
}

/// Candidate installs, native first. Only ones whose `pga.db` exists are returned.
fn installs() -> Vec<Install> {
    let mut v = Vec::new();
    if let Some(data) = xdg("XDG_DATA_HOME", ".local/share").map(|d| d.join("lutris")) {
        let mut art_dirs = vec![data.clone()];
        if let Some(cache) = xdg("XDG_CACHE_HOME", ".cache") {
            art_dirs.push(cache.join("lutris"));
        }
        v.push(Install { db: data.join("pga.db"), art_dirs, flatpak: false });
    }
    if let Some(h) = home() {
        let base = h.join(".var/app").join(FLATPAK_ID);
        v.push(Install {
            db: base.join("data/lutris/pga.db"),
            art_dirs: vec![base.join("data/lutris"), base.join("cache/lutris")],
            flatpak: true,
        });
    }
    v.retain(|i| i.db.is_file());
    v
}

/// Directories the `omnideck://` asset protocol may serve Lutris art from: each install's
/// `coverart/` and `banners/` that exist. Deliberately those two leaf dirs, not the Lutris
/// data dir (which also holds pga.db and per-game configs).
pub fn art_roots() -> Vec<PathBuf> {
    installs()
        .iter()
        .flat_map(|i| i.art_dirs.iter())
        .flat_map(|d| [d.join("coverart"), d.join("banners")])
        .filter(|d| d.is_dir())
        .collect()
}

/// A row of `games` we care about. Columns are read by name and optional where Lutris added
/// them late, so an older pga.db still scans.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Row {
    pub id: i64,
    pub name: String,
    pub slug: String,
    pub runner: String,
    pub service: String,
    pub directory: String,
    pub lastplayed: i64,
}

/// Read installed, non-hidden rows from an OPEN (already copied) database.
pub(crate) fn read_rows(conn: &rusqlite::Connection) -> rusqlite::Result<Vec<Row>> {
    // Lutris's own "hide" is membership in the `.hidden` category. Old DBs may lack the
    // category tables entirely — that just means nothing is hidden.
    let mut hidden = std::collections::HashSet::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT gc.game_id FROM games_categories gc \
         JOIN categories c ON c.id = gc.category_id WHERE c.name = '.hidden'",
    ) {
        let ids = stmt.query_map([], |r| r.get::<_, i64>(0))?;
        hidden.extend(ids.flatten());
    }
    let mut stmt = conn.prepare("SELECT * FROM games WHERE installed = 1")?;
    let rows = stmt.query_map([], |r| {
        let text = |col: &str| r.get::<_, Option<String>>(col).ok().flatten().unwrap_or_default();
        Ok(Row {
            id: r.get("id")?,
            name: text("name"),
            slug: text("slug"),
            runner: text("runner"),
            service: text("service"),
            directory: text("directory"),
            lastplayed: r.get::<_, Option<i64>>("lastplayed").ok().flatten().unwrap_or(0),
        })
    })?;
    Ok(rows
        .flatten()
        .filter(|row| !hidden.contains(&row.id))
        .filter(|row| !row.name.trim().is_empty())
        // Steam games run through Lutris are already in the rail from the Steam importer.
        .filter(|row| row.runner != "steam" && row.service != "steam")
        .collect())
}

/// Copy `src` (and a `-wal` sibling if Lutris left one) into a fresh private temp file.
/// `create_new` refuses to follow a planted symlink or reuse an existing file in the shared
/// temp dir; 0600 keeps the copy private. The caller deletes it.
fn private_copy(src: &Path) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dst = std::env::temp_dir().join(format!("omnideck-lutris-{}-{stamp}.db", std::process::id()));
    let copy = |from: &Path, to: &Path| -> std::io::Result<()> {
        let mut out = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(to)?;
        std::io::copy(&mut std::fs::File::open(from)?, &mut out).map(|_| ())
    };
    copy(src, &dst)?;
    let wal = PathBuf::from(format!("{}-wal", src.display()));
    if wal.is_file() {
        let _ = copy(&wal, Path::new(&format!("{}-wal", dst.display())));
    }
    Ok(dst)
}

fn remove_copy(dst: &Path) {
    let _ = std::fs::remove_file(dst);
    for ext in ["-wal", "-shm", "-journal"] {
        let _ = std::fs::remove_file(format!("{}{ext}", dst.display()));
    }
}

/// Rows from `db`, read through a private copy.
fn rows_from(db: &Path) -> Result<Vec<Row>, String> {
    let copy = private_copy(db).map_err(|e| format!("lutris: copy {}: {e}", db.display()))?;
    let result = rusqlite::Connection::open_with_flags(
        &copy,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .and_then(|conn| read_rows(&conn))
    .map_err(|e| format!("lutris: read {}: {e}", db.display()));
    remove_copy(&copy);
    result
}

/// First existing `<dir>/<kind>/<slug>.{jpg,png}` across the install's art dirs.
fn find_art(art_dirs: &[PathBuf], kind: &str, slug: &str) -> Option<String> {
    // A slug is Lutris's own [a-z0-9-] identifier; refuse anything that could step out of
    // the art dir (a hand-edited DB is still somebody else's data).
    if slug.is_empty() || slug.contains('/') || slug.starts_with('.') {
        return None;
    }
    art_dirs.iter().find_map(|d| {
        ["jpg", "png"].iter().find_map(|ext| {
            let p = d.join(kind).join(format!("{slug}.{ext}"));
            p.is_file().then(|| p.to_string_lossy().into_owned())
        })
    })
}

/// Build the `Game` for one row of one install.
pub(crate) fn game_from_row(row: &Row, art_dirs: &[PathBuf], flatpak: bool) -> Game {
    let source_id = if flatpak { format!("flatpak-{}", row.id) } else { row.id.to_string() };
    let uri = format!("lutris:rungameid/{}", row.id);
    let argv = if flatpak {
        vec!["flatpak".into(), "run".into(), FLATPAK_ID.into(), uri.clone()]
    } else {
        vec!["lutris".into(), uri.clone()]
    };
    Game {
        id: tile_id(GameSource::Lutris, &source_id),
        source: GameSource::Lutris,
        launch: LaunchSpec::Command {
            argv,
            marker: Some(GameMarker::new(&["lutris"], vec![
                ("LUTRIS_GAME_UUID".into(), None),
                ("GAME_NAME".into(), Some(row.name.clone())),
            ])),
        },
        aliases: vec![uri, format!("lutris:rungame/{}", row.slug)],
        source_id,
        appid: String::new(),
        name: row.name.clone(),
        installdir: row.directory.clone(),
        library_path: String::new(),
        installed: true,
        is_tool: false,
        last_played: u64::try_from(row.lastplayed).unwrap_or(0),
        art_box: find_art(art_dirs, "coverart", &row.slug),
        art_header: find_art(art_dirs, "banners", &row.slug),
        art_hero: None,
        art_logo: None,
    }
}

pub struct Scan {
    pub games: Vec<Game>,
    pub errors: Vec<String>,
}

/// All installed Lutris games across native and Flatpak installs.
pub fn scan() -> Scan {
    let mut errors = Vec::new();
    let mut found = Vec::new();
    for inst in installs() {
        match rows_from(&inst.db) {
            Ok(rows) => found.push((inst, rows)),
            Err(e) => errors.push(e),
        }
    }
    Scan { games: merge(&found), errors }
}

/// Games of every install. One imported into both Lutrises (same slug, same directory) is
/// listed once, from the native install, which comes first. Row ids say nothing across databases.
fn merge(found: &[(Install, Vec<Row>)]) -> Vec<Game> {
    let mut games = Vec::new();
    let mut native = std::collections::HashSet::new();
    for (inst, rows) in found {
        for row in rows {
            let key = (row.slug.as_str(), row.directory.as_str());
            if !inst.flatpak {
                native.insert(key);
            } else if !row.directory.is_empty() && native.contains(&key) {
                continue;
            }
            games.push(game_from_row(row, &inst.art_dirs, inst.flatpak));
        }
    }
    games
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fixture is a real Lutris 0.5.23 `pga.db` schema (from the couch box) with
    /// personal paths replaced. See tests/fixtures/lutris/README.md.
    fn fixture_db() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lutris/pga.db")
    }

    #[test]
    fn reads_installed_visible_non_steam_rows_through_a_copy() {
        let rows = rows_from(&fixture_db()).expect("fixture reads");
        let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
        assert!(names.contains(&"Horizon Forbidden West"));
        assert!(names.contains(&"Call of Duty: World at War"), "linux-runner rows are games too");
        assert!(!names.contains(&"Uninstalled Game"), "installed = 0 is skipped");
        assert!(!names.contains(&"Hidden Game"), "Lutris's .hidden category is respected");
        assert!(!names.contains(&"Steam Runner Game"), "steam-runner rows are left to the Steam importer");
        assert!(!names.contains(&"Steam Service Game"), "steam-service rows are left to the Steam importer");
        // The copy is cleaned up: nothing of ours is left in the temp dir for this pid.
        let leftover = std::fs::read_dir(std::env::temp_dir())
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().starts_with(&format!("omnideck-lutris-{}-", std::process::id())));
        assert!(!leftover, "temp copy of pga.db must be removed");
    }

    #[test]
    fn game_ids_launch_argv_and_aliases() {
        let row = Row {
            id: 5,
            name: "Horizon Forbidden West".into(),
            slug: "horizon-forbidden-west".into(),
            runner: "wine".into(),
            service: String::new(),
            directory: "/games/hfw".into(),
            lastplayed: 1_790_986_862,
        };
        let g = game_from_row(&row, &[], false);
        assert_eq!(g.id, "lutris:5");
        assert_eq!((g.source, g.source_id.as_str()), (GameSource::Lutris, "5"));
        assert_eq!(g.last_played, 1_790_986_862);
        let LaunchSpec::Command { argv, marker } = &g.launch else { panic!("command launch") };
        assert_eq!(argv, &["lutris", "lutris:rungameid/5"]);
        assert!(marker.is_some());
        assert!(g.aliases.contains(&"lutris:rungameid/5".to_string()));
        assert!(g.aliases.contains(&"lutris:rungame/horizon-forbidden-west".to_string()));

        let fp = game_from_row(&row, &[], true);
        let LaunchSpec::Command { argv, .. } = &fp.launch else { panic!() };
        assert_eq!(argv, &["flatpak", "run", "net.lutris.Lutris", "lutris:rungameid/5"]);
        assert_eq!(fp.id, "lutris:flatpak-5", "row ids are per database, so the ids must differ");
    }

    #[test]
    fn native_and_flatpak_games_sharing_a_row_id_are_both_listed() {
        let install = |flatpak: bool, rows: &[(i64, &str, &str)]| {
            let rows = rows.iter().map(|&(id, slug, directory)| Row {
                id,
                name: slug.into(),
                slug: slug.into(),
                runner: "wine".into(),
                service: String::new(),
                directory: directory.into(),
                lastplayed: 0,
            });
            (Install { db: PathBuf::new(), art_dirs: Vec::new(), flatpak }, rows.collect())
        };
        let games = merge(&[
            install(false, &[(1, "hades", "/games/hades"), (2, "celeste", "")]),
            // Row 1 is another game; row 2 is the native "hades" again; "celeste" has no directory
            // to prove it is the same install, so it stays.
            install(true, &[(1, "tunic", "/games/tunic"), (2, "hades", "/games/hades"), (3, "celeste", "")]),
        ]);
        let ids: Vec<&str> = games.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(ids, ["lutris:1", "lutris:2", "lutris:flatpak-1", "lutris:flatpak-3"]);
    }

    #[test]
    fn art_comes_from_lutris_cache_by_slug_and_never_escapes_it() {
        let dir = std::env::temp_dir().join(format!("omnideck-lutris-art-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("coverart")).unwrap();
        std::fs::create_dir_all(dir.join("banners")).unwrap();
        std::fs::write(dir.join("coverart/hfw.jpg"), b"x").unwrap();
        std::fs::write(dir.join("banners/hfw.png"), b"x").unwrap();
        let dirs = vec![PathBuf::from("/nonexistent"), dir.clone()];
        assert_eq!(find_art(&dirs, "coverart", "hfw").unwrap(), dir.join("coverart/hfw.jpg").to_string_lossy());
        assert_eq!(find_art(&dirs, "banners", "hfw").unwrap(), dir.join("banners/hfw.png").to_string_lossy());
        assert!(find_art(&dirs, "coverart", "missing").is_none());
        assert!(find_art(&dirs, "coverart", "../coverart/hfw").is_none());
        assert!(find_art(&dirs, "coverart", "").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
