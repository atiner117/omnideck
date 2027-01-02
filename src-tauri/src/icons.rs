// OmniDeck — site-icon (favicon) fetcher for browser/web app tiles.
// Streaming/web tiles (Netflix, Spotify, …) ship with an emoji placeholder; this can fill
// in the real brand icon at runtime from DuckDuckGo's favicon service (normalized PNGs),
// falling back to the site's own /favicon.ico. Results are cached on disk so each domain is
// fetched at most once. We never bundle trademarked logos — icons are fetched on the user's
// machine on demand.
//
// Privacy: fetching tells DuckDuckGo (and the site) which web tiles the user has, so it is
// OPT-IN — `settings.fetch_remote_icons`, default false. With it off, only icons already in
// the on-disk cache are shown and no request (not even the DNS lookup behind the SSRF check)
// is made — and turning it off also stops lookups already under way (see `revoke_network`).
// There is deliberately no Google s2 fallback any more.
use crate::http::is_blocked_host_resolved;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::Notify;

fn cache_dir() -> Option<PathBuf> {
    // XDG: prefer $XDG_CACHE_HOME (when absolute), else ~/.cache (unchanged for existing installs).
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("omnideck/icons"))
}

/// Pull the host out of a URL (handles a leading `--app=` from our browser-PWA execs).
pub fn domain_of(url: &str) -> Option<String> {
    let s = url.strip_prefix("--app=").unwrap_or(url);
    let s = s
        .strip_prefix("https://")
        .or_else(|| s.strip_prefix("http://"))
        .unwrap_or(s);
    let host = s.split('/').next()?.split('?').next()?;
    if host.is_empty() || !host.contains('.') {
        None
    } else {
        Some(host.to_string())
    }
}

/// last-two-labels fallback (open.spotify.com -> spotify.com, listen.tidal.com -> tidal.com).
/// Naive on multi-part TLDs (.co.uk) but fine for the mainstream services we ship.
fn root_domain(host: &str) -> Option<String> {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() > 2 {
        Some(parts[parts.len() - 2..].join("."))
    } else {
        None
    }
}

/// What the cache alone can answer for a tile URL — computing it touches no network.
#[derive(Debug, PartialEq)]
enum Local {
    /// No usable domain (bare binary, `localhost`, …): nothing to fetch.
    NoDomain,
    /// Already cached: the data URL.
    Hit(String),
    /// Not cached: the host to look up and the cache file to write it to.
    Miss { host: String, path: PathBuf },
}

fn local_lookup(dir: &Path, url: &str) -> Local {
    let Some(host) = domain_of(url) else { return Local::NoDomain };
    let safe = host.replace(['/', ':'], "_");
    let path = dir.join(format!("{safe}.img"));
    if path.exists() {
        if let Some(d) = to_data_url(&path) {
            return Local::Hit(d);
        }
    }
    Local::Miss { host, path }
}

/// Remote sources to try for a host, in order: DuckDuckGo, then the site's own
/// /favicon.ico (recovers real logos DDG lacks, e.g. VLC's cone); host first, then root.
/// Only the site itself and DuckDuckGo ever see the domain — no Google s2 fallback.
///
/// `root_blocked` vets the root-domain fallback. `host` cleared the entry gate in
/// `favicon_in`; the root domain did NOT — it is a *different* host (the last two labels), so
/// it needs its own check. Two ways it lands somewhere internal: a crafted tile
/// `https://foo.127.1` is opaque to the literal check (the "foo" label makes it non-numeric)
/// and doesn't resolve, so it passes the gate — but its root is `127.1`, which the resolver
/// reads as 127.0.0.1; and a genuinely public `sub.example.com` can have a bare `example.com`
/// that resolves internally under split-horizon DNS. Only the `https://{d}/favicon.ico`
/// candidate fetches `d` directly, but a blocked root is never a legitimate icon source, so
/// the whole domain is dropped rather than also handed to DDG as a query parameter.
fn candidate_urls(host: &str, root_blocked: impl Fn(&str) -> bool) -> Vec<String> {
    let mut candidates = Vec::new();
    for d in [Some(host.to_string()), root_domain(host)].into_iter().flatten() {
        if d != host && root_blocked(&d) {
            continue;
        }
        candidates.push(ddg_url(&d));
        candidates.push(format!("https://{d}/favicon.ico"));
    }
    candidates
}

