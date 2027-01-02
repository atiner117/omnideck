// OmniDeck — optional SteamGridDB box-art fetcher.
// Only runs when the user sets `steamgriddb_key` in config. Fills in the vertical
// capsule (600x900) art that's often missing from Steam's local cache. Results are
// cached on disk so each game is fetched at most once.
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
struct Resp {
    #[serde(default)]
    data: Vec<Grid>,
}

#[derive(Deserialize)]
struct Grid {
    url: String,
}

pub fn cache_dir() -> Option<PathBuf> {
    // XDG: prefer $XDG_CACHE_HOME (when absolute), else ~/.cache (unchanged for existing installs).
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("omnideck/art"))
}

/// Size budget for the art cache. Capsules are ~0.1–1 MB, so this holds art for hundreds of
/// games; anything evicted just refetches on demand next time the tile scrolls into view.
const MAX_CACHE_BYTES: u64 = 100 * 1024 * 1024;

/// Keep `dir` under `max_bytes` by deleting oldest-modified files first (approximate LRU —
/// fetch recency, not read recency; serving art doesn't bump mtime and that's fine for a
/// regenerable cache). Called after each new write, so the just-written file is the newest
/// and survives. One readdir over a few hundred entries — cheap next to the fetch itself.
fn prune_cache(dir: &Path, max_bytes: u64) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let md = e.metadata().ok()?;
            if !md.is_file() {
                return None;
            }
            Some((md.modified().ok()?, md.len(), e.path()))
        })
        .collect();
    let total: u64 = files.iter().map(|(_, len, _)| len).sum();
    if total <= max_bytes {
        return;
    }
    files.sort_by_key(|(mtime, _, _)| *mtime); // oldest first
    let mut excess = total - max_bytes;
    for (_, len, path) in files {
        if excess == 0 {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            excess = excess.saturating_sub(len);
        }
    }
}

/// GET a URL, buffering at most `max` bytes — guards against an OOM from a huge or buggy
/// response (content-length can be absent or lie, so we cap the actual byte stream).
async fn fetch_capped(url: &str, max: usize) -> Option<Vec<u8>> {
    let mut resp = crate::http::client().get(url).send().await.ok()?.error_for_status().ok()?;
    let mut buf = Vec::new();
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if buf.len() + chunk.len() > max {
                    return None;
                }
                buf.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(_) => return None,
        }
    }
    Some(buf)
}

/// Returns the cache **file path** for the game's vertical box art (cached or freshly fetched),
/// or None if no key, no result, or a network error. The `omnideck://` asset protocol serves it.
pub async fn box_art(appid: &str, key: &str) -> Option<String> {
    if key.is_empty() {
        return None;
    }
    let grids = format!("{API}/grids/steam/{appid}?dimensions=600x900&types=static&limit=8&nsfw=false");
    match grid_to_cache(&cache_dir()?, &grids, key, appid).await {
        Some(Grids::Cached(path)) => Some(path),
        _ => None,
    }
}

#[derive(Deserialize)]
struct SearchResp {
    #[serde(default)]
    data: Vec<SearchHit>,
}

#[derive(Deserialize)]
struct SearchHit {
    id: u64,
    name: String,
}

/// A title reduced to what a match should hinge on: lowercase letters and digits only. So
/// "God of War: Ragnarök™" and "god of war ragnarök" agree; punctuation, spacing and ™/®
/// never decide a match, but different words always do. Nor do accents: file names and Steam write
/// "Pokemon" for "Pokémon".
pub(crate) fn normalize_title(s: &str) -> String {
    let plain = |c: char| match c {
        'à'..='å' | 'ā' => 'a',
        'ç' => 'c',
        'è'..='ë' | 'ē' => 'e',
        'ì'..='ï' | 'ī' => 'i',
        'ñ' => 'n',
        'ò'..='ö' | 'ø' | 'ō' => 'o',
        'ù'..='ü' | 'ū' => 'u',
        'ý' | 'ÿ' => 'y',
        other => other,
    };
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).map(plain).collect()
}

/// The first search hit whose normalised name equals the game's. SteamGridDB's autocomplete
/// ranks fuzzy matches first ("Hades" → "Hades II"), so a near miss is NOT taken: no art is
/// better than the wrong game's art on the couch.
pub(crate) fn pick_match(hits: &[(u64, String)], title: &str) -> Option<u64> {
    let want = normalize_title(title);
    if want.is_empty() {
        return None;
    }
    hits.iter().find(|(_, n)| normalize_title(n) == want).map(|(id, _)| *id)
}

