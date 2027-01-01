# NOTES-PERFORMANCE.md

The first part is how things are done (looked up on 1 January 2027), the rest are measurements with their dates.

## How it stays fast
- **Nothing slow on the page's or the pad's path.** Commands that touch the disk, X11, a helper program or the
  network run on the blocking pool (`commands.rs`), with a time limit.
- **Pictures are files, not strings:** art on disk is shown through `omnideck://` (`asset.rs`), so the page holds
  an address. Only site icons, which are small, are `data:` URLs. The covers from SteamGridDB are kept up to
  100 MB, a wallpaper is scaled down once (`background.rs`).
- **Long lists:** the rail has only the rows around the cursor in the page; the grid and the list have all of
  them and leave the unseen ones unpainted (`content-visibility`). Art and posters are loaded near the cursor
  only. The background follows the cursor 150 ms later.
- **Now Playing listens** to the session bus (`mpris.rs`). Only while something plays it looks every 2 s whether
  the player has been stopped (a frozen player does not say so itself).
- **A change of one setting changes one value** (`patchSettings`), not the whole config.
- **Nothing runs when nobody looks:** the clock ticks once a second, the frame counter only with `F3`, and
  animations stop behind an app and on the blank stage (next sections).

**Target:** under 60 ms per step in a library of 500 games.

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