// --- Live off-switch ---------------------------------------------------------------------
// `fetch_remote_icons` is read when a lookup starts, but a lookup is up to four sequential
// requests (plus DNS), each allowed the HTTP client's 15 s budget. Turning the setting off
// must stop the lookups already running, not only new ones, or a slow DuckDuckGo answer
// would still be followed by requests to the site while Settings says "off". So every
// network lookup holds a `Ticket`, and `revoke_network()` — called once a settings save
// with fetching off has reached disk — invalidates all outstanding tickets and wakes their
// lookups: the request in flight is dropped, no further DNS or HTTP request is made, and
// nothing fetched is cached or returned.

/// One generation of permission to use the network. A process-wide instance backs
/// `network_ticket`/`revoke_network`; tests build their own so they can't interfere.
struct NetGate {
    epoch: AtomicU64,
    revoked: Notify,
}

impl NetGate {
    const fn new() -> Self {
        Self { epoch: AtomicU64::new(0), revoked: Notify::const_new() }
    }
    fn ticket(&self) -> Ticket<'_> {
        Ticket { gate: self, epoch: self.epoch.load(Ordering::SeqCst) }
    }
    fn revoke(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.revoked.notify_waiters();
    }
}

static GATE: NetGate = NetGate::new();

/// Permission for one lookup to touch the network, good until the next revoke.
#[derive(Clone, Copy)]
pub struct Ticket<'a> {
    gate: &'a NetGate,
    epoch: u64,
}

impl Ticket<'_> {
    fn valid(&self) -> bool {
        self.gate.epoch.load(Ordering::SeqCst) == self.epoch
    }
}

/// Take a ticket BEFORE reading `fetch_remote_icons`. A save turns fetching off by writing
/// the file and *then* revoking, so whichever way the two race the lookup stops: a revoke
/// before the ticket means the read already sees "off", and one after voids the ticket.
pub fn network_ticket() -> Ticket<'static> {
    GATE.ticket()
}

/// Stop every network lookup started before now (see the module note above).
pub fn revoke_network() {
    GATE.revoke();
}

/// Fetch a site icon (cached) as a data URL, or None on no-domain / network error / no
/// real image / revoked. `net` is a ticket when `settings.fetch_remote_icons` is on and
/// None when it's off, in which case only the on-disk cache is consulted. DuckDuckGo
/// sometimes returns junk for a subdomain, so we also try the root.
pub async fn favicon(url: &str, net: Option<Ticket<'_>>) -> Option<String> {
    let dir = cache_dir()?;
    favicon_in(&dir, url, net, is_blocked_host_resolved, |u| async move { fetch_image(&u).await }).await
}