/// Percent-encode one URL path segment (RFC 3986 unreserved bytes pass through).
fn encode_segment(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// How long a "no confident match" answer is remembered before asking SteamGridDB again.
const MISS_TTL: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

const API: &str = "https://www.steamgriddb.com/api/v2";

/// Cache file stem for a title lookup. The id alone is not enough: Lutris reuses row ids, so a
/// new game could inherit a removed one's cover, and a corrected title would keep its old miss.
fn title_stem(stem: &str, title: &str) -> String {
    use sha2::Digest;
    let hash = sha2::Sha256::digest(normalize_title(title).as_bytes());
    format!("{stem}-{:02x}{:02x}{:02x}{:02x}", hash[0], hash[1], hash[2], hash[3])
}

/// Box art for a non-Steam game, found by NAME: SteamGridDB autocomplete → the hit whose
/// normalised title equals `title` (`pick_match`) → that game's 600x900 grids. `stem` is the
/// cache file stem (`<source>_<source_id>`), already validated by the caller. A miss is
/// remembered for a week (`<stem>_box.miss`) so a game SteamGridDB doesn't know, or has no box
/// for, is not searched on every boot.
pub async fn box_art_by_name(stem: &str, title: &str, key: &str) -> Option<String> {
    by_name(&cache_dir()?, API, &title_stem(stem, title), title, key).await
}

async fn by_name(dir: &Path, api: &str, stem: &str, title: &str, key: &str) -> Option<String> {
    if key.is_empty() || title.trim().is_empty() {
        return None;
    }
    if let Some(hit) = cached_box(dir, stem) {
        return Some(hit);
    }
    let miss = dir.join(format!("{stem}_box.miss"));
    let fresh_miss = std::fs::metadata(&miss)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < MISS_TTL);
    if fresh_miss {
        return None;
    }
    let remember_miss = || {
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(&miss, b"");
    };
    let search = format!("{api}/search/autocomplete/{}", encode_segment(title.trim()));
    let resp = crate::http::client().get(&search).bearer_auth(key).send().await.ok()?;
    if !resp.status().is_success() {
        return None; // auth/rate-limit/outage: not a verdict on the title, so no miss marker
    }
    let body: SearchResp = resp.json().await.ok()?;
    let hits: Vec<(u64, String)> = body.data.into_iter().map(|h| (h.id, h.name)).collect();
    let Some(id) = pick_match(&hits, title) else {
        remember_miss();
        tracing::info!("steamgriddb: no exact title match for '{title}' ({} hits) — leaving the tile art-less", hits.len());
        return None;
    };
    let grids = format!("{api}/grids/game/{id}?dimensions=600x900&types=static&limit=8&nsfw=false");
    match grid_to_cache(dir, &grids, key, stem).await {
        Some(Grids::Cached(path)) => Some(path),
        Some(Grids::Empty) => {
            remember_miss();
            None
        }
        None => None,
    }
}

/// An already-cached `<stem>_box.{jpg,png,webp}`. A file that is no picture does not count:
/// error pages of the image host used to be saved as covers.
fn cached_box(dir: &Path, stem: &str) -> Option<String> {
    use std::io::Read;
    let is_picture = |p: &PathBuf| {
        let mut head = Vec::new();
        let read = std::fs::File::open(p).and_then(|f| f.take(12).read_to_end(&mut head));
        read.is_ok() && crate::artwork_cache::sniff_ext(&head).is_some()
    };
    ["jpg", "png", "webp"]
        .iter()
        .map(|ext| dir.join(format!("{stem}_box.{ext}")))
        .find(is_picture)
        .map(|p| p.to_string_lossy().into_owned())
}

/// Save a downloaded box, if it is a picture.
fn store_box(dir: &Path, stem: &str, bytes: &[u8]) -> Option<String> {
    let ext = crate::artwork_cache::sniff_ext(bytes)?;
    let path = dir.join(format!("{stem}_box.{ext}"));
    crate::config::write_atomic(&path, bytes).ok()?;
    Some(path.to_string_lossy().into_owned())
}

enum Grids {
    /// Downloaded (or already cached): the file's path.
    Cached(String),
    /// SteamGridDB answered: it has no box of this size.
    Empty,
}

/// Query a grids endpoint and download the first grid into `<stem>_box.<ext>`. None on any
/// failure (network, auth, rate limit): not a verdict on the game.
async fn grid_to_cache(dir: &Path, api: &str, key: &str, stem: &str) -> Option<Grids> {
    let _ = std::fs::create_dir_all(dir);
    if let Some(hit) = cached_box(dir, stem) {
        return Some(Grids::Cached(hit));
    }
    let resp = crate::http::client().get(api).bearer_auth(key).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body: Resp = resp.json().await.ok()?;
    let Some(img_url) = body.data.first().map(|g| g.url.clone()) else { return Some(Grids::Empty) };
    // The asset URL comes straight from the API JSON — require https so a compromised/spoofed
    // response can't redirect the fetch to an internal service or a non-TLS endpoint.
    if !img_url.starts_with("https://") {
        return None;
    }
    let bytes = fetch_capped(&img_url, 16 * 1024 * 1024).await?; // box art is ~KB–low MB; 16 MiB cap
    let path = store_box(dir, stem, &bytes)?;
    prune_cache(dir, MAX_CACHE_BYTES); // evict oldest art if the cache outgrew its budget
    Some(Grids::Cached(path))
}

