# NOTES-SECURITY.md

What OmniDeck guards against, where it does it, and what is left open. Looked up in the code on
1 January 2027; module names instead of line numbers, because those move.

## Threat model
- One user, their own machine. Whoever can run programs as that user can do everything OmniDeck can,
  so the user's own `config.toml` and launchers are trusted to start programs.
- **Not** trusted: what comes from elsewhere. A `config.toml` or a backup from the internet, pictures and
  titles from a media server, SteamGridDB, a web tile's site or another launcher's library, and every other
  device on the network once the phone remote is on.
- The page (webview) is treated as the weaker side: it gets no secrets but the
  phone's pairing address, and a command checks its arguments.

## What is in place
- **Page:** strict CSP (`tauri.conf.json`): scripts only from the app itself, no objects, no frames. Text is
  never put in as HTML; the one `{@html}` draws the icons of a fixed table (`Icon.svelte`). The page may use
  Tauri's app, event, webview and window commands and nothing else (`capabilities/default.json`).
- **Programs are started without a shell**, as a list of arguments (`Command::new`), everywhere. After the
  browser token only an http(s) address may follow, so that an address cannot become an option
  (`is_safe_browser_arg`, `commands.rs`).
- **Secrets** (media server login, SteamGridDB key, phone token, Home Assistant token, PIN hash) are in `config.toml` in plain text,
  readable by the owner only (0600, also if it was not before). They are masked before the config goes to the
  page (`for_ipc`), left out of a backup unless asked for, and not written to the log. mpv reads its login
  from an owner-only file, not from the command line.
- **Files for the page** come over `omnideck://` (`asset.rs`): only pictures, only from a list of folders,
  checked on the opened file and not on its name, 32 MB at most.
- **Fetching** (`http.rs`): every client has time limits (5 s to connect, 10 s for the next piece, 15 s in
  all), every download has a size limit, and pictures are recognised by their content. Site icons are off
  by default, come from DuckDuckGo and the site itself, and never from an address in the home network or on
  this machine, also not after a redirect. SteamGridDB pictures only over https.
- **Values from `config.toml`** that end up in a style, a list or a browser are checked when it is loaded
  (`Settings::normalize`): numbers are clamped, colours must be `#rrggbb`, the rest has to be a known word.
- **Phone remote** (`remote.rs`): off by default. A random token of 32 bytes, compared in constant time; without
  it there is only a page without secrets. Limits for the size of a request, its time and the connections.
- **The TV** (`tv.rs`): off by default. The Home Assistant token goes to the address in `[tv]` and follows no
  redirect; errors on screen and in the log name neither. Home Assistant has no tokens with fewer rights than
  the user's, so a user of its own without admin rights is the better one to make it with. With an `http://`
  address, whoever can listen in on the home network can read it.
- **Test control channel** (`testhook.rs`): in every build, but without `OMNIDECK_TEST_CONTROL` it does nothing.

## Open
1. **`style-src 'unsafe-inline'`** — `low`. Svelte's component styles and the `style=` attributes for accent and
   background need it. Scripts are strict, so a way in would only change how the page looks.
2. **A launcher of one's own runs what it says** — `low`, on purpose. No shell and quotes are understood, but
   nobody asks "Are you sure?" before a typed command is saved, and nothing checks first whether it exists.
3. **The phone remote speaks plain http.** Whoever can listen in on the home network can read the token.
4. **`glib` 0.18**, next section.

## Transitive `glib` unsoundness (Dependabot #1, GHSA-wrw7-89jp-8q8g) — `medium` · `tolerated`
`glib 0.18.5` (in `src-tauri/Cargo.lock`) has an unsoundness in `VariantStrIter`'s `Iterator` /
`DoubleEndedIterator` impls: `impl_get` passed a C out-pointer as `&p` instead of `&mut p`; recent
rustc optimizes the (now-disregarded) NULL write away, so `CStr::from_ptr` gets NULL → **NULL-deref
crash** when iterating a GVariant string array. Fixed upstream in **glib 0.20.0**.

**Why it isn't fixed here — no upgrade path on Tauri 2.** glib is *transitive*, pulled by the whole
Tauri 2 GTK3 stack: `tauri 2.11 → wry 0.55 → webkit2gtk 2.0 → gtk 0.18 → glib 0.18.5`. `gtk = "0.18"`
requires `glib ^0.18`, so glib 0.20 is semver-incompatible and `cargo update` **cannot** move it.
This is inherent to *every* Tauri 2 Linux app — gtk3-rs (0.18 line) stays on glib 0.18; glib 0.20
lives in gtk4-rs, which Tauri only adopts at its future gtk4 migration. Resolution is therefore a
**Tauri upgrade**, not an omnideck code change: it clears automatically when we move to that Tauri.

**Exposure: low.** Availability/integrity-low crash only, reached solely transitively through
GTK/webkit GVariant iteration; a single-user local launcher has no path to feed it
attacker-controlled GVariant data. Not worth vendoring a patched glib fork via `[patch.crates-io]`
(large crate, re-applied on every Tauri 2.x bump).

**Decision (2026-07-12): tolerate + document.** Dependabot alert #1 dismissed as `tolerated_risk`.
Revisit at the Tauri (gtk4 / glib-0.20) upgrade.
