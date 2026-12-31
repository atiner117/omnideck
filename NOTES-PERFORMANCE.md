# NOTES-PERFORMANCE.md (refreshed 2026-06-27, HEAD `1f1d617`)

> Candid maintainer doc. Good for typical family libraries (~50-200 games); power-user scale
> needs the asset-protocol + virtualization work. Corrected line numbers + folded in the asset
> + zbus research.

## Wins since GLM-REVIEW ✅
- FPS tracker (current/avg/lo/hi) in the footer (`+page.svelte:117-120,1176`), rAF-sampled but
  committed to state only every 500 ms (`:778-797`) → no per-frame reactive cost.
- `OMNIDECK_GPU_COMPOSITING` A/B toggle (`lib.rs:573-575`) — software paint default for
  reliability on NVIDIA.
- Debounced `settledFocus` (150 ms) for background/hero swaps (`:300-306`) — the previous FPS killer.
- `fetch_capped` size limits + `iconInflight`/`iconTried` + lazy art (`Math.abs(i-focus) <= 8`,
  `:967`).
- Input: hold-repeat, single-threshold deadband (`:865-875`); config clamping prevents
  pathological values.

## Current bottlenecks
- **`cfg = { ...cfg }` full-rebuild cascade** (`+page.svelte:396,420,429,441,453,538,676,679`) →
  re-sorts `games` + rebuilds the whole derived graph on every settings nudge, and re-issues an
  uncached `getArt` for the background image. Fix + `patchSettings()` helper → [[NOTES-FRONTEND.md]] §1.
- **Art as base64 data URLs in `$state`** (`art`/`heroes`/`appIcons`/`bgImageUrl` `:133-140`) —
  a 600×900 capsule is ~2.67× its file size in the webview heap (base64 + UTF-16), re-diffed on
  navigation. For 200+ games that's hundreds of MB. **Biggest lever → asset protocol below.**
- **MPRIS polling**: `setInterval(pollMedia, 4000)` (`:806`) + a 250 ms re-poll after each media
  key (`:546`), each a `playerctl` fork+exec. → zbus below.
- **Per-icon `<canvas>` luminance/dominant-color** (`computeIconBg` `:192-211`) — 24×24 canvas +
  `getImageData` per fetched favicon; objects GC'd under pressure, not released. Low impact
  (one-shot per icon, cached).
- ~~**rAF runs forever**~~ — fixed in the PSP polish pass: the clock is a 1 s interval and the
  FPS sampler only runs while `F3` diagnostics are on.
- **Grid won't scale past ~200-300 games** without virtualization — `{#each items as t, i (t.id)}`
  with `Math.abs(i-focus) <= 4/8` (`:964,967`) is O(n) per focus change.

## The 60 fps ceiling is the webview stack, not the hardware (measured 2026-12-15, the TV machine)
RTX 3090 / nvidia 620.85.02, WebKitGTK 2.54.4, GTK 3.24.52, gamescope 3.17.1, TCL at 4K144.
Same rAF test page in nested gamescope `-r 144`: **Brave (Chromium) 143.9 fps at 1080p and 4K;
WebKitGTK 60.0 in every renderer mode.** Two independent 60 Hz clocks cause it:

1. **WebKit's DisplayLink.** 2.54 drives rAF from a DRM vblank monitor, found by matching the
   GDK monitor plug name to a DRM connector. Under gamescope the plug name is `gamescope`, so the
   match fails; and even when forced (LD_PRELOAD of `gdk_screen_get_monitor_plug_name`),
   nvidia-drm answers `DRM_IOCTL_WAIT_VBLANK` with `EOPNOTSUPP` (WebKit logs it as "Operation not
   permitted": it prints `strerror(-ret)` with `ret == -1`). The fallback timer is hard-coded to
   `FullSpeedFramesPerSecond` (60) in 2.54; WebKit main / 2.55.x uses the monitor refresh rate.
2. **GTK3's X11 frame clock.** Without `_NET_WM_FRAME_TIMINGS` from the WM (gamescope sends
   none) `gdkframeclockidle.c` paces at `FRAME_INTERVAL` = 16667 µs. A bare GTK3 window ticks
   exactly 60.0 under gamescope X11 — no WebKit involved — so fixing (1) alone changes nothing
   on X11, which the session needs (switcher, watchdog, hotkeys all work through X).