/// `favicon` with its IO seams exposed for tests: the cache dir, the SSRF resolver check
/// and the fetcher.
async fn favicon_in<F, Fut>(
    dir: &Path,
    url: &str,
    net: Option<Ticket<'_>>,
    blocked: impl Fn(&str) -> bool,
    fetch: F,
) -> Option<String>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = Option<Vec<u8>>>,
{
    let (host, path) = match local_lookup(dir, url) {
        Local::Hit(d) => return Some(d),
        Local::NoDomain => return None,
        Local::Miss { host, path } => (host, path),
    };
    let ticket = net?; // opt-in only: with fetching off, no request and no DNS lookup
    // Registered before the first validity check, so a revoke can't fall between the two
    // (Notified receives notify_waiters() from the moment it's created, polled or not).
    let revoked = ticket.gate.revoked.notified();
    if !ticket.valid() || blocked(&host) {
        // Don't probe internal/loopback services from a crafted tile URL (SSRF) — including
        // a public-looking domain that RESOLVES to an internal address (DNS rebinding).
        return None;
    }
    let lookup = async {
        for url in candidate_urls(&host, |d| !ticket.valid() || blocked(d)) {
            if !ticket.valid() {
                return None; // turned off between candidates: make no further request
            }
            if let Some(b) = fetch(url).await {
                return Some(b);
            }
        }
        None
    };
    let bytes = tokio::select! {
        b = lookup => b?,
        () = revoked => return None, // drops the request in flight
    };
    if !ticket.valid() {
        return None; // turned off as the last response arrived: don't keep it
    }
    // Whole or not at all: with the disk full, half a picture was left here and shown from then on.
    // One that cannot be kept is still shown.
    if let Err(e) = crate::config::write_atomic(&path, &bytes) {
        tracing::debug!("icons: one not kept: {e}"); // not which: the name can have a login in it
    }
    data_url(&bytes)
}

fn ddg_url(domain: &str) -> String {
    format!("https://icons.duckduckgo.com/ip3/{domain}.ico")
}

/// GET a URL, buffering at most `max` bytes — guards against an OOM from a huge or buggy
/// response (content-length can be absent or lie, so we cap the actual byte stream).
async fn fetch_capped(url: &str, max: usize) -> Option<Vec<u8>> {
    let mut resp = crate::http::client().get(url).send().await.ok()?;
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

/// GET an icon URL; Some(bytes) only if the body is a recognized image that isn't a known
/// placeholder. Tiny 16x16 favicons are caught by too_small, and DuckDuckGo serves a fixed
/// 1478-byte 48x48 generic for domains it doesn't have — rejected here so unknown apps fall
/// through to their real favicon or the emoji instead.
async fn fetch_image(url: &str) -> Option<Vec<u8>> {
    let bytes = fetch_capped(url, 4 * 1024 * 1024).await?; // favicons are KB; 4 MiB is plenty
    let is_ddg = url.contains("icons.duckduckgo.com");
    if is_ddg && bytes.len() == 1478 {
        return None; // DuckDuckGo's generic "unknown domain" fallback
    }
    if bytes.len() >= 100 && sniff(&bytes).is_some() && !too_small(&bytes) {
        Some(bytes)
    } else {
        None
    }
}

/// True if a PNG/ICO is <24px on a side (placeholder-sized). JPEG/GIF/SVG always pass.
fn too_small(b: &[u8]) -> bool {
    if b.len() >= 24 && b.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        let w = u32::from_be_bytes([b[16], b[17], b[18], b[19]]);
        let h = u32::from_be_bytes([b[20], b[21], b[22], b[23]]);
        return w < 24 || h < 24;
    }
    if b.len() >= 8 && b.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        let w = if b[6] == 0 { 256 } else { b[6] as u32 };
        let h = if b[7] == 0 { 256 } else { b[7] as u32 };
        return w < 24 || h < 24;
    }
    false
}

/// Recognized image content type, or None if the bytes aren't an image we can show.
fn sniff(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        Some("image/png")
    } else if b.starts_with(&[0xFF, 0xD8]) {
        Some("image/jpeg")
    } else if b.starts_with(b"GIF8") {
        Some("image/gif")
    } else if b.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        Some("image/x-icon")
    } else if b.starts_with(b"<svg") || b.starts_with(b"<?xml") {
        Some("image/svg+xml")
    } else {
        None
    }
}

fn to_data_url(p: &Path) -> Option<String> {
    data_url(&std::fs::read(p).ok()?)
}

