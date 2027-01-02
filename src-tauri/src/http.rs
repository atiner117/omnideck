// OmniDeck — shared HTTP client.
// One reqwest client, reused everywhere we fetch (SteamGridDB art, site favicons). It carries
// the timeout policy so a slow/hung CDN edge or a captive portal — one that accepts the TCP
// connection but never sends or closes — can't wedge an async Tauri command (`grid_art`/
// `app_icon` stay inflight forever, pinning the FE spinner) or freeze the whole process on the
// `gridart` CLI path (`block_on`). Reusing one client also pools connections.
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION, LOCATION};
use std::sync::OnceLock;
use std::time::Duration;

static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
static SERVER_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
/// The same, but it keeps no connection for later.
static SERVER_FRESH: OnceLock<reqwest::Client> = OnceLock::new();

/// True if `host` (possibly `ip:port`) is a loopback/private/link-local address we must not
/// probe — a crafted/imported config tile URL like `http://169.254.169.254` would otherwise
/// turn an icon/art fetch into an internal-service probe (SSRF). Checked at the fetch entry
/// points (icons::favicon) AND on every redirect hop (the client's policy below), so a public
/// host can't 302 us into the internal network. Only literal IPs are caught (single-user
/// import threat model; `icons::domain_of` already drops dot-less hosts like `localhost`).
pub fn is_blocked_host(host: &str) -> bool {
    let h = host.rsplit_once(':').map(|(a, _)| a).unwrap_or(host); // strip :port
    let h = h.strip_suffix('.').unwrap_or(h); // "127.0.0.1." resolves like "127.0.0.1"
    if let Ok(ip) = h.parse::<std::net::Ipv4Addr>() {
        return ip.is_loopback()
            || ip.is_private()
            || ip.is_link_local()
            || ip.is_unspecified()
            || ip.is_broadcast()
            || ip.octets()[0] == 0;
    }
    // Not a strict dotted-quad but still all-numeric (e.g. "127.1", "0x7f.0.0.1"): the system
    // resolver (inet_aton) accepts these short/hex forms, so block anything numeric we couldn't
    // verify as a public address. Real domains always end in an alphabetic TLD.
    let numericish = h.split('.').all(|l| {
        !l.is_empty()
            && (l.bytes().all(|b| b.is_ascii_digit())
                || (l.len() > 2
                    && (l.starts_with("0x") || l.starts_with("0X"))
                    && l.as_bytes()[2..].iter().all(u8::is_ascii_hexdigit)))
    });
    if numericish {
        return true;
    }
    matches!(h, "localhost" | "localhost.localdomain")
}

/// True when `ip` lands in a range we must not probe (the resolved-address twin of the
/// literal checks above; IPv6 included since the resolver can hand those back).
fn is_blocked_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.octets()[0] == 0
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_blocked_ip(std::net::IpAddr::V4(v4));
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || (v6.segments()[0] & 0xffc0) == 0xfe80 // link-local fe80::/10
                || (v6.segments()[0] & 0xfe00) == 0xfc00 // unique-local fc00::/7
        }
    }
}

/// The DNS-rebinding closure of `is_blocked_host`: a public-LOOKING domain can resolve to
/// 127.0.0.1/10.x and walk past the literal-IP check. Resolve the host and re-check every
/// returned address. Resolution failure is NOT blocked — the request itself will fail with
/// a clearer error. (The lookup is synchronous; callers are one-shot art/icon fetches and
/// the redirect policy, where a rare extra resolver round-trip is fine — the OS caches it
/// for the connect that follows.)
pub fn is_blocked_host_resolved(host: &str) -> bool {
    if is_blocked_host(host) {
        return true;
    }
    use std::net::ToSocketAddrs;
    // Attach a port for the resolver; strip any the host already carries.
    let bare = host.rsplit_once(':').map(|(a, _)| a).unwrap_or(host);
    match (bare, 443u16).to_socket_addrs() {
        Ok(addrs) => addrs.map(|a| a.ip()).any(is_blocked_ip),
        Err(_) => false,
    }
}

/// Timeouts for every client here: connect 5s (TCP + TLS handshake), read 10s (inactivity
/// between body reads — this is what kills the streaming `.chunk()` hang when a server accepts
/// the connection but never sends), total 15s (whole-request budget, incl. `.json()`).
fn builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .read_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(15))
}

/// The shared client for everything that is NOT the user's own media server.
///
/// Built once. This deliberately does **not** fall back to `Client::default()`: that client
/// carries neither the timeouts above nor the SSRF redirect policy below, so a silent fallback
/// would fail open on two security controls at exactly the moment something is already wrong.
/// The only realistic failure here is TLS-backend init, and a client that can't do TLS would
/// error on every fetch anyway — there is no "usable" degraded mode to preserve. Fail loudly.
pub fn client() -> &'static reqwest::Client {
    CLIENT.get_or_init(|| {
        builder()
            // Re-check each redirect hop against the SSRF blocklist — RESOLVED addresses
            // included (DNS rebinding): the initial-URL check in icons::favicon can't see a
            // public host redirecting to 169.254.169.254 or to a domain that resolves there.
            // `stop()` hands back the 3xx response, which the image-sniffing callers reject.
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.url().host_str().map(is_blocked_host_resolved).unwrap_or(true) {
                    attempt.stop()
                } else if attempt.previous().len() >= 10 {
                    attempt.error("too many redirects")
                } else {
                    attempt.follow()
                }
            }))
            .build()
            .expect("HTTP client build failed (TLS backend init) — refusing a fallback client that would carry no timeouts and no SSRF redirect policy")
    })
}