Also in the way: `PreferPageRenderingUpdatesNear60FPS` (feature id, no `Enabled` suffix) defaults
on and halves a >60 Hz DisplayLink to ~72. On gamescope **Wayland** with (1) emulated at 143.88 Hz
and that feature off: 640×360 reached 143.9 fps, 1080p ~73-76, 4K SHM 27, DMA-BUF locked at 60.
So no env var or in-app change gets the current X11/GTK3 stack past 60. Real options: a Chromium
engine (Tauri 3 `tauri-runtime-cef`, alpha since 2026-09), or a 120 Hz launcher mode where 60 fps
divides evenly (144/60 = 2.4 judders unless VRR is actually engaged).

## Idle power: the deck held a 3090 in P0 at ~119 W (measured 2026-12-18, the TV machine)
Couch box: RTX 3090 (nvidia 620.85.02), gamescope 3.17.1 `-W 1920 -H 1080 -r 288
--adaptive-sync --force-composition --disable-layers`, deck on screen, nobody using it, TV off.
`nvidia-smi --query-gpu=pstate,clocks.mem,power.draw -l 2`, 30–40 s per row after a 10–15 s
settle; every toggle at runtime (gamescopectl convars, SIGSTOP/SIGCONT of the WebKit web process).

| State | Power | P-state / mem clock |
|---|---|---|
| Baseline: deck idle (Dec 15 build, Waves drifting), blank stage | 119.3 W | P0 / 9751 MHz, util 26 % |
| Web process frozen (nothing painting), VRR on | 115.1 W | P0 / 9751 MHz, util 0 % |
| VRR off (`adaptive_sync 0`), deck still animating | 48.7 W | P5 / 810 MHz |
| Output asleep (`drm_sleep_external_screen 1`), deck animating | 44.1 W | P5 / 810 MHz |
| **VRR off + web process frozen, screen ON** | **27.2 W** | **P8 / 405 MHz**, util 0 % |
| Output asleep + web process frozen | 23.9 W | P8 / 405 MHz |

Two causes, and each one alone keeps the card up:
- **The deck never stops painting.** `Waves.svelte` and the screensaver's art stage are infinite
  CSS animations, so WebKit commits a frame every vblank and gamescope composites it (25 % SM at
  288 Hz). The screensaver's black veil covers the pixels but not the work underneath.
- **VRR at a high refresh rate pins the memory clock**, even with zero frames drawn.

ComfyUI's and Sunshine's idle CUDA contexts (256 MiB each) were resident in every row: they do
not block P8. Blanking the output buys only ~3 W more than VRR off and would cut Sunshine's KMS
capture, so it is not used. A runtime refresh change (`GAMESCOPE_DYNAMIC_REFRESH_EXTERNAL`) is
ignored for this external display; lowering the refresh rate needs a session restart.

**Fix — idle power save (`power_save.rs`, `[screensaver] power_save`, default on):** from the
blank stage on, `ScreensaverOverlay` sets `data-power-save` on `<html>` (every animation
paused) and the backend runs `gamescopectl adaptive_sync 0`; the next input restores VRR.
Gated on: gamescope session, OmniDeck the presented window, gamescope started with
`--adaptive-sync` (the convar cannot be read back, so the command line decides what to restore).
Never during MPRIS playback.

Deployed on the TV machine (same mode and flags, 5 s samples): deck idle before the blank stage 117–120 W
P0; power save engaged at the 600 s mark (`power save: idle — adaptive sync off`) and the card
was in **P8 at ~27 W within 5 s**; a keypress logged `adaptive sync restored` and the next sample
was back in P0. That still left the first 10 minutes, and any time the deck just sits on screen,
at ~110–120 W: on main a focused game tile conceals (pauses) the Waves wallpaper, so at 288 Hz
VRR is the cost, not the painting.