fn data_url(bytes: &[u8]) -> Option<String> {
    use base64::Engine;
    let mime = sniff(bytes)?;
    Some(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

#[cfg(test)]
mod tests {
    use super::{candidate_urls, domain_of, favicon_in, local_lookup, root_domain, Local, NetGate};
    use crate::http::is_blocked_host;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn temp_cache(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("omnideck-icontest-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A 32x32 PNG header — enough for sniff/too_small/to_data_url (they read the IHDR only).
    fn png_32() -> Vec<u8> {
        let mut b = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13, b'I', b'H', b'D', b'R'];
        b.extend_from_slice(&32u32.to_be_bytes());
        b.extend_from_slice(&32u32.to_be_bytes());
        b.resize(128, 0);
        b
    }

    #[test]
    fn candidates_never_include_google() {
        let c = candidate_urls("open.spotify.com", |_| false);
        assert_eq!(
            c,
            vec![
                "https://icons.duckduckgo.com/ip3/open.spotify.com.ico",
                "https://open.spotify.com/favicon.ico",
                "https://icons.duckduckgo.com/ip3/spotify.com.ico",
                "https://spotify.com/favicon.ico",
            ]
        );
        assert!(c.iter().all(|u| !u.contains("google")), "{c:?}");
    }

    #[test]
    fn local_lookup_serves_cache_and_reports_misses() {
        let dir = temp_cache("lookup");
        assert_eq!(local_lookup(&dir, "brave"), Local::NoDomain);
        match local_lookup(&dir, "--app=https://www.netflix.com") {
            Local::Miss { host, path } => {
                assert_eq!(host, "www.netflix.com");
                assert_eq!(path, dir.join("www.netflix.com.img"));
            }
            other => panic!("expected a miss, got {other:?}"),
        }
        std::fs::write(dir.join("www.netflix.com.img"), png_32()).unwrap();
        match local_lookup(&dir, "--app=https://www.netflix.com") {
            Local::Hit(d) => assert!(d.starts_with("data:image/png;base64,"), "{d}"),
            other => panic!("expected a hit, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn network_disabled_uses_cache_only() {
        let dir = temp_cache("gate");
        // Uncached + network off: None without any request (a domain that cannot resolve,
        // so a broken gate fails here rather than silently succeeding).
        let resolved = Arc::new(Mutex::new(Vec::<String>::new()));
        let fetched = Arc::new(Mutex::new(Vec::<String>::new()));
        let (r, f) = (resolved.clone(), fetched.clone());
        let miss = block_on(favicon_in(
            &dir,
            "https://omnideck-test.invalid",
            None,
            move |h: &str| { r.lock().unwrap().push(h.into()); false },
            move |u: String| { f.lock().unwrap().push(u); async { Some(png_32()) } },
        ));
        assert_eq!(miss, None);
        assert!(resolved.lock().unwrap().is_empty(), "no DNS lookup with fetching off");
        assert!(fetched.lock().unwrap().is_empty(), "no request with fetching off");
        assert!(std::fs::read_dir(&dir).unwrap().next().is_none(), "nothing may be written");
        // Cached + network off: the cached icon is still shown.
        std::fs::write(dir.join("www.netflix.com.img"), png_32()).unwrap();
        let hit = block_on(favicon_in(&dir, "https://www.netflix.com/", None, |_: &str| false, never_fetch));
        assert!(hit.is_some_and(|d| d.starts_with("data:image/png;base64,")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        tauri::async_runtime::block_on(f)
    }

    /// A fetcher for paths that must not reach the network.
    async fn never_fetch(u: String) -> Option<Vec<u8>> {
        panic!("unexpected request to {u}")
    }

    #[test]
    fn network_enabled_walks_candidates_and_caches_the_first_image() {
        let dir = temp_cache("walk");
        let gate = NetGate::new();
        let fetched = Arc::new(Mutex::new(Vec::<String>::new()));
        let f = fetched.clone();
        let got = block_on(favicon_in(&dir, "https://open.spotify.com/", Some(gate.ticket()), |_: &str| false, move |u: String| {
            f.lock().unwrap().push(u.clone());
            // DDG has nothing for the subdomain; the site's own favicon does.
            async move { u.ends_with("open.spotify.com/favicon.ico").then(png_32) }
        }));
        assert!(got.is_some_and(|d| d.starts_with("data:image/png;base64,")));
        assert_eq!(
            *fetched.lock().unwrap(),
            vec!["https://icons.duckduckgo.com/ip3/open.spotify.com.ico", "https://open.spotify.com/favicon.ico"]
        );
        assert!(dir.join("open.spotify.com.img").exists(), "the answer is cached");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With the disk full the icon was dropped although it had arrived.
    #[test]
    fn an_icon_that_cannot_be_kept_is_still_shown() {
        let dir = temp_cache("no-room");
        let blocked = dir.join("a-file");
        std::fs::write(&blocked, "").unwrap(); // no folder can be made in its place
        let gate = NetGate::new();
        // The log is for showing to others: a login in the address is not in it.
        #[derive(Clone, Default)]
        struct Log(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Log {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> { self.0.lock().unwrap().extend(b); Ok(b.len()) }
            fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
        }
        let log = Log::default();
        let writer = log.clone();
        let to_log = tracing_subscriber::fmt().with_max_level(tracing::Level::DEBUG).with_writer(move || writer.clone()).finish();
        let got = tracing::subscriber::with_default(to_log, || {
            block_on(favicon_in(&blocked.join("icons"), "https://me:secret@www.netflix.com/", Some(gate.ticket()), |_: &str| false, |_u: String| async { Some(png_32()) }))
        });
        assert!(got.is_some_and(|d| d.starts_with("data:image/png;base64,")));
        let log = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
        assert!(log.contains("not kept") && !log.contains("secret"), "{log}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Review P2 (PR #103): fetching turned off while a lookup is between candidates. The
    /// first answer (a failed DuckDuckGo request) arrives after the revoke, so the lookup
    /// must stop there — before this fix it went on to ask the site itself and the root
    /// domain, and cached what they returned.
    #[test]
    fn revoke_between_candidates_stops_further_requests() {
        let dir = temp_cache("revoke-between");
        let gate = NetGate::new();
        let fetched = Arc::new(Mutex::new(Vec::<String>::new()));
        let f = fetched.clone();
        let got = block_on(favicon_in(&dir, "https://open.spotify.com/", Some(gate.ticket()), |_: &str| false, |u: String| {
            let first = { let mut v = f.lock().unwrap(); v.push(u); v.len() == 1 };
            if first {
                gate.revoke(); // the user toggles Fetch site icons off mid-lookup
            }
            async move { (!first).then(png_32) }
        }));
        assert_eq!(got, None);
        assert_eq!(fetched.lock().unwrap().len(), 1, "no request after the revoke: {:?}", fetched.lock().unwrap());
        assert!(std::fs::read_dir(&dir).unwrap().next().is_none(), "nothing may be cached");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A revoke while a request hangs drops that request at once instead of waiting out the
    /// HTTP timeout (here: forever) and then carrying on.
    #[test]
    fn revoke_cancels_the_request_in_flight() {
        let dir = temp_cache("revoke-inflight");
        let gate = NetGate::new();
        let lookup = favicon_in(&dir, "https://www.netflix.com/", Some(gate.ticket()), |_: &str| false, |_u: String| {
            std::future::pending::<Option<Vec<u8>>>()
        });
        let got = block_on(async {
            let toggle = async {
                tokio::task::yield_now().await; // let the lookup start its request first
                gate.revoke();
            };
            let (got, ()) = futures_util::future::join(
                tokio::time::timeout(Duration::from_secs(5), lookup),
                toggle,
            )
            .await;
            got
        });
        assert_eq!(got.expect("the revoke must end the lookup, not the 5 s timeout"), None);
        assert!(std::fs::read_dir(&dir).unwrap().next().is_none(), "nothing may be cached");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A revoke that lands while the last response is arriving: the image is discarded.
    #[test]
    fn revoke_as_the_answer_arrives_keeps_nothing() {
        let dir = temp_cache("revoke-last");
        let gate = NetGate::new();
        let got = block_on(favicon_in(&dir, "https://www.netflix.com/", Some(gate.ticket()), |_: &str| false, |_u: String| {
            gate.revoke();
            async { Some(png_32()) }
        }));
        assert_eq!(got, None);
        assert!(std::fs::read_dir(&dir).unwrap().next().is_none(), "nothing may be cached");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A ticket taken before a revoke is void before any DNS lookup; one taken after is good
    /// — the ordering contract `app_icon` relies on (ticket first, then read the setting).
    #[test]
    fn tickets_are_voided_by_a_later_revoke_only() {
        let gate = NetGate::new();
        let stale = gate.ticket();
        gate.revoke();
        let fresh = gate.ticket();
        assert!(!stale.valid() && fresh.valid());
        let dir = temp_cache("stale");
        let got = block_on(favicon_in(&dir, "https://www.netflix.com/", Some(stale), |h: &str| panic!("DNS for {h}"), never_fetch));
        assert_eq!(got, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn candidates_skip_a_blocked_root_domain() {
        // main's root-domain SSRF check, carried into candidate_urls: `foo.127.1` passes the
        // entry gate but its root `127.1` is loopback, so only the host's own candidates stay.
        assert_eq!(
            candidate_urls("foo.127.1", is_blocked_host),
            vec!["https://icons.duckduckgo.com/ip3/foo.127.1.ico", "https://foo.127.1/favicon.ico"]
        );
        assert_eq!(candidate_urls("open.spotify.com", is_blocked_host).len(), 4);
    }
    #[test]
    fn extracts_domain() {
        assert_eq!(domain_of("--app=https://www.netflix.com").as_deref(), Some("www.netflix.com"));
        assert_eq!(domain_of("https://open.spotify.com/").as_deref(), Some("open.spotify.com"));
        assert_eq!(domain_of("https://app.plex.tv/desktop?foo=1").as_deref(), Some("app.plex.tv"));
        assert_eq!(domain_of("brave"), None); // bare binary, no domain
        assert_eq!(domain_of("--app=https://localhost"), None); // no dot
    }

    #[test]
    fn blocks_private_and_loopback_hosts() {
        assert!(is_blocked_host("169.254.169.254")); // cloud metadata
        assert!(is_blocked_host("127.0.0.1"));
        assert!(is_blocked_host("10.0.0.5:8080")); // with port
        assert!(is_blocked_host("192.168.1.1"));
        assert!(is_blocked_host("172.16.4.2"));
        assert!(is_blocked_host("0.0.0.0"));
        assert!(is_blocked_host("localhost"));
        assert!(!is_blocked_host("spotify.com"));
        assert!(!is_blocked_host("icons.duckduckgo.com"));
        assert!(!is_blocked_host("8.8.8.8")); // public IP is fine
    }

    /// The root-domain fallback derives a *second* host that the entry gate never saw, so it
    /// carries its own SSRF check. No IO here: this pins the composition `favicon` relies on —
    /// a host that passes the gate whose derived root does not.
    #[test]
    fn derived_root_domain_can_escape_the_entry_gate() {
        // Passes the literal check (the "foo" label makes the whole host non-numeric) and
        // does not resolve, so `favicon` proceeds past its own gate...
        assert!(!is_blocked_host("foo.127.1"));
        // ...but the derived root is an inet_aton short form for 127.0.0.1, which is blocked.
        assert_eq!(root_domain("foo.127.1").as_deref(), Some("127.1"));
        assert!(is_blocked_host("127.1"));
        assert_eq!(root_domain("bar.10.0").as_deref(), Some("10.0")); // -> 10.0.0.0, private
        assert!(is_blocked_host("10.0"));

        // A normal multi-label host still derives a public root we keep fetching.
        assert_eq!(root_domain("open.spotify.com").as_deref(), Some("spotify.com"));
        assert!(!is_blocked_host("spotify.com"));
        assert_eq!(root_domain("spotify.com"), None); // already two labels: no second candidate
    }
}
