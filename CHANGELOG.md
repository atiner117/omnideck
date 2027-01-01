# Changelog

All notable changes to OmniDeck are documented here. Format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[SemVer](https://semver.org/) (pre-1.0: minor bumps may break).

## [Unreleased] — 0.2.0

### Added
- **Button hints follow the controller in use**: a PlayStation pad shows ✕ ◯ □ △, an Xbox or
  Steam pad and any unknown one A B X Y, a Nintendo pad the letter printed at that position
  (bottom is B, right is A). The names of the shoulder and middle buttons follow too. Picking up
  another pad switches the hints at once; plugging one in does so only while no other is in use.
  Steam Input's copy of a real pad and the phone remote never change them. What a button does is
  unchanged.
- **Waves on a plain background only** (`live_wallpaper = "waves-plain"`, Settings → Live
  wallpaper): the wave fades out and stops wherever a custom background image, game art or an
  app's color background is shown. "Waves" still hides it behind game art only.
- **On-screen keyboard inside apps** (`keyboard.rs`): L3 opens it over the app in front, for a search
  field or a login on a web page. D-pad and ✕ type, □ deletes, △ is space, L2 a capital letter,
  R2 Enter, L1/R1 move the text cursor, ◯ or L3 closes it, and the right stick keeps moving the
  pointer. It opens in the half of the screen without the pointer, and R3 moves it to the other
  half. The field keeps its focus, because gamescope draws the keyboard as an overlay. Only in
  the gamescope session, and not in games: Steam has its own, and in a cloud game (a web page in
  the Games row, like GeForce NOW) L3 is the game's button.
- **SteamGridDB art for imported games** (`steamgriddb::box_art_by_name`): a Lutris or Heroic
  game with no local art gets a 600x900 box from SteamGridDB by title — taken only when a
  search hit's normalised title (letters + digits, lowercase) equals the game's, never the top
  fuzzy hit; a miss is remembered for a week. Needs `steamgriddb_key`, as before.
- **Next episode**: when an episode played from the Media Library ends, OmniDeck offers the one after it.
  Nothing starts by itself. The library also lists the next episode of every show you are in the
  middle of, and episodes show their season and number.
- **Heroic games in the Games rail** (Epic, GOG, Amazon — `heroic.rs`): installed games from
  Heroic's `installed.json` files (native and Flatpak config dirs), titled from its library
  caches, with box/hero art read straight out of Heroic's own `images-cache` (named
  `sha256(url)` — no network, no key). Heroic's hidden list and DLC are skipped. Each store is
  its own source (`epic:<appName>`, `gog:<id>`, `amazon:<id>`); Heroic launches them with
  `heroic --no-gui heroic://launch?appName=…&runner=…`. A running Heroic that takes the launch
  over is followed by the `HEROIC_APP_NAME` it sets on the game. `omnideck://` now types an
  extensionless file in an allowlisted root by its magic bytes (PNG/JPEG/WebP only).
- **Idle power save** (`[screensaver] power_save`, on by default): from the screensaver's
  blank stage on, every animation on the page is paused and gamescope's adaptive sync is
  turned off until the next input, so the GPU can leave its top power state. On an RTX 3090
  at 1080p288 with VRR the idle deck held P0 at ~119 W; see NOTES-PERFORMANCE.md "Idle
  power". Only in a gamescope session started with `--adaptive-sync`, only while OmniDeck is
  the window in front, never during playback; the display stays on (Sunshine keeps
  capturing).
- **Adaptive sync only while a game is in front** (`[display] vrr_games_only`, on by
  default): in a gamescope session started with `--adaptive-sync`, OmniDeck follows
  gamescope's focused window and turns VRR off for the deck, Big Picture and non-game apps
  (PWAs, mpv), and back on for Steam games, imported library games and `games`-category
  tiles. A window it cannot identify keeps VRR. At 288 Hz, VRR alone held the 3090's memory
  clock at max on an idle deck; see NOTES-PERFORMANCE.md "Idle power".
- **Streaming enhancement for web tiles** (`enhance.rs`, off by default): a tile's info sheet
  has an **Enhancement** button (Off, Auto, NIS, FSR, SGSR), saved as `enhancement` in its
  `[[apps]]` entry. The tile then runs in its own nested gamescope: a 1080p browser upscaled
  to the display. Auto goes by GPU vendor. Each enhanced tile gets its own browser profile, so
  its window stays in a process group OmniDeck can switch to, freeze and close. A missing
  gamescope, filter, GPU or Chromium-family browser, or a display of 1080p or less, means a
  normal launch; the info sheet says why beforehand. A gamescope that fails to start within 20
  seconds is replaced by a normal launch, unless you closed the tile or went elsewhere.
- **Lutris games in the Games rail**: installed Lutris games are imported as real game tiles
  next to Steam (`lutris.rs`), with Lutris's own cover art/banners, not just an "open Lutris"
  app tile. `pga.db` is read through a private temp copy (new dependency: `rusqlite`,
  bundled SQLite); Lutris's `.hidden` category is respected and Steam-runner rows are left to
  the Steam importer. Games now carry a generic `(source, source_id)` identity and an argv
  launch spec; `steam:<appid>` tile ids are unchanged. A hand-made `[[apps]]` tile that
  already launches a Lutris game (same `lutris:<N>` id, or an argv containing
  `lutris:rungameid/<N>`) wins and the import is not shown twice. If Lutris is already
  running and takes the launch over, the watchdog follows the game by the environment Lutris
  stamps on it (`GAME_NAME`, `LUTRIS_GAME_UUID`) so Now Playing and close-all still work.
- **Continue Watching actually resumes — and you can mark a title watched**: picking a
  half-watched film off the Continue Watching row used to restart it from 0:00 (the row was
  a label, not a feature). `MediaItem` now carries the server's resume position and watched
  flag; playback passes `--start=` to mpv — appended late in the argv so a per-launch resume
  beats a profile default — resumable rows read **"N min left"** instead of total runtime,
  and watched items show a ✓. **West / `W`** toggles watched state on a playable row: an
  optimistic flip that reverts if the server refuses. Deliberately *not* offered on a series
  or season row — Jellyfin's `PlayedItems` accepts one, but marking a show watched clears
  every episode's resume point and un-marking never gives them back, so a single press could
  destroy a 60-episode series' progress.
- **Watching in mpv moves Continue Watching**: OmniDeck read the resume point but never
  reported back, so a film watched for 40 minutes came back at its old place and a finished
  episode got no tick. mpv now gets an IPC socket, and a thread per playback posts
  `/Sessions/Playing`, `/Progress` every 10 s and on pause, and `/Stopped` with the last
  position, like any Jellyfin client. `jellyfinmediaplayer` reports for itself.
- **Remote artwork is a disk-first resource** (`artwork_cache.rs`): cold boots re-fetched
  every Jellyfin poster over the network, so art popped in on the rail on every launch.
  Posters now land in an FNV-1a-keyed disk cache with `.meta` sidecars — under 24 h old
  serves from disk with zero network, older revalidates with `If-None-Match`/
  `If-Modified-Since` (a 304 costs headers), and a network error serves the stale copy
  instead of a blank tile. True-LRU 200 MB budget (`[media_server] art_cache_mb`), atomic
  writes, and rail art warmed by a bounded prefetch once sections load. `omnideck doctor`
  reports the cache; `--clear-art-cache` empties it.
- **Library view modes** (`[appearance] layout`): the XMB rail is now one of four —
  **rail**, **large grid**, **compact grid**, and a **detail list** (thumbnail, type/source
  subline, last-played for games). Grids wrap top/bottom preserving the column, and falling
  off a row edge moves to the next category, so the XMB "never trapped" rule holds in 2D;
  D-pad, stick, keyboard and hold-repeat all route through the same unit-tested nav math.
  Offscreen grid rows skip paint via `content-visibility`.
- **Six built-in themes**: a theme is a named set of overrides for the design tokens, applied
  by stamping `data-theme` on `<html>` — `omnidark` (the current look, rendered
  byte-identically), `oled` (true `#000` for OLED panels), `light`, `high-contrast`, `crt`
  (phosphor green under static, *unanimated* scanlines) and `deck`. All colour work is CSS,
  so switching is a single attribute write and nothing lands on the gamepad rAF path; your
  accent rides on top of any theme unchanged.
- **TV overscan calibration**: a console-style safe-area screen — accent frame and corner
  markers at the inset boundary, live percentage card, D-pad/stick to grow or shrink 0–10 %
  in 0.5 % steps, A saves and B cancels. The inset applies globally through one `--overscan`
  custom property (modals and toasts contained too); **0 % renders byte-identical to before**.
- **Screensaver — OLED burn-in protection** (`[screensaver]`): the gamepad thread tracks
  input activity and emits idle/active transitions, and a layout-mounted overlay stages down
  through dim veil → near-black accent drift (nothing static keeps burning) → true black with
  a clock that moves each minute. Any input restores instantly, MPRIS playback suppresses
  engagement, and it is reduced-motion aware. It runs its own DOM + gamepad idle timer as
  well as reading the backend config, so it works on a plain desktop too.
- **Audio output switcher** (`audio.rs` + `AudioOutputModal`; backend only, the screen is not
  shown anywhere in the app yet): enumerate and switch
  PipeWire/PulseAudio sinks from the couch — "TV over HDMI" versus "the receiver" without
  dropping to a desktop. `pactl -f json list sinks` with a `list short sinks` fallback for
  older pactl; every invocation is bounded by a 3 s deadline and runs on the blocking pool,
  so even a wedged sound server never reaches the IPC thread.