**Fix — adaptive sync only while a game is in front (`[display] vrr_games_only`, default on):**
a session-only `vrr-focus` thread parks on gamescope's root `GAMESCOPE_FOCUSED_WINDOW` and
`GAMESCOPE_FOCUSABLE_APPS`, waits 250 ms for focus to settle (1 s at most: a game in front makes gamescope rewrite both on every frame), and runs `gamescopectl adaptive_sync`
1 for a game, 0 for the deck, Big Picture (STEAM_GAME 769) and non-game launches (PWAs, mpv). A
game is a Steam window with its own appid, an imported library game, or a `games`-category tile;
a window that can't be identified counts as a game. Deployed on the TV machine: deck on screen before the
blank stage **27.5 W, P8 in 44/45 samples over 90 s** (was 117–120 W P0). An unidentified X
window (glxgears) turned VRR on ~0.3 s after it mapped and off again when it closed; stamping it
STEAM_GAME 769 turned it off (gamescope 3.17.1 rewrites FOCUSED_WINDOW on the stamp). The thread
used 0 CPU ticks. Not yet measured: VRR toggle visibility on the TV (every Guide tap over a game
now flips it), and mpv now presenting at a fixed 288 Hz instead of VRR.

Noise to filter when re-measuring there: llama-swap retrying a model that fails to start puts
the card in P0 at ~130 W for ~15 s per attempt; check `journalctl -u llama-swap` for the window.

## Highest leverage: `omnideck://` asset protocol migration
**Why:** bytes stay on disk (webview holds a URL string, decodes to GPU on paint) instead of
~2.67×-inflated base64 strings pinned in reactive state. Drops RSS dramatically, makes re-renders
cheaper, faster initial grid render (images fetch in parallel as DOM mounts, not N sequential
`invoke` round-trips), and lets CSP drop `data:`.

**Preferred design — custom `omnideck://` scheme (not `asset:`):** avoids the
`requireLiteralLeadingDot` pitfall (`.cache`/`.steam` segments) and reuses OmniDeck's existing
ext/size allowlist as one code-level chokepoint. Register `register_asynchronous_uri_scheme_protocol`
in `tauri::Builder`; canonicalize + prefix-allowlist (Steam librarycache, `$CACHE/omnideck/art`,
`$CACHE/omnideck/icons`, the user `background_image`); sniff MIME; add `omnideck:` +
`http://omnideck.localhost` to `img-src`. Per-source migration (Steam librarycache → bind path
directly; SteamGridDB/favicon → return cache path not data URL; bg image → push canonicalized
path into the allowlist) → full sketch + handler in [[NOTES-RESEARCH.md]] §2. Cleanup: remove
`get_art`/`to_data_url`×2 + the `base64` crate; keep `data:` in CSP one release as fallback.

## Grid virtualization (for large libraries)
Window the renderer (only visible + ~8 each side; current lazy logic approximates this). Keep the
XMB "focus-prominent" scroll; preload heroes only for adjacent items. Candidates: `svelte-virtual-list`
or a custom windowed renderer. Matters less for family libraries; matters a lot past ~300 games.

## Replace `playerctl` polling with zbus MPRIS subscription
`listen("media-changed")` instead of the 4 s poll — updates in ms, no fork+exec per tick, drops
the `playerctl` runtime dep, and fixes the `splitn(4,'\t')` fragility (`lib.rs:482`). ~150-200 LOC
new `mpris.rs` module, phased (replace read path first, then `media_control`). Full design +
gotchas → [[NOTES-RESEARCH.md]] §3.

## Other
- Fine-grained rune updates via direct mutation (the `patchSettings` fix) instead of full-object
  replacement — also fixes the bg-image/favicon `$effect` re-fire ([[NOTES-FRONTEND.md]] §5).
- Profile with browser devtools + `tracing` spans around library scan + art fetch.
- LRU with a size cap in Rust for the art cache (e.g. max 100 MB) once on the asset protocol.

## Research topics
- Svelte 5 compiler output for large `{#each}` + runes — does it tree-shake unused deriveds?
- `omnideck://` vs `asset:` performance on NVIDIA WebKitGTK (compositing interaction).
- 10-ft UI best practices (60 fps on modest HW, reduced-motion fallback).
- Memory: base64 vs `asset:`/`omnideck://` in WebKit (dev fleet is NVIDIA-heavy).

**Target:** <60 ms navigation on a 500-game library at <200 MB RSS. Family libraries are already
there; power-user scale needs the asset + virtualization work.

**Cross-refs:** [[NOTES.md]] (roadmap #8), [[NOTES-FRONTEND.md]] §1/§5 (cfg-rebuild fix),
[[NOTES-ARCHITECTURE.md]] (split), [[NOTES-SECURITY.md]] (CSP win from asset migration),
[[NOTES-RESEARCH.md]] §2/§3 (asset + zbus), GLM-REVIEW.md §3 (historical).