/// Why a request to the media server got no response to look at.
#[derive(Debug)]
pub enum ServerError {
    Net(reqwest::Error),
    /// The server pointed us somewhere the login must not go.
    Redirect(String),
}

impl ServerError {
    /// A blip worth one more try (wifi, DNS), as opposed to an answer that will not change.
    pub fn is_transient(&self) -> bool {
        matches!(self, ServerError::Net(e) if e.is_timeout() || e.is_connect())
    }
}

impl std::fmt::Display for ServerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // For the TV: reqwest's own text is the whole request URL and no reason.
            ServerError::Net(e) if e.is_timeout() => write!(f, "media server: no answer in time"),
            ServerError::Net(e) if e.is_connect() => write!(f, "media server: can't connect. Is it switched on?"),
            ServerError::Net(e) => match std::error::Error::source(e) {
                Some(why) => write!(f, "media server: the connection failed: {why}"),
                None => write!(f, "media server: the connection failed"),
            },
            ServerError::Redirect(to) => write!(
                f,
                "media server: redirects to {to}, which OmniDeck does not send its login to. If that is your server, use it as [media_server] url"
            ),
        }
    }
}

/// Send a request, login included, to the media server the user configured.
///
/// Not `client()`: that one refuses redirects to private addresses, which is right for a tile's
/// URL and wrong for a home server behind a proxy that answers http with a 301 to https. The
/// server's address is the user's own choice, so what has to hold is only that the login stays
/// with it: a redirect is followed to the SAME host, and never from https down to http.
///
/// Followed by hand because reqwest drops `Authorization` when the port changes (80 to 443) and
/// turns a redirected POST into a GET. The same request is sent again instead, so callers may
/// only use verbs that are safe to repeat.
pub async fn server_send(
    method: reqwest::Method,
    url: &str,
    auth: &HeaderValue,
    headers: HeaderMap,
) -> Result<reqwest::Response, ServerError> {
    server_send_body(method, url, auth, headers, None).await
}

/// [`server_send`] with a request body. A redirect sends the same body again, so the same rule
/// holds: only requests that are safe to repeat (the playback reports carry an absolute
/// position, so a second copy changes nothing).
pub async fn server_send_body(
    method: reqwest::Method,
    url: &str,
    auth: &HeaderValue,
    headers: HeaderMap,
    body: Option<Vec<u8>>,
) -> Result<reqwest::Response, ServerError> {
    let make = |b: reqwest::ClientBuilder| {
        b.redirect(reqwest::redirect::Policy::none()).build().expect("HTTP client build failed (TLS backend init)")
    };
    let client = SERVER_CLIENT.get_or_init(|| make(builder()));
    let mut url = url.to_string();
    for _ in 0..5 {
        let send = |client: &reqwest::Client| {
            let mut req = client.request(method.clone(), &url).headers(headers.clone()).header(AUTHORIZATION, auth);
            if let Some(b) = &body {
                req = req.body(b.clone());
            }
            req.send()
        };
        let resp = match send(client).await {
            // While this machine slept the server closed the connections we had kept, and the first
            // request on each finds out by failing. Once more, on a connection of its own: the next
            // kept one is just as dead.
            Err(e) if e.is_request() && !e.is_connect() && !e.is_timeout() => {
                tracing::debug!("media server: the connection was gone ({e:?}), sending again on a new one");
                send(SERVER_FRESH.get_or_init(|| make(builder().pool_max_idle_per_host(0)))).await
            }
            r => r,
        }
        .map_err(ServerError::Net)?;
        if !matches!(resp.status().as_u16(), 301 | 302 | 307 | 308) {
            return Ok(resp);
        }
        let from = resp.url();
        let location = resp.headers().get(LOCATION).and_then(|l| l.to_str().ok());
        let Some(to) = location.and_then(|l| from.join(l).ok()) else { return Ok(resp) };
        if to.host_str() != from.host_str() || (from.scheme() == "https" && to.scheme() != "https") {
            return Err(ServerError::Redirect(to.origin().ascii_serialization()));
        }
        url = to.into();
    }
    Err(ServerError::Redirect("itself, again and again".into()))
}

#[cfg(test)]
mod tests {
    use super::is_blocked_host;

    /// After sleep: the connections that were kept are dead, and nobody has told us.
    #[test]
    fn a_kept_connection_that_died_does_not_cost_the_request() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x", listener.local_addr().unwrap());
        // Every connection answers one request and hangs up on the next.
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                std::thread::spawn(move || {
                    let mut buf = [0; 4096];
                    let _ = stream.read(&mut buf);
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
                    let _ = stream.read(&mut buf);
                });
            }
        });
        let auth = reqwest::header::HeaderValue::from_static("x");
        tauri::async_runtime::block_on(async {
            let get = || super::server_send(reqwest::Method::GET, &url, &auth, Default::default());
            // Two at a time, so that two are kept.
            for _ in 0..3 {
                let (a, b) = tokio::join!(get(), get());
                assert_eq!(a.expect("first").text().await.unwrap(), "ok");
                assert_eq!(b.expect("second").text().await.unwrap(), "ok");
            }
        });
    }

    #[test]
    fn blocks_resolver_short_and_hex_ip_forms() {
        assert!(is_blocked_host("127.0.0.1.")); // trailing-dot absolute form
        assert!(is_blocked_host("127.1")); // inet_aton short form
        assert!(is_blocked_host("0x7f.0.0.1")); // hex-octet form
        assert!(!is_blocked_host("8.8.8.8")); // strict public IP still fine
        assert!(!is_blocked_host("spotify.com"));
    }
}