- **Sleep timer** (`sleep_timer.rs` + `SleepTimer.svelte`; backend only, the screen is not
  shown anywhere in the app yet): "pause playback in N minutes",
  with presets that show the "until HH:MM" they land on, a countdown, and a final-minute
  warning. Expiry **pauses every playing MPRIS player, never kills** — falling asleep to
  music while a paused video sits behind it must silence the music, and keeping the position
  makes resuming in the morning one button. Re-arming replaces the running timer race-free.
  Deliberately not persisted across restarts: a sleep timer is about tonight's session.
- **Phone as a remote** (`[remote]`, **off by default**, port 8765; switched on only by editing
  config.toml, and the app does not show the pairing address yet): a self-contained phone
  page served by a hand-rolled `std::net` HTTP server — **no new dependency** — exposing
  MPRIS transport, volume, and navigation. Nav arrives as the same synthetic gamepad events
  a real pad produces, so it drives OmniDeck's own UI (a fullscreened app ignores it).
  Pairing is a 32-byte `/dev/urandom` token generated on first enable.
- **Parental-controls PIN** (`pin.rs` + `PinModal.svelte`; backend only, the PIN pad is not
  shown anywhere in the app yet): a phone-order PIN pad over an
  argon2id-hashed PIN (PHC format, fresh random salt, never stored or logged in plaintext)
  gating locked categories. Hashing runs on the blocking pool, so the deliberately-slow
  verify never janks the UI or the gamepad thread. The module header states the threat model
  plainly: **deterrence, not access control**.
- **Update check** (`update.rs`, `settings.check_updates`, off by default; nothing runs the check
  yet, the setting only records the choice): a check-only probe of
  the GitHub latest-release API compares the newest published tag against the running
  version, caches the answer for the process lifetime (the unauthenticated API allows
  60 req/hr; a manual "check now" bypasses the cache), and never proposes a draft or
  prerelease. Acting on an update is out of scope — OmniDeck tells you, your package manager
  does the rest.
- **Config backup & restore** (backend commands only, no screen calls them yet):
  `backup_config` / `restore_config` write and read sanitized
  TOML snapshots. A restore passes the same `normalize()` gates as a hand-edited file and
  deliberately works *while the live config is broken* — restoring is how you fix that — but
  creating a backup **from** a broken state is refused, so defaults can't be laundered into a
  "good" snapshot. Both paths take the same atomic-write lock as every other config write.
- **`[launch_overrides."<tile-id>"]` — per-tile env and extra args** for tiles launched
  through `launch_command` (custom launchers and catalog apps). Steam titles hand off to the
  Steam client, so their options belong in Steam's own Launch Options. Hand-editable for now
  ("config is king"); an empty map serializes to nothing, so generated configs stay clean.
- **`[input]` config**: `guide_hold_ms` — how long Guide is held to open the overview, clamped
  200–5000 ms (below 200 every tap reads as a hold; above 5000 the hold reads as broken) —
  and `session_hotkeys`, a kill-switch for the `Ctrl+Alt+Home`/`End` global grabs for
  keyboards that need those chords. Both are read once at startup: the input threads park in
  blocking waits, so a change needs a relaunch.
- **`omnideck doctor` and `omnideck logs`** — the support story next to the existing probes.
  `doctor` prints a one-command bug-report bundle: version, session detection, the full
  capability probe, config health, Steam library count, playback stack, and controllers via
  the same gilrs path the app uses — **presence-only for keys and tokens, values never
  printed** — and it is offline on purpose. `logs` lists the rotating log files with sizes
  and tails the newest (`-n N`); `omnideck logs --path` prints just the newest path, for
  `tail -f $(omnideck logs --path)`.
- **`docs/ARCHITECTURE.md`**: the committed 10,000-foot map — process shape, the ts-rs IPC
  contract, config invariants, the three input paths, the session-versus-desktop fork, the
  launch and media stacks, network policy, logging, testing — linked from CONTRIBUTING, with
  every claim re-verified against the tree before it shipped.
- **Durable boot-error panel**: if capability/catalog/config-and-library loading fails at
  startup, a persistent `role="alert"` panel now lists exactly which subsystem(s) failed
  and offers **Retry** (or `F5`) — replacing a 5 s toast that was gone before a couch user
  looked up, and media-load failures that used to be swallowed entirely. Retry re-runs only
  the failed loaders; `config.toml` parse errors move into the same durable panel instead
  of a fleeting toast.