#[cfg(test)]
mod tests {
    use super::{by_name, cached_box, encode_segment, fetch_capped, normalize_title, pick_match, prune_cache, store_box, title_stem};

    /// One 503 from the image host was saved as the game's cover and shown broken from then on.
    #[test]
    fn an_error_page_is_never_a_cover() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/box.jpg", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for (mut s, status) in listener.incoming().flatten().zip(["503 Service Unavailable", "200 OK"]) {
                let _ = s.read(&mut [0u8; 2048]);
                let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: 4\r\nConnection: close\r\n\r\nbody");
            }
        });
        let get = || tauri::async_runtime::block_on(fetch_capped(&url, 100));
        assert_eq!((get(), get()), (None, Some(b"body".to_vec())));

        let dir = std::env::temp_dir().join(format!("omnideck-sgdb-page-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(store_box(&dir, "570", b"<html>busy</html>"), None);
        // One saved by an earlier version, and then the real picture (a PNG behind a .jpg URL).
        std::fs::write(dir.join("570_box.jpg"), "<html>busy</html>").unwrap();
        assert_eq!(cached_box(&dir, "570"), None);
        let saved = store_box(&dir, "570", b"\x89PNG\r\n\x1a\n and the rest");
        assert!(saved.as_ref().is_some_and(|p| p.ends_with("570_box.png")) && saved == cached_box(&dir, "570"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reused_id_or_a_corrected_title_gets_its_own_cache_entry() {
        assert_ne!(title_stem("lutris_12", "Hades"), title_stem("lutris_12", "Celeste"));
        assert_eq!(title_stem("lutris_12", "Hades™"), title_stem("lutris_12", "hades"));
        assert!(title_stem("lutris_12", "Ragnarök / 2").bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)));
    }

    /// The title matches but there is no box for it: asked once (search + grids), then remembered.
    #[test]
    fn a_match_without_a_grid_is_not_looked_up_again() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        let (tx, requests) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for mut s in listener.incoming().flatten() {
                let mut buf = [0u8; 2048];
                let n = s.read(&mut buf).unwrap_or(0);
                let line = String::from_utf8_lossy(&buf[..n]).lines().next().unwrap_or("").to_string();
                let body = if line.contains("/search/") { r#"{"data":[{"id":7,"name":"Hades"}]}"# } else { r#"{"data":[]}"# };
                let _ = tx.send(line);
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        let dir = std::env::temp_dir().join(format!("omnideck-sgdb-miss-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for _ in 0..2 {
            assert_eq!(tauri::async_runtime::block_on(by_name(&dir, &api, "lutris_1-abc", "Hades", "key")), None);
        }
        let seen: Vec<String> = requests.try_iter().collect();
        assert_eq!(seen.len(), 2, "one search and one grids request, then nothing: {seen:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_an_exact_normalised_title_is_a_match() {
        let hits = vec![
            (1, "Hades II".to_string()),
            (2, "Hades".to_string()),
            (3, "HADES: Battle Out of Hell".to_string()),
        ];
        assert_eq!(pick_match(&hits, "Hades"), Some(2), "not the top fuzzy hit");
        assert_eq!(pick_match(&hits, "hades™"), Some(2), "case and ™ don't decide");
        assert_eq!(pick_match(&hits, "Hades 3"), None, "a near miss is no match");
        assert_eq!(pick_match(&hits, "™"), None, "a title that normalises to nothing matches nothing");
        assert_eq!(pick_match(&[], "Hades"), None);
        assert_eq!(normalize_title("God of War: Ragnarök"), normalize_title("god of war ragnarök"));
        assert_ne!(normalize_title("God of War: Ragnarök"), normalize_title("God of War"));
        assert_eq!(normalize_title("Pokemon - Emerald Version"), normalize_title("Pokémon Emerald Version"));
    }

    #[test]
    fn search_terms_are_one_encoded_path_segment() {
        assert_eq!(encode_segment("Call of Duty: World at War"), "Call%20of%20Duty%3A%20World%20at%20War");
        assert_eq!(encode_segment("a/b?c#d"), "a%2Fb%3Fc%23d");
        assert_eq!(encode_segment("Ragnarök"), "Ragnar%C3%B6k");
    }

    #[test]
    fn prunes_oldest_first_until_under_budget() {
        let dir = std::env::temp_dir().join(format!("omnideck-prune-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["a_oldest.jpg", "b_middle.jpg", "c_newest.jpg"] {
            std::fs::write(dir.join(name), [0u8; 10]).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20)); // distinct mtimes
        }
        prune_cache(&dir, 15); // total 30 > 15: must evict the two oldest
        assert!(!dir.join("a_oldest.jpg").exists());
        assert!(!dir.join("b_middle.jpg").exists());
        assert!(dir.join("c_newest.jpg").exists());
        prune_cache(&dir, 15); // under budget: no-op
        assert!(dir.join("c_newest.jpg").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