- **Controller-reachable Now Playing transport**: a D-pad/A-navigable overlay (`L1` or `N`,
  only while something's playing) surfaces prev/play-pause/next, Switch, and Close/Dismiss
  for the primary Now Playing card — previously those buttons only responded to a pointer
  or Tab, so a controller on the dashboard couldn't touch media transport at all.
- **A vitest unit-test net for pure frontend logic** (`bun run test`): the first slice
  pulled out of the main page — the shared `clamp` helper and the O(window)
  rail-virtualization math — is now covered by tests, the prerequisite for safely
  decomposing that file further.
- **Playback controls are per-dimension toggles** (`omnideck-toggles.lua`, shipped in the
  generated profile set): one key per dimension instead of a preset profile per
  combination — F4 cycles interpolation (off/smooth/ai/ultra), F5 upscaling quality, F6
  tone smoothing (deband), F3 denoise (composes with interpolation), F2 stretch-to-fill,
  F1 reset, F9 status; every toggle answers on the OSD. The combo-profiles
  (`interpolate-basic-stretched` et al) are gone — four dimensions would have needed 24
  of them. Also fixes the **ultra seek-desync** (couch find: skipping around while
  optical-flow interpolation is active desynced audio *without* the A-V counter
  noticing): the script drops and re-applies the filter around every seek, verified over
  IPC (ultra stays 82.54 fps across seeks).
- **Deck switcher — iOS-style app cards** (`switcher.rs`/`watchdog.rs` + `+page.svelte`):
  a Guide hold (or Ctrl+Alt+Insert) opens a row of cards, one per running app — pick one
  to bring it forward, **Select** (or the card's ✕) to close it, **B/Guide** to dismiss.
  A Guide tap switches between Home and the last app, and `Ctrl+Alt+End` closes everything.
  The backend hides every app when the deck opens (so its overlay shows) and maps just the
  chosen one. Verified end-to-end in the nested harness (`pad-deck`/`pad-pick`).
- **Custom wallpaper is downscaled once, not decoded huge every launch** (`background.rs`):
  a big photo (the couch-test host's was 4000x3000 / 3.9 MB) was loaded as a base64
  `data:` URL — a ~5 MB DOM string plus a 12 MP main-thread decode — which stalled the
  dashboard to 12-18 fps at startup. It's now resized to display size once, cached under
  `~/.cache/omnideck/bg/`, and served over `omnideck://` (measured 4 MB → 761 KB,
  2560x1920). Falls back to the old full-image path if a source can't be prepared.
  `omnideck bgprep <path>` reports the result.
- **navpad — the controller drives launched apps** (`navpad.rs`): a virtual
  keyboard/mouse over `/dev/uinput`, active only while a launched app's window is in
  front (the switcher's visibility ground truth). Dpad/left stick → arrow-key pulses
  with 400 ms/90 ms console repeat, A → left click, B → Esc, X → Enter, Y → Space, right stick → mouse
  pointer (squared response), R2/L2 → left/right mouse button (hold = drag/long-press),
  L1/R1 → scroll wheel. Kernel-level delivery, so it works for any client — Chromium,
  Firefox, mpv, Qt — with zero per-app integration. Everything held is auto-released if
  the app vanishes mid-press. Needs write access to `/dev/uinput`, which the package now
  grants the user at the seat with a udev rule (`60-omnideck-uinput.rules`; the `input`
  group alone does not open it on a stock system); without it the bridge logs once and
  stays off.
- **Silent hidden apps are frozen**: the switcher still keeps hidden apps *running* when
  they're audibly playing (background music stays a feature — checked via the PipeWire
  pulse shim, uncorked streams matched to the launch process group), but silent hidden
  groups get SIGSTOP and are SIGCONTed on re-show; `return_home` CONTs before TERM so
  closing works on frozen apps. Root cause of the 2026-07-09 couch finding:
  a hidden software-rendering PWA kept drawing ~300 W behind the dashboard.
- **Browsers pinned to Xwayland in-session** (`--ozone-platform=x11` for
  Chromium-family): gamescope exports a Wayland socket, and a browser that picks it
  escapes every piece of session machinery (switcher unmap/map, `_NET_WM_PID`
  ownership, navpad focus). Firefox is already pinned via inherited `GDK_BACKEND=x11`.
- **Auto-tuned mpv playback profiles** (`media_profiles.rs`): with a VapourSynth-enabled
  mpv, direct-play now auto-generates and `--include=`s a display-aware profile set under
  `~/.config/omnideck/mpv-profiles/` — GPU upscale/tone-map/deband (`high-quality` +
  `vo=gpu-next`) with F-key–switchable motion interpolation (F4: smooth targets the panel's
  full refresh rate; ultra targets display/2 above 100 Hz AND a per-CPU pixel-rate
  budget of `threads × 12 Mpx/s` — both empirically anchored: full-rate optical flow
  desyncs on a 14700K at 1080p→165, and a 4K source→60 measured 13.5 of 16 cores on a
  7800X3D with easy synthetic motion, so ultra lowers or declines over-budget targets
  instead of drifting; `packaging/bench-profiles.sh` reproduces the measurements on any
  host). The session's real mode (RandR ground truth, e.g. 2560x1440@165)
  is baked into the scripts, because mpv injects `display_fps=0` at filter init and does
  not forward `--display-fps-override` into VapourSynth — this is what un-sticks
  interpolation from the 60 fps fallback on high-refresh panels. Rendered files keep a
  `# omnideck-generated` header; strip it and OmniDeck never rewrites that file. Opt out
  with `[media_server] auto_profiles = false` (or set `mpv_args`, which always wins).
  `omnideck mpvprofiles` renders + reports the set; `packaging/test-profiles.sh`
  validates each filter's output rate headlessly. media_play additionally passes
  `--display-fps-override` from the session mode so mpv's `display-resample` pacing is
  deterministic too. Two `[media_server]` knobs tune the generated set: `display_fps`
  (Hz) bakes an explicit panel rate for daily use *outside* the session — where the RandR
  probe is unavailable and the profiles would otherwise fall back to 60 — and is also
  passed as `--display-fps-override`; `audio_samplerate` (Hz) forces mpv's output rate
  (e.g. `96000` for a fixed-rate DAC / LDAC), left native (bit-perfect) when unset. Both
  default to 0 = off, so nothing changes for configs that don't set them.
- **Jellyfin media library — "play your own 4K media", delivered** (Appendix B of the
  2026-07 review): a **Media Library** tile in Movies & TV opens an in-app browser —
  Continue Watching (with resume %), Latest, and your libraries, drilling
  series → seasons → episodes — and plays through **mpv with a direct stream**
  (hardware decode, no transcode, no browser — the exact `--hwdec` depends on the profile
  path above), wired into the existing watchdog so
  Guide-close and Now Playing just work. Posters are fetched lazily, sniffed, cached
  on disk (the artwork cache above: 200 MB, least recently used goes first) and served
  over the rooted `omnideck://` protocol. Configure
  via `[media_server]` in config.toml — or don't: an existing **jellyfin-mpv-shim pairing
  is adopted automatically** (server + token), so a shim user gets a working library with
  zero setup. The token never reaches the webview or the logs. `omnideck mediasrv`
  probes the whole path (sections, browse, poster, one byte of the stream) headlessly.
  `[media_server] mpv_args` passes extra flags to the direct-play mpv (e.g. `--include=`
  an existing jellyfin-mpv-shim profile set for VapourSynth interpolation/denoise); when
  set, OmniDeck's own `--hwdec` default steps aside so the profile's `auto-copy`
  (required by VapourSynth filters) isn't overridden from the command line.
- **AUR packaging, validated in CI**: corrected `PKGBUILD` (release tarball + `b2sums`,
  full hicolor icon set, `.install` post-install hint, `StartupWMClass`, `options=(!lto)`),
  committed `.SRCINFO`, and a `packaging.yml` workflow that lints (`namcap`), checks
  `.SRCINFO` sync, and builds the package in a clean Arch container.
- **Supply-chain CI**: `cargo-deny` (advisories / licenses / bans / sources, `deny.toml`)
  and `cargo-audit` (RustSec) jobs; a version-sync job keeps all five version sources
  agreeing (`Cargo.toml`, `tauri.conf.json`, `PKGBUILD`, `package.json`, `Cargo.lock`).
- **`omnideck://` asset protocol**: Steam library art and SteamGridDB capsules are served
  as plain URLs from one canonicalize-and-allowlist chokepoint instead of base64 `data:`
  URLs pinned in webview state — a large-memory win on big libraries.
- **Event-driven Now Playing (zbus MPRIS)**: a session-bus watcher pushes `media-changed`
  events the moment a player changes track/state. Replaces the 4 s `playerctl` poll;
  `playerctl` is no longer needed at runtime. Media keys (play/pause/next/previous) go
  over D-Bus too.
- **Virtualized XMB rail**: only the rows around the focus are rendered (offset-preserving
  spacer), so navigation cost is constant regardless of library size, and game art loads
  just ahead of visibility instead of all at once at startup.
- **Proper CLI** (clap): `omnideck probe | scan | config | catalog | gridart <appid> |
  media | mediasrv | mpvprofiles`, plus `--help`/`--version`; unknown flags are rejected
  instead of ignored.
- **Generated IPC types** (ts-rs): the TypeScript side of the Rust↔JS contract is generated
  from the Rust structs into `src/lib/bindings/`; CI fails if they drift, so a Rust field
  rename breaks the build instead of silently becoming `undefined` in the frontend.
- **App switcher** (session): switching no longer kills the launched app — it hides it
  (gamescope refocuses OmniDeck) and brings it back on the next switch, process and audio
  intact. Console-style bindings: **Guide press / `Ctrl+Alt+Home`** = switch,
  **Guide hold (≥ 0.8 s)** = the app overview, **`Ctrl+Alt+End`** = close and return. The chords are global X
  grabs (work while the app owns keyboard focus — the keyboard twin of the Guide button,
  which reads evdev directly). Born from the first real M2 hardware session runs, recorded
  in `packaging/M2-RESULTS.md`.
- **Launched Qt/KDE apps follow your KDE theme** (session): children get
  `XDG_CURRENT_DESKTOP=KDE` + `QT_QPA_PLATFORMTHEME=kde` so System Settings & friends load
  plasma-integration and render with your color scheme (dark mode included) instead of
  falling back to light Fusion.
- **First-run wizard & a11y baseline**: dialog semantics (`role="dialog"`, focus
  management), keyboard-focusable rows, `:focus-visible` rings, `aria-label`s on icon
  buttons, `prefers-reduced-motion` support, footer contrast fix.
- **Session display-mode override**: the generated `omnideck-session` launcher sources
  `~/.config/omnideck/session.conf` (`GAMESCOPE_FLAGS="-W 2560 -H 1440 -r 165 -O DP-3"`)
  so high-refresh panels aren't stuck at the EDID-preferred 60 Hz, and enables
  `--adaptive-sync` (VRR) by default.
- **File logging** (`tracing`): everything that used to go only to stderr now also lands in
  a daily-rotating file under `$XDG_STATE_HOME/omnideck/` (default
  `~/.local/state/omnideck/omnideck.<date>.log`, 7 days kept), including panics — so a
  broken gamescope session can be debugged after logging back into the desktop instead of
  via display-manager log forensics. `RUST_LOG` filters both sinks (default `info`).
- **Config error surfacing**: a `config.toml` that fails to parse now shows a toast with
  the parse error ("using defaults until fixed") instead of silently reverting — and the
  app **refuses to overwrite** the broken file until it's fixed.
- **Live wallpaper — the wave** (Settings → Background → Live wallpaper): PSP-style
  accent-tinted ribbons drifting under the rail. Half-resolution canvas at ~24 fps,
  paused while hidden, a single static frame under `prefers-reduced-motion`. Default on;
  one toggle off.
- **Ambient music** (Settings → Sound → Ambient music, off by default): a synthesized
  slowly-breathing pad — four soft partials over a root that glides between neighbouring
  keys every ~35 s behind a sweeping lowpass. No audio assets, whisper-quiet by design,
  volume row appears when enabled.
- **Session display-mode ground truth**: at session startup the app logs the mode
  gamescope actually set (via its Xwayland RandR) — `session display mode: 2560x1440 @
  165 Hz` — because the UI fps meter cannot prove it: WebKitGTK's software-compositing
  frame clock paces rAF at ~60 regardless of the panel (the meter's 100/240 "highs" are
  burst-frame noise). The generated session launcher also keeps gamescope's own output in
  `$XDG_STATE_HOME/omnideck/gamescope-session.log` (one previous session retained);
  re-run `install-session.sh` to pick that up.
- **Automated session pre-flight** (`packaging/test-session.sh`): boots OmniDeck in a
  *nested* gamescope on the desktop and drives the real input paths end to end — first
  paint, `Ctrl+Alt+Home/End` chords (X grabs), and the gamepad Guide short-press/hold via
  a virtual uinput pad (`examples/virtual-pad.rs`) — so switcher/hotkey regressions are
  caught without logging out. Uses an env-gated FIFO test hook (`OMNIDECK_TEST_CONTROL`,
  inert in production) to launch a deterministic stub client (`examples/x11-stub.rs`)
  through the real watchdog-owned launch path. Bare metal still owns: display mode,
  real Steam launch/return, suspend, SDDM login (see `M2-SESSION-TEST.md` §0.5).

### Changed
- **Films start with the audio track and the subtitles from your Jellyfin settings**, or with what you
  chose for that film the last time. mpv's own rules decided until now, and a Japanese film with
  English subtitles that are not marked as default had none. What you change while watching an episode
  (audio, subtitles, and the picture options on `F2` to `F6`) holds for the other episodes of the show
  until OmniDeck is restarted.
- **A film started from the beginning starts there**, also with `save-position-on-quit` in your own
  `mpv.conf`: mpv's place from the last time came first.
- **The Waves wallpaper is a still image where the webview paints on the CPU** (NVIDIA without
  `OMNIDECK_GPU_COMPOSITING=1`, or no GPU). Drifting there cost 1-3 CPU cores for as long as the
  deck was on screen. With GPU compositing it still drifts.
- **Smaller binary**: release builds are stripped (30 MB -> 21.4 MB), and the AUR package also
  uses ThinLTO (18.2 MB).
- **Privacy: no network call you didn't ask for.** Web-tile icon fetching is now opt-in
  (`settings.fetch_remote_icons`, default off; Settings → Privacy → *Fetch site icons*) and
  the Google s2 favicon fallback is gone — with it on, only DuckDuckGo's icon service and the
  site itself are asked. With fetching off, previously cached icons still show and no request
  (not even DNS) is made; turning it off also cancels lookups already in progress, so no
  further request goes out and nothing they fetched is kept. The update-check opt-in
  (`check_updates`) now defaults to off; a config that already says `check_updates = true`
  keeps it (nothing in the app runs the check automatically yet). The README's new
  **Privacy** section lists every outbound connection OmniDeck can make.
- **One input router instead of three, and `+page.svelte` is being decomposed**: the three
  parallel input paths (keyboard `if`-chain, gamepad `if`-chain, stick handling) collapse
  into a single ordered `OVERLAYS` roster where each entry declares `open()` plus its
  `key`/`pad`/`stickX`/`stickY` handlers, and `anyModal` derives from the roster instead of a
  hand-maintained 11-term boolean that had to be kept in sync in three places. Alongside it,
  the deck switcher (`DeckSwitcher.svelte`), the Jellyfin browse state
  (`medianav.svelte.ts`, a `MediaNav` class) and the add-launcher form
  (`LauncherForm.svelte`) moved out of the page, which keeps what is genuinely page-level:
  input routing, the status toast, the Now Playing cards, and error reporting.
- **The Settings column is table-driven**: four string-key dispatchers (read / adjust / cycle
  / numeric-and-text setters) collapse into one pass over a typed `SettingDef` table
  (`settings-defs.ts`). Behaviour-preserving — same display values, same steps, same
  visibility rules — but a new setting is now a table row instead of an edit in four
  `switch` statements.
- **App icons load in a window, like game art**: icon fetching fired for every app tile at
  mount (O(library)); it now follows visibility. Focus clamps became `$derived` instead of
  write-back `$effect`s, removing a class of effect-ordering surprise, and the
  custom-launcher command box splits argv **quote-aware** (`argv.ts`) instead of on
  whitespace — a quoted path with spaces now survives, and an unbalanced quote is an error
  rather than a mangled launch.
- **The switcher shares one pooled X11 connection** across its entry points: navpad polls
  "is a launched app visible?" ~3×/s for the whole session, and each poll used to pay a fresh
  connect and auth handshake. A cheap liveness round-trip on reuse reconnects transparently
  if the server went away. The hotkey thread deliberately keeps its own connection — it parks
  in `wait_for_event`, which would wedge anything sharing it.
- **Configuring Jellyfin takes effect without a restart**: the resolved server moved from a
  process-lifetime `OnceLock` to an invalidatable cache, invalidated after every config save
  — including a restored backup that changes `[media_server]`. Resolution stays lazy. The
  config file also now carries a `config_version` stamp, so a future shape change has a
  migration hook to hang off.
- **Config saves and the deck/media/background commands run off the UI thread**: a shared
  `blocking()` helper carries their fsyncs/blocking work on the async runtime's blocking
  pool instead of the main thread. Media-library sections now fetch concurrently
  (`tokio::join!`, ~4 serial LAN round-trips → ~1). The hardware capability probe is
  memoized (it scanned `/dev/dri`/PCI/Vulkan ICDs/`PATH` on every `media_play`/launch/boot
  call; now once per process).
- The ts-rs binding-drift check now also catches newly-*added* generated files, not just
  changed ones — closes the gap that let a binding ship uncommitted while CI stayed green.
- Frontend styling now resolves through a small `surface`/`text`/`border` CSS
  custom-property token system instead of raw hex repeated across components (34
  references, 5 components) — a pure refactor; rendering is byte-identical today.
- The app window/title now says "OmniDeck" (was the SvelteKit starter default), with dark
  `color-scheme`/`theme-color` so shell chrome matches the UI.
- **Controller click is A/cross, not R2** (navpad): the right stick is the primary pointer,
  so A now left-clicks where it is (what the user expects). Enter moved to X, play/pause to
  Y. R2/L2 still click too (for hold/drag).
- **Hidden apps only stay running while audibly playing** — the switcher's silence check now
  matches an audio stream to its launch app by process *ancestry*, not exact group, so an
  Electron app's `setsid`'d audio child is found; Feishin no longer gets frozen mid-song.
- **Browsers in-session get `--force-device-scale-factor=1`** so a Chromium PWA fills the
  panel instead of rendering into a corner/half (Xwayland HiDPI auto-scale — the
  couch-test "PWA on the left half").
- **`OMNIDECK_WEBKIT_DMABUF=1` escape hatch** (gpu.rs): keeps WebKitGTK's zero-copy dmabuf
  renderer ON on NVIDIA instead of the blank-screen workaround that also caps smoothness
  (~78 fps). Opt-in per driver — the fast path to a truly 165 Hz dashboard where a newer
  driver renders it correctly.
- **PSP-clean chrome pass**: the footer hint wall is gone — diagnostics left, three hints
  right, and the full keyboard/controller reference lives in a **Help overlay** (`?` /
  `F1`, footer button; the wizard mentions it). **Settings** is grouped into sections
  (Appearance / Background / Home & Library / Sound / Search / Launchers) with header
  rows the navigation skips. **Search** dims the on-screen keyboard while a physical
  keyboard is typing (back on D-pad touch) and says when only the web row is left.
  **Emoji chrome is gone**: category rail, header buttons, and the power menu use a
  monochrome stroke-glyph set (`$lib/icons.ts`); app tiles keep their fetched brand
  icons. Modals cap at 94 % of the (safe) screen and scroll instead of overflowing at large
  UI scales.
- **NVIDIA/WebKitGTK workarounds are now session-aware** (2026 behavior): dmabuf renderer
  disabled on X11/gamescope; `__NV_DISABLE_EXPLICIT_SYNC=1` on Wayland (keeps the
  hardware-accelerated path); `GDK_BACKEND=x11` is no longer forced on Wayland desktops.
- **The gamescope session runs plain gamescope** — `gamescope-session-plus` is not used or
  required; docs, capability diagnostics, and `install-session.sh` (now always installs to
  `/usr/local/share/wayland-sessions`) agree.
- Settings changes apply through fine-grained mutation (`patchSettings`) — no more
  whole-config rebuild (and background-image refetch) on every nudge.
- Power actions report polkit denials as a visible error toast instead of silently doing
  nothing; "Exit" is labeled "Log out" inside a session.
- Shared HTTP client with real timeouts (connect 5 s / read 10 s / total 15 s) — a hung
  CDN or captive portal can no longer wedge art/icon fetches or the `gridart` CLI.
- SteamGridDB art cache is capped at 100 MB (oldest evicted; refetches on demand).
- Custom launchers de-duplicate their ids with a numeric suffix instead of silently
  overwriting a same-named entry; empty/symbol-only names are rejected.

### Fixed
- **Settings and dialogs:** Escape and Circle/B leave a text or number field without saving what was typed. The
  form for an own launcher stays open, and says what is missing, instead of throwing the input away. A search
  address typed for SearXNG is back after going once round the providers. Help opens in front of the Media
  Library, and while a dialog is open, Tab and Space no longer reach the tiles behind it.
- **Late answers no longer undo something newer:** an app that ends at once leaves no card behind, one that
  has ended does not come back in the overview, and a wallpaper that was removed stays away. A held direction
  stops when its pad goes away while the screen is dimmed. An id that is twice in the settings file no longer
  leaves a whole category empty.
- **A player frozen with its app no longer plays on** (`mpris.rs`): a hidden app without sound is
  stopped (SIGSTOP), so its player sends nothing more. If its last word was "Playing", the Now
  Playing card kept playing on Home, its bars kept moving, and the screensaver never came. A
  stopped player now counts as paused, and the page hears about it within 2 s. The buttons act on
  the player that the card shows.
- **The screensaver still comes when the clock is set back** (time sync after boot, or Windows on the same
  machine). It stayed away, or its clock stood still, for as long as the step was.
- **The phone remote and the sleep timer reach a film from the Media Library.** Play/pause on the
  phone went past the film and started the music player behind it, stop did nothing, and the sleep
  timer let the film play on. Next and previous jump between chapters.
- **A film from the Media Library waits while Home or the overview is in front.** It has sound, so it
  went on like music does, and that part was missed. It goes on when it is in front again, unless it
  was paused by hand.
- **A pointer that only rests there picks nothing.** When the overview, Now Playing's buttons, an
  information sheet or the Power menu opened under a mouse pointer, that spot was selected: over a
  card's Close, A closed the game instead of opening it. Hover now needs a real move, as it
  already did in the lists.
- **A click that wakes a dimmed screen only wakes it.** It also started the tile under the pointer;
  a turn of the wheel moved the cursor.
- **One player that hangs no longer stops Now Playing for all the others.** The card kept the song of a player
  that was long gone, and a new one did not appear. What a player says while it is still starting counts too.
- **Now Playing means the right player** when there are several: a player without a title, or one that has
  stopped, no longer takes the card and the buttons from the song that plays or is paused, and music behind a
  film no longer takes them with its next song or a change of its volume. A player without a title (a radio
  stream) keeps the screen on while it plays, and its card has the player's name. playerctl's helper
  (`playerctld`), which only repeats another player, is left out.
- **Play works for a paused music app behind Home**, on its card, with L1 and from the phone. OmniDeck puts
  a silent app to sleep there, so the button did nothing for two seconds and then failed. It now wakes the app,
  which stays in the background.
- **Music that plays always has a card.** With three apps opened after it the card was gone, and L1 could not
  reach pause or next. Song and artist have a space between them again.
- **One music app plays at a time.** When an app that OmniDeck opened starts to play, the others that it
  opened are paused; before, two played over each other. Every open music app keeps its card, with its own
  song and its own Play, also with more than three things open, so Play on a paused card changes over. A
  paused card says "Paused". A film from the Media Library that starts or goes on pauses the music too.
  Players that OmniDeck did not open are left alone.
  A player that does not listen (a live stream) is told once, not without an end, and closing an app that
  sleeps behind Home no longer stops the music.
- **That holds for two web apps too**, such as Spotify and YouTube in one browser: the page that starts last
  plays, the other one is paused. The browser does this itself; OmniDeck starts it with an option, in the
  gamescope session only, and keeps a feature list of your own in the browser's flags file. The song and its
  buttons are only on the card of the page that plays. Web music behind a cloud game plays on.
- **Each song is on the card of its own app.** With two music or video apps open, both cards showed the song
  of the one that played, and so did an app's card for a player that OmniDeck had not opened. The buttons of a
  card reach its own player, also after another one has started.
- **An app or web page that takes long to come up opens once,** also when its tile is pressed again meanwhile.
  Each press after the first 1.5 seconds started one more copy, or one more browser window of the same page.
- **Apps whose program name has long non-English words** can be paused and closed from the overview.
  Linux cuts the name after 15 bytes, and OmniDeck could not read one that was cut inside a letter.
- **A hanging helper behind a wrapper script** (a custom `mpv` or `pactl` on PATH) can no longer hold up
  playback or the PS button past the time limit; it is ended together with the script.
- Starting a Steam game or opening its properties no longer leaves a dead process entry behind.
- A `flatpak` that hangs no longer leaves a blank screen at the start.
- **Media server trouble in plain words**: the message showed the whole request address instead
  of a reason ("can't connect", "no answer in time", the HTTP status). The address is in the log.
  A film that the player cannot open now says so; before, Home came back without a word.
- **An app that fails right at its start** now says so ("Heroic stopped right after its start").
  Before, nothing at all happened on the screen, as if the press had not counted. The same for a
  Lutris or Heroic game that its launcher cannot start, for example because its files are gone.
- **The buttons of the phone remote stay where they are** when the next song has a long title.
- **Closing a game from the couch.** In the overview, Down selects the Close under a card and the
  bottom button presses it. It is part of the card and names its app ("Close ELDEN RING"), and turns
  the card red while it is selected; before, only Select/Create closed, which not every pad or stream sends.
  Close no longer has a ✕ on it, the PlayStation button that opens the card. On the Now Playing
  card the ✕ now closes ("Close & return", also for a Steam game) and an arrow hides the card: the
  ✕ only hid it, and the game stayed open behind Home.
- **A game that is still closing is not paused.** Closed, and Home opened from another app within the next
  seconds, it was stopped in the middle of saving, and then ended. Now it gets the 5 seconds.
- **A game that is still closing does not come back.** Until it has saved and gone (5 seconds at
  most, then it is ended), Back in the overview and a Guide tap stay on Home, and its tile waits
  and then starts it anew instead of showing the old one just before it ended.
- **Web tiles have a card each in the overview.** They share one browser, and it had one card, with
  the name of the tile that was opened first: opening "Hulu" brought up Jellyfin, and Jellyfin or a
  plain browser tile was not listed at all. Each card now shows and closes its own window, the rest
  of the browser stays, and the corner cards last as long as their window. Not with Firefox, whose
  windows do not say which page they were opened for.
- The log says what was chosen in the overview.
- **The controller while an app is in front**: leaving an app with the right stick held no longer
  makes the pointer drift by itself in the next app; a controller that disconnects mid-press no
  longer leaves arrow presses, a mouse button or the pointer running; and a press on the phone
  remote no longer starts the tile on the dashboard hidden behind the app. The phone says why
  instead.
- **The phone remote's light goes red within seconds when the TV is off**; it stayed green for as
  long as the browser waited.
- **On a normal desktop a game's button presses no longer operate OmniDeck behind it.** As a
  desktop window OmniDeck listens to the controller only while it has the focus.
- **`[launch_overrides]` works for app tiles.** Extra arguments and environment were only applied to
  imported games. The key is the tile's `id`, as in `[launch_overrides.retroarch]`.
- **A typo on a token line of `config.toml`** no longer writes the token to the log.
- **Search engine and search address agree.** `search_mode = "google"` alone in `config.toml` still
  searched with DuckDuckGo, and an own `search_provider` without a mode (as 0.1.0 wrote it) was
  shown as DuckDuckGo in Settings.
- **A linked `config.toml` whose target is missing** (a dotfiles folder that is not mounted yet) is
  reported, and no longer replaced by a new default file.
- **Small mistakes in `config.toml` no longer break the dashboard.** Two tiles with the same `id`
  left it at "Loading…" for good; a tile with the id of a Steam game, or a favorite listed twice,
  froze a row; a tile with a misspelled category was nowhere to be found. `icon` and `accent` can
  be left out, and the message about an unreadable file says what is wrong with it.
- **`omnideck logs` after midnight** shows the last log of the app again, not an empty file that the
  command itself had just started. Subcommands no longer write to the log files.
- **The screensaver's art stage no longer keeps a core busy.** Its slow accent drift was a
  full-screen gradient repainted every frame; where the deck paints in software (the default on
  NVIDIA) that cost a whole core at 4K for the whole stage (3 to 10 minutes of every idle
  spell). It now moves in one-second steps along the same path: about 4 % of a core instead
  of 100 %. The Now Playing card's equalizer bars, which cost ~20 % of a core for as long as
  music played, now move in three steps per beat.
- **Open web tiles are recognised again** (`proc::cmdline_args`): Chromium can rewrite its own
  command line with spaces instead of NUL bytes (seen with Brave 1.101.67). OmniDeck then did not
  see which page a browser shows: a second streaming tile hung for 20 s and closed the first,
  pressing an open tile opened it twice, and the pad did not drive cloud-gaming pages.
- Toasts keep their size on a 4K screen.
- **Tiles, imported games and films are no longer at risk of being killed about nine seconds after they
  start.** They were started from a worker thread that ends when idle, and Linux then ends every
  program that asked to go down with its parent (gamescope's launch helper does). Everything the
  user launches now starts from one thread that lasts as long as OmniDeck.
- **The session installer** takes a relative path to the binary (it wrote it as it was, and the session went
  straight back to the login screen), works with a strict umask, and also makes the entry show up in LightDM
  and ly. The Arch package says on an upgrade that the session files need a new run, on removal how to
  delete them, and on install or upgrade when the session still starts a build from a checkout. A session
  launcher from before 0.2.0 gets a plain warning: it can stay on a black screen after a crash.
- The README asks for Rust 1.89, which the dependencies need. It said 1.80.
- **Guide on Home with no app open** no longer shows the red "Couldn't switch app". It says
  "No app is open"; the error is left for an open app that would not come forward.
- **The overview starts on the app you came from**, also right after that app was started from its
  tile. The card before it was selected, so Close (Select) ended another app than the one in use.
- **Back in the overview after closing the app you came from** goes Home at once. With other apps open
  it said "Couldn't restore the previous app" until the last process of the closed one was gone.
- **One `[[apps]]` entry without an `id`** no longer makes the whole `config.toml` unreadable (and
  every setting fall back to its default). The id is made from the name. The README's example
  lacked one; it has it now, and a test loads the example as written.
- **The tile of a running Lutris or Heroic game brings it back** when the launcher itself was open
  before. Until now every press started the same game a second time, next to the paused one. With
  two such games open, the tile of one brought up the other. Pressed again while the game is still
  starting (up to a minute), the tile no longer starts it twice. Tiles you made yourself for such a
  game (`lutris lutris:rungameid/5`) work the same way, and show the game as running. So do your own
  tiles for a Steam game (`steam steam://rungameid/570`), which asked Steam to start it again.
- **`packaging/test-session.sh` no longer types into the desktop**: OmniDeck's virtual keyboard and
  mouse are real input devices, so while the test's pad drove the stub app their keys went to
  whichever desktop window had focus. `OMNIDECK_NAVPAD=0` keeps them off, and the test sets it.
- **A link or file that an app opens reaches the browser behind Home**: the browser was stopped there and could
  not take it. After 20 seconds it was killed, with all its tabs, and a new one came up. It is now woken
  and comes in front at once, and the app that opened the link stays awake for the answer. Also when
  the browser was updated while it was open.
- **Coming back from a Steam game no longer lands on a blanked screen**: the screensaver heard
  nothing while a game was in front and counted the whole session as idle. A game exiting, the
  Guide button, window focus and a resume from suspend now reset it, and a pad press on a dimmed
  or blanked screen only wakes it. Before, that press also launched the focused tile.
- **The tile of a Steam game works right after the game has ended.** For up to three seconds it
  did nothing, because OmniDeck was still making sure that the game was gone.
- **The media library works with Jellyfin 12**: OmniDeck logged in with `X-Emby-Token`, which
  Jellyfin 12 refuses by default, so the library, posters, watched marks and playback all got a
  401. It now sends `Authorization: MediaBrowser Token="…"`, which 10.x accepts too.
- **A Jellyfin API key works**: a key belongs to no user, so `[media_server]` has a new `user_id`
  for it. Without one, the error now says so instead of a bare HTTP 400.
- **Pictures that could not be fetched come back by themselves.** A poster, cover or site icon that was asked
  for while the network or the media server was away stayed blank until OmniDeck was started again. A disk that
  was full for a moment left half an icon behind for good.
- **The Media Library works at the first press after sleep.** The server had closed the kept connections
  meanwhile, and the first request on each of them failed: a folder, a film, a watched mark.
- **The session bus can end without OmniDeck.** When D-Bus crashed or was restarted, OmniDeck ended too, in the
  console session with the open app and gamescope.
- **The background music no longer freezes the page** when the sound service (PipeWire) ends or hangs just
  after an app was opened.
- Reading Lutris' library with little room in `/tmp` no longer fills the rest of it with pieces of the copy.
- **A film stands still when PS is pressed on a window of Steam's** (a survey, news, a sign-in) that came up
  over it. It played on behind Home, and an app was not paused. The same under a game that an open Lutris or Heroic brought up later.
- **When memory runs out, an app ends and not the whole session.** Everything in it was equally likely to be
  ended, Xwayland too, and then the menu and all other apps were gone with it.
- **The cards of open apps are back on Home** after the menu's own page had crashed and was loaded again.
- **A game that needs long to start has its card all the same.** With an update first, or on a slow machine, a
  game from Steam, Lutris or Heroic came up after OmniDeck had stopped waiting for it: it had no card, and
  closing everything left it running. OmniDeck now looks for it for an hour; its tile stays free meanwhile.
- **PS pressed again because nothing happened still goes Home.** When the page stood still for some seconds, both
  presses came at once and the second took back the first.
- **A program that loads for longer than 15 seconds starts once**, however often its tile is pressed. Each press
  after that started one more copy.
- **On a slow disk an app no longer waits for the last save before it starts.** Every start saves what was used
  last, and while a hard disk was busy (Steam downloading) the next app came many seconds later.
- Restoring a backup over a settings file that does not parse keeps the PIN and the pairings in it, and a
  `nan` in that file counts as not set.
- **Home comes back when its page crashes or hangs**: WebKit draws the page in a process of its
  own. When that died, Home kept its last picture and nothing worked any more, Guide neither: who
  was in an app stayed there until the session was restarted. The page is loaded again now, at
  once after a crash, and after 8 seconds without an answer to a Guide press. The part that reads the
  controller starts again too if it ever fails, and an error of the page is written to the log
  (`omnideck logs`), where before nothing of it was left.
- **A Jellyfin behind an http to https redirect works**: redirects on the same host are followed
  with the login, for marking as watched as well. A redirect to another host, or from https down
  to http, is refused, so the login never goes there.
- **Subtitle files next to a film are there in mpv.** Only the subtitles inside the video file were
  offered; an `.srt`, `.ass` or `.vtt` beside it was missing. They are in mpv's subtitle list now,
  with their name and language, and the one your Jellyfin settings ask for is switched on.
- **Interpolation (`F4`) and denoise (`F3`) work again with mpv 0.42 on Arch.** mpv found
  VapourSynth through a link, VapourSynth did not recognise itself under that path, and every filter
  failed. OmniDeck names the real file to every mpv it starts.
- **Smooth interpolation (`F4`) can keep up with 1440p and 4K films.** At 4K it needed almost twice
  the time there is, so the film stuttered. It now does less work per picture there and aims for a rate
  the CPU can hold, 72 Hz on a 144 Hz display. Where not even twice the film's rate is possible, the
  film plays as it is. Up to 1080p nothing changes.
- **A tile without an `id` keeps its star** when another tile of the same name is removed: it was
  called `kodi-2` before and `kodi` after the next start.
- **Switching interpolation or denoise off no longer stops the picture for 3 to 6 seconds** (`F1`, or
  `F4` and `F3` until they are off), nor does going on to the next mode with several quick presses. The
  sound went on and the picture waited for it.
- **A Steam game that hangs can be closed from its card.** It could be deaf to the first Close while
  Steam's own wrapper ended, and then it had no card any more and stayed on screen. Now the card
  stays, and a second Close ends the game, as with every other app.
- **Skipping while interpolating goes on at once, in sync.** With `smooth` and `ultra` the picture
  stood still after a skip, for up to 4 seconds, longer at 4K. With `ai`, a jump to an exact place (a
  click on the seek bar, a chapter) left the picture seconds ahead of the sound.
- **No black flash any more** after `F4` or a skip with `smooth` and `ultra`: the first two pictures
  were black each time.
- **Denoise and interpolation together keep the sound.** With both on (`F3` and `F4`) picture and sound
  drifted apart, by up to a second a minute. The same happened, more strongly, in videos whose picture
  rate changes, like many from phones.
- **A video with very few pictures per second no longer ends the player** when interpolation is
  switched on for it on a fast display.
- **A media library that fails to open says why**, not just "Media library".
- **Media library browsing keeps your place**: Back returns to the row you opened (it went to the
  top), a folder that answers late no longer pulls you back into it after Back or reopens over a
  library opened again, a list read while a film was being marked watched no longer brings back
  its old resume point, folders show all their items (they stopped at 500), and a pinned Media
  Library tile shows on Home.
- **Exit asks first**: the power menu opens on "Exit OmniDeck" / "Log out", so a double tap on
  Power ended the session. It now has the same confirm step as Restart and Shut down.
- **Adaptive sync comes back on in games**: with a game in front, gamescope 3.17 rewrites its focus
  properties on every frame, so the watcher never saw the 250 ms of quiet it waited for and VRR
  stayed off for the whole game. It now waits one second at most.
- **A failed `gamescopectl` call no longer leaves VRR off for a whole game**: the result is
  tracked as unknown and sent again, with up to three immediate retries when turning VRR back on.
- **A Steam game in two library folders** (a copied folder, a drive shared with another PC) no longer
  leaves the dashboard empty and frozen.
- **Covers of Steam games**: the cover Steam has on disk is used under its older file name too
  (`library_600x900.jpg`), which is what most games have. They showed the wide header or were
  downloaded from SteamGridDB.
- **A failed cover download** is no longer saved as the cover. One that was saved by an earlier
  version is downloaded again.
- **Games with "Proton" in their title** are no longer hidden as Steam tools.
- **A game installed while OmniDeck runs** (in Big Picture, Lutris, Heroic) shows up when you come
  back to OmniDeck, and one you removed goes away. It took a restart before. `omnideck doctor`
  now says why games are missing, such as a library drive that is not mounted.
- A drive with Steam games that does not answer (a network drive that is gone) no longer empties the
  whole Games list. The games of the other drives show, and its own come back by themselves.
- **Native and Flatpak Lutris side by side**: games were matched by `games.id`, a row number
  private to each database, so different games hid each other. Flatpak games are now
  `lutris:flatpak-<id>` (favorites pinned on a Flatpak Lutris game need re-pinning), and only a
  game with the same slug and directory in both is listed once.
- **Heroic games have a "last played"** (from Heroic's `store/timestamp.json`), so they show up
  in Home recents and sort by recency.
- **Saving no longer undoes your own edits to config.toml**: every save, including the automatic
  one on each app launch, rewrote the file from memory. That removed comments, unknown keys and
  values OmniDeck does not accept, and put back old settings, tiles and favorites over edits made
  while it ran, or defaults after a broken file was repaired. A save now changes only the keys it
  is about, in the file's own text (new direct dependency `toml_edit`, already used by `toml`).
- **Lutris import**: games hidden in Lutris 0.5.16 and older stay hidden, and a library read while
  Lutris is writing is rolled back to its last saved state instead of coming up short.
- **Heroic import**: games installed with standalone legendary are only listed for a Heroic old
  enough to launch them.
- **SteamGridDB art by title**: a new Lutris game no longer inherits the cover of a removed one
  that had the same id, and a title without a box is not looked up again every session. The
  privacy table in the README now says that these titles are sent.
- **Boot**: the library scan no longer runs on the window's main thread.
- **Pad**: a controller that disconnects with a direction held no longer scrolls forever, and
  opening Now Playing stops a held direction.
- **Guide works in every app and game**: in Flatpak apps, in Lutris games run through umu, in
  windows that state no process id, and in apps opened by a script that then ends, Guide did
  nothing and there was no way Home without a keyboard. A window's app is now looked up at the X
  server instead of taken from the window. Over a window OmniDeck did not open, Guide goes Home
  and the next tap goes back. An app counts as running for as long as it has a window, so its
  card and "Close" stay too.
- **Guide reaches Home while a Steam game runs**: it did nothing in the game, in any app opened
  while a game was running, and for two minutes after a Steam launch that failed. Home now comes
  up over the game. The next tap goes back, the overview has a card for the game (also for one
  started from Big Picture) with a working "Close", and pressing the tile of a running game
  brings it back instead of doing nothing. If Steam answers the same
  press by opening Big Picture, that is undone once, as it already was without a game. OmniDeck
  still never takes the screen from a game by itself.
- **An app that hangs can be closed from the couch**: "Close" on its card a second time, a few
  seconds after the first, ends it for good. Before, an app that ignored the request could never
  be closed.
- **Log out, restart and shut down close what is open first**, and say so before. A game that waits
  behind Home is asked to close, so it can save. Until now it was cut off with the session, a
  Windows game without any warning. An app that does not answer holds this up for 10 seconds at
  most. If the system refuses to restart or shut down, nothing is closed.
- **A game is paused while Home is in front of it**, a second after you left it: a Steam game, one from
  Lutris or Heroic, and a `games` tile. All of it stands still, sound too, and goes on when you come back
  or close it. One that is just quitting is left to finish.
  A game that is played online loses its connection if you stay away for long. Not paused:
  Moonlight, Steam Link and web pages, which only show a game that runs somewhere else.
- **Windows games that minimise themselves come back** (older ones, with Direct3D 9 in exclusive
  fullscreen): with gamescope 3.17.3, Guide showed Home and the way back failed, Home was in front again
  at once. With 3.17.0, Guide did nothing in such a game from Lutris, Heroic or a `games` tile. Both work
  now, for Wine and Proton.
- **Guide in an app that came up over the overview**: opening the overview while an app was still
  loading left it open under that app. The next tap only closed it, unseen, and a hold did nothing.
- **Closing a game lets it save**: a Windows game, from Steam, Lutris, Heroic or a `games` tile,
  was ended at once by the signal OmniDeck sent, without hearing of it. Its window is now asked
  to close first, and only what is still there after 5 seconds is ended. That includes the game
  of a Lutris or Heroic that is open as an app, when the launcher's own card is closed, and a
  Windows game that Lutris runs in a session of its own, which the signal did not reach. A game
  there whose window cannot be asked is ended with its launcher, and no longer runs on unseen.
- **A browser closed while paused behind Home quits cleanly**: it got the signal to quit twice.
  Chromium saves on the first and dies on the second, and in half of the cases the second won.
- **The controller no longer types into games**: in `games` tiles and imported games, which read
  the controller themselves, the sticks and buttons also arrived as arrow keys and mouse. The
  windows of Lutris and Heroic themselves and web tiles still get them.
- **Keyboard and mouse**: an idle controller no longer dims the screen under someone typing, and
  the first Enter on Home after an app was open works. It was taken for the auto-repeat of the
  Enter that had opened the app.
- **A Lutris or Heroic game that ends goes back to Home**, also when Guide brought it back before.
  The launcher's own window came back with the game then, and was in front once the game had gone.
  Another game of that launcher, paused behind Home, stays paused after it, and still gets to save
  when it is closed there.
- **VRR**: a tile without a `category` that shows under Games counts as a game, and if the focus
  watcher loses its X connection VRR is turned back on while it reconnects.
- **Play/Pause in the Now Playing controls stays Play/Pause**: when the music stopped by itself,
  the button under the cursor became "Close & return", and the next press closed every app. When
  paused music was not started by OmniDeck, the controls vanished and the next press started the
  tile behind them. The controls now stay on what they were opened for until you close them, and
  L1 also opens them for paused music, so the pad can resume it.
- **Explicit close ends a running Steam game**: Steam launches never sat in the launcher's own
  process-group registry (the `steam://rungameid` leader exits at once; the game lives under
  Steam's reaper), so the close-all (`Ctrl+Alt+End`, "Close & return") signalled every owned app
  and left the game — the app the couch launches most — untouched. `return_home` now also
  SIGTERMs the launch tree of every Steam game OmniDeck launched and is watching, **deepest
  process first** (TERM the reaper before the game and Steam's subreaper adopts the game, which
  then runs on with nothing tracking it), each pid verified against the start time read moments
  earlier so a recycled pid is never signalled. The Steam client, OmniDeck itself and anything
  under them are pruned from the tree; signals go to single pids, never a process group. The
  Guide button never takes this path (tap switches, hold opens the overview). One switch,
  `watchdog::CLOSE_ALL_ENDS_STEAM_GAMES`, turns it off. The existing watcher then reports the
  exit exactly as it does for a normal quit.
- **A second streaming app no longer hangs and closes the first**: web tiles share one browser,
  and Guide pauses it while hidden. The next web tile waited 20 seconds for an answer, then
  killed it. The browser is now woken first. Opening a tile whose app or page is already open
  brings that one to the front instead of starting a second copy, and Guide goes back to the page
  you left. The same goes for a plain browser tile next to a web tile, which also goes back to its
  window instead of opening one more, and for Heroic and its games. What is left of a paused app that something killed is ended, not kept in memory.
- **An app that closed to its tray opens again**: its tile, card or Guide could bring up a tiny
  helper window, a black screen. Only windows that were on screen come back now; otherwise the
  tile starts the app as usual.
- **No false "Couldn't switch app"** after closing an app that leaves a helper process behind.
- **AI interpolation: no black flash after skipping**: every arrow-key seek with F4 `ai` on
  started with two black source frames (~83 ms on 24p).
- **F5 shaders respect the GPU budget when F4 changes the frame rate**: a shader picked at 24 fps
  stayed on when smooth took the output to 288 fps. It now steps down at once, and comes back
  when the rate drops.
- **A failed CPU fallback is no longer reported as running**: when AI interpolation failed and its
  CPU replacement failed too (e.g. no `vapoursynth-plugin-mvtools`), the OSD and F9 kept saying
  smooth was on. It now says so and returns to native video; the next file tries AI again.
- **A failing denoise (F3) no longer takes interpolation down with it**: without a working OpenCL,
  the error was blamed on interpolation. Denoise is now switched off first, and interpolation goes
  only if the error comes back.
- **F9 names the AI engine on slow streams**: it stayed blank when the first frame took longer than
  8 seconds, and could briefly show an engine that was about to be replaced.
- **`prerender.sh` gives the GPU back when it is stopped**: a stop signal was held until the render
  ended, so systemd could kill it with `llm-guard` still held. It also no longer starts next to an
  mpv it cannot ask whether it is playing.
- **Session teardown no longer strands frozen apps**: gamescope SIGTERMs its client on exit, and
  the default disposition killed the launcher before the `RunEvent::Exit` thaw could run — every
  SIGSTOPped hidden app stayed stopped, invisible, and unable to notice its X display was gone,
  so gamescope sat waiting on it (couch box, 2026-09-15, thawed by hand). A self-pipe signal
  handler (`signals.rs`, SIGTERM/SIGINT/SIGHUP) now thaws every frozen group on a dedicated
  thread and re-raises the signal with the default action, so the process still dies "by
  SIGTERM" as the sender expects. Regressed by a new `term-thaw` step in `test-session.sh`.
- **A silent couch box is diagnosed, not shrugged at**: WebKitGTK plays the UI's sounds through
  GStreamer's `autoaudiosink`, which lives in `gst-plugins-good` — a package `webkit2gtk-4.1`
  does not depend on. Without it the nav blips and ambient pad are silent with no error anywhere
  (seen on 2026-09-23). `omnideck probe` now reports the missing sink under *diagnostics*,
  `install-session.sh` warns about it, and the PKGBUILD depends on `gst-plugins-good`.
- **Launch failures say what actually went wrong**: raw OS errors from `spawn()` are mapped
  at the spawn site into actionable messages ("not found on `PATH`", permission denied, …)
  instead of surfacing an errno. Done as error mapping rather than a `PATH` pre-flight on
  purpose — the pre-flight was racy (the binary can vanish between check and spawn) and the
  mapped version is both simpler and correct.
- **`config.toml` writes are now atomic and serialized**: a crash/power-loss/full-disk
  mid-write could leave a truncated file — and because the loader deliberately refuses to
  overwrite an unparseable config, one interrupted write used to wedge *all* future saves
  (UI stuck on defaults) until hand-fixed. Writes now go to a temp sibling, `fsync`, then
  rename over the destination, with a process-wide lock serializing every load→mutate→save.
- **The Now Playing (MPRIS) watcher supervises and reconnects**: it used to connect once
  and never recover, so a `dbus-daemon`/player/session restart left a frozen Now Playing
  card and dead media controls forever. It's now a supervisor loop with bounded backoff
  (1s→5s→15s) that clears the card on disconnect and reconnects automatically.
- **Jellyfin client reliability**: a `/Users/Me` response missing an `Id` used to cache
  `None` for the process lifetime, wedging all media until restart — the user-id cache now
  only ever stores a success. Transient network errors get one retry instead of turning a
  section into a spurious empty row; Continue Watching/Latest failures are logged instead
  of looking identical to an empty library.
- **navpad backs off and disables itself** after 20 consecutive `/dev/uinput` write
  failures instead of logging a warning on every ~8 ms gamepad tick and flooding the
  session log; a later success logs recovery and resets the counter.
- **Now Playing cards get a unique id per launch**: relaunching an app or game while an
  earlier instance was still exiting used to give both the same identity, so the older
  process's exit event cleared the newer card too.
- **Two `omnideck-toggles.lua` bugs**: the status OSD ignored its caller's requested
  duration (always 1.6 s instead of the intended 3 s), and toggling interpolation during
  the seek self-heal window could double-append the filter label.
- **Deck-switcher ordering bugs** (found in an xhigh-effort review of the full diff):
  `deck_cancel()` now connects to X *before* consuming the restore snapshot (a failed
  connect no longer strands the foreground app unmapped); `show_group()` now maps windows
  *before* thawing them (a total map failure now leaves the group frozen and recoverable
  instead of running invisibly); `switch_app` with a stale launch id is now a no-op instead
  of falling back to the surface-every-hidden-app toggle; closing a group now forgets its
  stale `STOPPED` bookkeeping entry.
- **Every interactive shell-out is bounded** (`proc.rs`, new): the `pactl` audibility probe
  and first-play mpv capability probe now run under a timeout with concurrent stdout
  draining (no `>64 KiB` pipe deadlock) and are reaped on every kill path (no zombie
  processes left behind).
- **MPRIS `control()` parses the verb into an enum once** instead of a `_ => previous()`
  catch-all that could silently map a future/unrecognized verb to Previous.
- **`Ctrl+Alt+End` now closes EVERY running launched app** (2026-07 audit):
  it only signalled the most-recently-launched one, so with app B stacked over a
  still-running app A, "close" left A holding the screen. Deliberate semantics: close is
  the escape hatch, the switcher is how you keep apps alive.
- **A poisoned internal mutex now logs a warning and recovers** instead of silently
  no-op'ing every later critical section; `flatpak list` is cached per run instead of
  shelling out on every app scan; ~10 inlined session-detection env checks collapsed
  into one `session::in_session()` (all 2026-07 audit).
- **Left-stick Y was inverted** (M2, DualShock 4): gilrs's convention is positive Y =
  stick up; the UI consumed it unnegated, so up moved down. Now negated exactly once, and
  the harness asserts the convention end to end through a virtual pad (raw `ABS_Y` min →
  `LeftStickY +1` → focus up).
- **The stick now navigates the search / add-apps / power dialogs** (rows), instead of
  being swallowed by every modal; the D-pad keeps its modal-specific role (the on-screen
  keyboard in search). Bumpers still page the search results.
- **Guide hold acts at the 800 ms threshold — while the button is still down** —
  instead of waiting for release (release-time action felt laggy and unconfirmed on
  hardware). A release already in the event queue still wins, so a ~790 ms press can't
  misfire as a hold.
- **The Jellyfin tile no longer launches `jellyfin-mpv-shim`** (a background cast target
  with no UI — the tile appeared to do nothing). It now opens the desktop client when
  installed, else the server's web client as a PWA, reading the server address from the
  shim's own pairing config.
- **App switcher hide/show is now verified, not fire-and-forget**: map/unmap of a
  launched app's windows goes through gamescope's compositor asynchronously, and a
  request landing while it digests the previous transition could be swallowed — stranding
  the app invisible with the switcher thinking nothing was hidden (Guide did nothing from
  then on). The switcher now confirms each transition and retries, and keeps unconfirmed
  windows in the hidden set so the next toggle recovers them. Found by the nested-session
  harness (~1 in 3 runs); on hardware it would have looked like "the app randomly never
  comes back".
- **`GDK_BACKEND=x11` is pinned inside gamescope sessions**: the atom/switcher/hotkey
  machinery manages OmniDeck's window through X, but GTK connects to any Wayland socket
  it sees (a leaked parent compositor socket under nested gamescope; potentially a future
  gamescope exporting its own) — putting the window where none of that machinery can
  reach it. Desktop Wayland is untouched (the backend stays unforced there).
- A broken `config.toml` can no longer be clobbered by automatic saves (recent-apps
  writes fired on every launch).
- Steam-exit watchdog no longer spins forever if Steam crashes mid-game (15 min unknown
  budget) and correlates exits by launch id, not display name.
- Guide-button "close app" only reports success when a signal actually reached the app.
- Held D-pad auto-repeat stops when a modal opens (no more phantom navigation behind
  dialogs); axis jitter is coalesced before crossing IPC (~10× fewer events on drifty
  sticks).
- Stale/deleted art files show the styled name tile instead of a broken image, without a
  refetch loop.
- Various leaked timers cancelled on unmount; stale async resolves (background image,
  search-engine favicon) are dropped by sequence guards.
- **`prerender.sh` no longer blends two shots together at a cut**: its scene-change check compared
  brightness only and missed 30 of 43 cuts in three 4K films. It now uses the player's MVTools
  check, so it needs `vapoursynth-plugin-mvtools`, and says so at the start if that is missing.

### Security
- `zbus` 5.16 → 6.12 for RUSTSEC-2026-0724, RUSTSEC-2026-0740 and RUSTSEC-2026-0752: one message could cut Now
  Playing off from D-Bus or use up its memory (the third concerns D-Bus services, which OmniDeck is not).
  zbus 6 needs Rust 1.89 or newer to build.
- **The Jellyfin token is no longer on mpv's command line**, where every process list and pasted
  diagnostics showed it. mpv reads it from an owner-only file in the runtime directory.
- **The SteamGridDB key no longer reaches the webview**: `get_config` masks it like the
  media-server token and PIN hash, and sends `has_steamgriddb_key` instead; `save_settings`
  keeps the stored key. `restore_config` now shares `get_config`'s masking — it used to return
  the PIN hash and the key to the webview after a restore.
- **The mpv direct-play stream authenticates with a header, not an `api_key` query
  parameter**: the token no longer appears on URL-shaped surfaces — mpv's log, OSD and
  IPC socket, its watch-later state, or the server's HTTP access log.
- **The PIN hash never crosses IPC**: `pin_hash` is masked behind a `has_pin: Option<bool>`
  presence flag that is cleared before any disk write, and `locked_categories` is writable
  only through the PIN-verified `set_locked_categories` — a plain settings save can no longer
  empty the locked list to walk around the PIN.
- **The artwork fetch can't become an open proxy**: `get_artwork` fetches with the media
  server's token attached, so its URL argument is gated by `url_within_base` before anything
  leaves the machine — a compromised webview naming a lookalike host gets nothing (tested).
- **The audio switcher only accepts sinks it enumerated itself**: `audio_set_output` matches
  its argument against our own sink list before it reaches `pactl`, which is invoked
  argv-only and never through a shell, so a crafted frontend value has nowhere to go
  (unit-tested with an injection-shaped id).
- **Credentials stay out of backups and off the wire**: config backups exclude the
  media-server token, the SteamGridDB key and the PIN hash by default (a backup is meant to travel), and a
  restore carrying none keeps the credentials already on the machine. The phone remote's
  token is masked over IPC, stripped from backups the same way, compared in constant time
  (length differences fold into the accumulator — no early return), and never logged.
- **`argon2` added as a runtime dependency** (`pin.rs`) — deliberately: a PIN gate is worth a
  vetted password hash rather than a hand-rolled one. (Not the only new runtime dependency of
  this release: `rusqlite`, `zbus` and `clap` came too, see their entries.) The phone remote
  and its HTTP server added none.
- **Jellyfin media/parent ids are validated at the IPC boundary** (`browse()`, `poster()`,
  `media_play()`): alphanumeric + hyphen, bounded — rejecting `../`, `&`, `/` injection from
  an arbitrary frontend-supplied string before it's interpolated into a URL path or query.
- `anyhow` bumped 1.0.102 → 1.0.103 (RUSTSEC unsoundness advisory).
- **DNS-rebinding closed in the SSRF guard** (2026-07 audit): the blocklist now also
  resolves hostnames and re-checks every returned address (IPv6 ranges included), at the
  fetch entry points and on every redirect hop — a public-looking domain that resolves to
  `127.0.0.1`/`10.x` no longer walks past the literal-IP check. Groundwork for the
  planned LAN media-server integration.
- **`get_art` (custom background) is content-gated** (2026-07 audit): canonicalized,
  regular-files-only, and magic-byte sniffed against the claimed image type — a
  crafted/imported config can no longer feed a non-image through the background loader.
  Deliberately NOT path-rooted: backgrounds legitimately live on photo mounts, and the
  surface is display-only (no exfil channel under the CSP).
- `quick-xml` RUSTSEC-2026-0194/0195 (DoS, via `plist`/`tauri-utils`): ignored in the audit
  gates for a while (the parser never sees untrusted XML in a Linux launcher); the ignores
  are gone since `plist` 1.10 moved to quick-xml 0.42, and both ignore lists are empty.
- Tauri capabilities scoped to exactly what the frontend uses (dropped `core:default` and
  the unused `opener` plugin + its dependency tree).
- Config values are sanitized on load: accent/background colors must be `#rrggbb` (they
  flow into CSS), `search_provider` must be http(s) (it flows into a browser launch),
  enums reset to safe defaults.
- SSRF guards on icon/art fetching: private/loopback/link-local IPs are refused —
  including `inet_aton` short/hex forms (`127.1`, `0x7f.0.0.1`) — and every **redirect
  hop** is re-checked, so a public host can't 302 into the internal network.
  SteamGridDB image URLs must be https.
- Byte-capped downloads everywhere (content-length can lie); image responses are
  magic-byte sniffed.
- `quinn-proto` bumped past RUSTSEC-2026-0185 (remote memory exhaustion, 7.5 high) —
  caught by the new supply-chain gate on its first CI run.

## [0.1.0] — first tagged release
Initial public snapshot: XMB-style controller-first launcher, Steam library scan +
launch with exit watchdog, curated app/media catalog with favicon fetching, SteamGridDB
box art, MPRIS Now Playing, capability probe (gamescope session / desktop / kiosk
tiers), gamescope session installer, hand-editable `config.toml`.
