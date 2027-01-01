<div align="center">

# OmniDeck

**A 10-foot, controller-first media & game launcher for Linux.**

The living-room "do-it-all": games, streaming, music, and your own media — one grid,
one controller. Easy enough for anyone in the house, deep enough to make tinkerers grin.

`Tauri 2` · `Svelte 5` · `Rust` · GPL-3.0

[![CI](https://github.com/atiner117/omnideck/actions/workflows/ci.yml/badge.svg)](https://github.com/atiner117/omnideck/actions/workflows/ci.yml)

> This page describes the current `main` branch. For a release, read the README at its tag.
> What changed: [CHANGELOG.md](CHANGELOG.md).

</div>

<p align="center">
  <img src="docs/img/rail.webp" width="49%" alt="The Games category: a row of category icons above a list of games" />
  <img src="docs/img/grid.webp" width="49%" alt="The same games as a poster grid" />
  <img src="docs/img/media-library.webp" width="49%" alt="The Jellyfin media library: Continue Watching, Next Episodes and Latest" />
  <img src="docs/img/overview.webp" width="49%" alt="The overview of open apps: Home, a game and Spotify, each app with its own Close" />
</p>
<p align="center"><sub>Sample data, without box art. Your own library shows its covers.</sub></p>

---

## What it is

OmniDeck is a fullscreen, gamepad-driven launcher you can point a TV + controller at and
*do everything*: launch your Steam/Heroic games, open Netflix/Disney+/Plex/Spotify, and
play your own 4K media — without touching a mouse. It runs as a proper **gamescope
session** (SteamOS/Bazzite "Game Mode" style) on capable hardware, **and** as a plain
window on the desktop, so it's useful whether you're on the couch or at your desk.

The design goal: **a beginner can use it in 30 seconds, and an expert says "woah"** —
e.g. routing your owned media through mpv with VapourSynth upscaling/interpolation
profiles when the hardware can handle it.

## Highlights

- **All your games in one place:** Steam, Lutris and Heroic (Epic, GOG, Amazon).
- **Streaming and music:** Netflix, Disney+, YouTube, Spotify and more, each as its own tile.
- **Your own films and shows:** browse Jellyfin and play in mpv. It resumes where you stopped and
  offers the next episode.
- **One controller for everything:** in a gamescope session the pad also works as a mouse in web
  pages and apps, and **L3** opens an on-screen keyboard there for logins and search fields.
- **Switch like on a console:** tap **Guide** for Home and back, hold it for everything that is open.
  A game is paused while you are away.
- **Your phone as a remote:** playback, volume and navigation from a web page on your own network.
  It is off by default; see [Phone remote](#phone-remote).
- **Made for a TV:** six themes, rail, grid and list layouts, overscan calibration, and a
  screensaver against OLED burn-in.
- **Private:** no account, no telemetry. See [Privacy](#privacy).

## Install

OmniDeck is not in the AUR or on Flathub yet, so for now you build it yourself. On Arch or CachyOS:

```bash
sudo pacman -S --needed git base-devel rust bun webkit2gtk-4.1 gst-plugins-good
git clone https://github.com/atiner117/omnideck && cd omnideck
bun install
bun run tauri build --no-bundle
./src-tauri/target/release/omnideck
```

On other distributions, install what [Requirements](#requirements) lists and run the same commands
from `git clone` on.

For the console mode, add the session and the controller's access to launched apps:

```bash
sudo pacman -S --needed gamescope xorg-xprop mpv
sudo ./packaging/install-session.sh
sudo cp packaging/60-omnideck-uinput.rules /etc/udev/rules.d/
```

Reboot, then pick **OmniDeck** on the login screen. To undo it, remove the files that
`install-session.sh` names in its `To remove:` line, and the udev rule.

**Coming from 0.1.0?** Your settings carry over. Keep a copy of `~/.config/omnideck/config.toml` if
you might go back: 0.1.0 removes every setting it does not know the first time it saves, including
the media server and its login.

## Features in detail

- 🎮 **Steam library** — scans `libraryfolders.vdf` + appmanifests (incl. network-mounted
  libraries), launches games, sorts by name/recent.
- 📚 **Lutris and Heroic games** — installed ones (Epic, GOG and Amazon through Heroic) appear beside
  the Steam games, with their own art.
- 🖼️ **Box art** — uses Steam's local art, with optional **SteamGridDB** fallback for
  missing covers (cached locally).
- 📺 **Media & app catalog** — auto-detects installed apps (Feishin, VLC, Spotify,
  Jellyfin, Kodi, …) and offers browser launchers for Netflix, Disney+, Max, Hulu, Prime
  Video, Crunchyroll, YouTube, Apple TV+, Plex, Tidal, Deezer, and more — enable the ones
  you want from an in-app **Add apps** screen.
- 🕹️ **Controller + keyboard navigation** — XMB-style cross (category axis + item
  cascade), focus states, hold-to-repeat, plus mouse/wheel.
- 🍿 **Jellyfin media library** — browse Continue Watching / Latest / your libraries
  (series → seasons → episodes) inside OmniDeck and **direct-play through mpv** with
  hardware decode. A film resumes where you stopped, `□`/`X` marks it watched, and when an episode
  ends the next one is offered (it never starts by itself).
  An existing `jellyfin-mpv-shim` pairing is adopted automatically
  (zero setup), and `[media_server] mpv_args` can reuse your mpv/VapourSynth profiles.
- 🎞️ **Auto-tuned playback profiles** — when mpv is built with VapourSynth, OmniDeck
  generates a display-aware profile set (`~/.config/omnideck/mpv-profiles/`) and uses it
  for direct-play automatically: GPU upscaling + HDR tone mapping + debanding
  (`profile=high-quality`, `vo=gpu-next`), plus motion interpolation targeting **your
  panel's real refresh rate** (read from the session's display, e.g. 165 Hz — not a
  hardcoded 60). During playback the controls are independent **toggles**, one key per
  dimension (they compose — no preset combo-profiles): `F4` interpolation
  off → smooth (CPU, full display rate up to 1080p) → ai (RIFE on the GPU, if its VapourSynth plugins
  are installed; otherwise it says why and runs smooth) → ultra (optical flow; deliberately
  display/2 above 100 Hz + a per-CPU pixel-rate budget — full-rate optical flow starves even
  fast CPUs and desyncs, and a 4K source can max a modest CPU even at 60 Hz, so ultra
  declines those rather than drift) · `F5` upscaling high/regular/off, plus FSRCNNX and
  ravu shaders if they are installed · `F6` tone smoothing
  (deband, the 8→10-bit gradient reconstruction) · `F3` denoise · `F2` stretch-to-fill ·
  `F1` reset · `F9` status. Picture and sound stay together when you skip around while interpolating.
  Opt out with `[media_server] auto_profiles = false`, or set `mpv_args` to use
  your own set; `omnideck mpvprofiles` renders + reports what was detected, and deleting
  the `# omnideck-generated` header line in any rendered file makes it yours to edit. For
  daily use *outside* the session (e.g. casting via jellyfin-mpv-shim, where the panel rate
  can't be auto-probed), set `[media_server] display_fps = 165.08` so the set bakes your real
  refresh instead of the 60 fallback; `audio_samplerate = 96000` forces mpv's output rate for
  a fixed-rate DAC / LDAC (both default off).
- 🃏 **Home + recent apps** (session) — tap **Guide** (or `Ctrl+Alt+Home`) to switch between
  Home and the last OmniDeck-launched app without closing it. Hold **Guide** (or press
  `Ctrl+Alt+Insert`) for a task overview: select Home or a recent running app, **Down**
  then **A** (or **Select**) to close only that card, **B** to return to the previous foreground app. Neither
  Guide gesture ever closes anything else. This works over a running Steam game too: it stays
  open behind Home, and the next tap, its card or its tile goes back to it. Closing its card asks
  the game to close, so it can save, and after 5 seconds ends what is left of just that game,
  never Steam itself. The explicit close-all (`Ctrl+Alt+End`, or **Close & return**) does the
  same to a Steam game OmniDeck launched.
- 🎮➡️🖱️ **Controller drives launched apps too** (session) — while a launched PWA/browser/
  app is in front, the pad becomes a virtual keyboard+mouse (`/dev/uinput`): **right stick =
  mouse pointer** (the primary way to navigate any web UI), `A`/cross = click, dpad/left
  stick = arrow keys with console-style repeat (Jellyfin-web and every TV-style UI is
  arrow-driven), `X` = Enter, `B` = Back/Esc, `Y` = play/pause, `R2` = click-and-hold,
  `L1`/`R1` = scroll, `L3` = on-screen keyboard (`R3` moves it out of the way) — the
  PlayStation-browser experience. Needs write access to `/dev/uinput`: the package
  installs a udev rule for the user at the seat (Steam's steam-devices has the same one); from
  source, copy `packaging/60-omnideck-uinput.rules` to `/etc/udev/rules.d/` and replug or reboot.
  The `input` group alone is not enough on a stock system.
  A DualShock 4 / DualSense **touchpad** also works as a plain mouse in the session (the kernel
  exposes it as a touchpad device and gamescope drives the pointer from it directly) — handy
  for the few PWAs that need a real click where the stick pointer feels slow.
- 🧊 **Silent hidden apps are frozen** (session) — switching away keeps *audible* apps
  running (background music is a feature), but a hidden app with no active audio stream
  is SIGSTOPped until you switch back — a hidden software-rendering PWA no longer burns
  hundreds of watts behind the dashboard. A **game** is always paused behind Home.
- 🔎 **Global search** — find games & apps instantly, with a configurable web-search
  fallback (DuckDuckGo / Google / Brave / Bing, or your own SearXNG via config).
- 🌊 **Live wallpaper & ambient music** — PSP-style wave ribbons and a synthesized
  ambient pad (no bundled audio), both opt-in/out in Settings.
- ❓ **Help overlay** — the full keyboard/controller reference on `?`/F1, so the footer
  stays clean.
- ▶️ **Now Playing + exit watchdog** — launches a Steam game, watches Steam's running
  state, shows a "now playing" card, and detects when you quit back to the launcher.
- ⏻ **Power menu** — Exit / Suspend / Restart / Shut down (with confirm) via `systemctl`. In a
  session, what is open is closed first, so that a game can save.
- ⭐ **Dashboard** — pinned favorites plus a configurable recently-played row.
- 🎨 **Theming** — six themes, accent color, UI scale, background blur/brightness, and the library
  as a rail, a poster grid or a list; optional navigation sounds, clock.
- 📺 **Made for an OLED TV** — a screensaver that dims, then goes black with a moving clock, and an
  overscan calibration screen.
- ⚙️ **Config** — everything lives in a hand-editable `~/.config/omnideck/config.toml`,
  also editable from an in-app preferences panel.
- 🧠 **Capability tiers** — detects the GPU and picks: gamescope session, `cage` media
  kiosk, or a plain window; auto-applies the right webview env per GPU (NVIDIA/Mesa).

## Requirements

- Linux (X11 or Wayland). A browser (Brave/Chromium/Firefox) for streaming launchers.
- Build deps: `webkit2gtk-4.1`, `libudev` (gamepad input), Rust (1.89+), Bun. Node alone does not
  work: the build runs `bun run build`, and `bun.lock` is the only lockfile (npm picks newer
  Tauri packages than the Rust side, and `tauri build` refuses them).
- Runtime: `gst-plugins-good` — WebKitGTK's audio output (`autoaudiosink`) lives there and
  `webkit2gtk-4.1` does not pull it in; without it the navigation sounds and ambient music
  are silent with no error anywhere. `omnideck probe` lists it under *diagnostics* if missing.
- Optional: `gamescope` (for the 10-foot **session** — install it with
  `packaging/install-session.sh`, which runs a *plain* gamescope session; no
  `gamescope-session-plus` required; from the package it is
  `/usr/share/omnideck/install-session.sh`); `cage` (media-kiosk tier on GPU-less hosts);
  `vapoursynth-plugin-mvtools` (the `smooth` interpolation step of `F4` in mpv);
  `xorg-xprop` (needed inside a gamescope session). Now Playing titles come straight
  from MPRIS over D-Bus — `playerctl` is no longer needed.

  The session uses the display's EDID-*preferred* mode, which on many gaming monitors
  is 60 Hz even when the panel does 144/165. To force the real mode (and pick the right
  monitor on multi-head setups), create `~/.config/omnideck/session.conf`:

  ```bash
  GAMESCOPE_FLAGS="-W 2560 -H 1440 -r 165 -O DP-3"   # connector names: ls /sys/class/drm
  ```

  For a TV advertising 3840×2160 at 144 Hz on HDMI-A-1, use
  `GAMESCOPE_FLAGS="-W 3840 -H 2160 -r 144 -O HDMI-A-1"` instead. If `session.conf`
  hands off to a custom wrapper, set the mode there. Check `session display mode:` in the
  startup log for the actual session rate. `F3` or clicking the clock shows webview frame
  timing, not panel Hz. Waves follow compositor timing and stop under reduced motion,
  and are a still image where the webview paints on the CPU (NVIDIA by default, or no GPU).
  On NVIDIA, software compositing can limit UI cadence. If WebKitGTK supports shared-memory
  rendering, test these three variables together in a temporary launch before persisting them.
  Do not enable the DMA-BUF path alone: some drivers show a blank window. Keep a second login
  available to remove the overrides if rendering fails.

  ```bash
  OMNIDECK_GPU_COMPOSITING=1 OMNIDECK_WEBKIT_DMABUF=1 WEBKIT_DMABUF_RENDERER_FORCE_SHM=1 omnideck
  ```

## Three ways to run it

1. **Desktop window** — just run `omnideck`. A normal app window; everything works
   except the session-only pieces (app switcher, global chords).
2. **Fullscreen "Big Picture" from your desktop** — `gamescope -f -- omnideck`.
   The complete 10-foot experience (switcher, Guide button, chords, fullscreen apps)
   inside your existing desktop session, no logout. Add `-W/-H/-r` flags to taste.
   ⚠ Needs a nested-capable gamescope: on a **Wayland** desktop this just works; on an
   **X11** desktop gamescope must be built with its SDL backend — some distro builds
   (e.g. CachyOS 3.16.x) omit it and silently fall back to `headless`, i.e. OmniDeck
   runs with **no visible window**. If `gamescope` logs "Creating headless backend",
   use mode 1 or 3 instead.
3. **Dedicated session** — `sudo ./packaging/install-session.sh`, then pick
   **OmniDeck** at your display manager's session list. The console mode.

## Build & run (dev)

```bash
git clone https://github.com/atiner117/omnideck && cd omnideck
bun install
bun run tauri dev                  # development
bun run tauri build --no-bundle    # release binary -> src-tauri/target/release/omnideck
```

## Controls

| Action | Keyboard | Controller |
|--------|----------|------------|
| Navigate (category ← →, items ↑ ↓) | Arrow keys | D-pad / left stick |
| Launch / confirm | Enter | ✕ / A (South) |
| Favorite (pin to Dashboard) | `F` | □ / X (West) |
| Search | `/` | Select |
| Add apps | `A` | △ / Y (North) |
| Item info | `I` | R1 |
| Now Playing controls | `N` | L1 |
| Help | `?` or `F1` | Settings → Controls & help |
| Home | `H` | Start / Options |
| Settings | `P` | Navigate to Settings |
| Toggle frame diagnostics | `F3` | — |
| Back / close panel / cancel | Esc | ◯ / B (East) |
| Home ⇄ last OmniDeck-launched app (session) | `Ctrl+Alt+Home` | Guide (tap) |
| Open recent-app task overview (session) | `Ctrl+Alt+Insert` | Guide (hold ≥ 0.8 s) |
| Close all OmniDeck-launched apps (explicit emergency chord) | `Ctrl+Alt+End` | — |
| On-screen keyboard over an app, not in games (session) | — | L3 (R3 moves it) |

The hints on screen use the button names of the controller you last used.

Power (Exit / Suspend / Restart / Shut down) is in the **⏻** menu in the top bar.
For **OmniDeck-launched** apps, Guide reads controller hardware directly and the keyboard
chords are session-wide X grabs. The switcher hides apps instead of killing them: audible apps
(music) keep playing, and a card restores that app. Over a window OmniDeck did not open, Guide
still goes Home, and the next tap goes back. That includes Steam games.

A **game** is paused a second after you left it for Home, sound too, and goes on when you come back.
An online game drops its connection if you stay away for long. Clients that show a game running
somewhere else (Moonlight, Steam Link, web pages) are not paused.

On a controller, **Select** opens search with an **on-screen keyboard** (D-pad to move,
✕/A to type, bumpers to pick a result) — search and launch without a keyboard.

## Configuration

`~/.config/omnideck/config.toml` (or `$XDG_CONFIG_HOME/omnideck/`; generated on first run):

```toml
[settings]
grid_columns = 6
sort = "alpha"                          # alpha | recent
show_runtimes = false                   # show Proton / Steam runtimes
accent = "#4cc2ff"
ui_scale = "medium"                     # small | medium | large | huge | custom
ui_scale_custom = 1.6                   # multiplier used when ui_scale = "custom"
bg_blur = 0.0                           # background cover-art blur, px (0 = sharp)
bg_brightness = 0.82                    # background cover-art brightness (0.3–1.0)
sound = true                            # subtle navigation sounds
dashboard_recents = 8                   # recently-played games on Dashboard (0 = off)
search_provider = "https://duckduckgo.com/?q="   # web-search prefix (e.g. a SearXNG URL)
steamgriddb_key = ""                    # optional: free key from steamgriddb.com fills in box art
fetch_remote_icons = false              # optional: fetch web-tile icons (DuckDuckGo + the site); see Privacy
streaming_on_tv = false                 # open streaming apps on the TV itself; needs [tv], see "Streaming apps on the TV"
check_updates = false                   # optional: opt in to update checks (none run automatically yet); see Privacy
theme = "omnidark"                      # omnidark | oled | light | high-contrast | crt | deck
search_mode = "duckduckgo"              # duckduckgo | google | brave | bing | searxng | custom
                                        # (searxng and custom use search_provider)
sound_volume = 0.5                      # navigation sound volume, 0.0–1.0
recents_show = "both"                   # what the Home recents row holds: both | games | apps
background_default = "color"            # color | image
background_color = "#05070b"            # used with background_default = "color"
background_image = ""                   # an image file, used with background_default = "image"
game_backgrounds = true                 # the focused game's art behind the deck
app_backgrounds = true                  # a color wash from the focused app's icon
live_wallpaper = "waves"                # waves | waves-plain (only where nothing else is shown) | off
ambient = false                         # quiet generated background music
ambient_volume = 0.35                   # 0.0–1.0
overscan_pct = 0.0                      # TV safe area per edge, percent (0–10)

[appearance]
layout = "rail"                         # rail | grid | grid-compact | list

[[apps]]                                # reorder / remove / add your own tiles
id = "big-picture"                      # unique; made from the name when left out
name = "Big Picture"
icon = "🎮"
exec = ["steam", "steam://open/bigpicture"]
accent = "#1b2a44"
category = "games"                      # games | video | music | apps
# enhancement = "auto"                  # web tiles: off | auto | nis | fsr | sgsr (see Streaming enhancement)
```

Most of these are also editable in-app (**Settings**), including an **Add custom launcher**
form for your own commands. OmniDeck writes only the keys it changes, so your comments, your
own keys and edits you make while it runs stay. It reads the file when it starts.

Custom launchers can also have local `art_icon`, `art_box` (portrait cover), and
`art_hero` (wide wallpaper) paths in their `[[apps]]` entry. Store the images under
`$XDG_DATA_HOME/omnideck/art` (normally `~/.local/share/omnideck/art`) and use absolute
paths in the config. Covers appear in the rail, list, and poster grid; icons are
used in search and as a cover fallback. Game wallpapers follow **Game backgrounds**; other launcher
wallpapers follow **App backgrounds**. No network lookup is needed for local art.

**Jellyfin.** A machine paired with `jellyfin-mpv-shim` needs nothing here. Otherwise, for
Jellyfin 10.10 or newer (12 included):

```toml
[media_server]
kind = "jellyfin"
url = "http://jellyfin.home:8096"       # a redirect to https on the same host is followed
token = ""                              # a user's access token, or an API key (Dashboard → API Keys)
user_id = ""                            # only with an API key: whose library to show, the userId=
                                        # in the address bar under Dashboard → Users → (user)
prefer_mpv = true                       # play in mpv even if jellyfinmediaplayer is installed
```

`omnideck mediasrv` tells you whether the login works.

With `kind` set, `prefer_mpv` decides the player: without it, an installed `jellyfinmediaplayer`
gets the film instead of mpv. When mpv plays, OmniDeck reports to the server like any Jellyfin
client: start, the position every 10 seconds and on pause, and where you stopped. That is what
moves Continue Watching and sets the watched mark (the server's own rule: past 90% counts as
watched). With an API key instead of a user's token the server may not keep these reports.

The server also decides which audio track and which subtitles a film starts with: the languages and
the subtitle mode in your Jellyfin settings, or what you chose for that film the last time. This
comes before `alang`, `slang` and the like in `mpv_args` or your own `mpv.conf`. What you change
while watching an episode (audio, subtitles, `F2` to `F6`) holds for the other episodes of the show,
until OmniDeck is restarted.

The other sections have no settings row; edit them in the file and restart OmniDeck. The
values shown are the defaults.

```toml
[screensaver]                           # OLED burn-in protection; any input wakes it
enabled = true
idle_dim_secs = 60                      # dim the screen
ken_burns_secs = 180                    # near-black with a slow drift
blank_secs = 600                        # black with a small clock that moves
power_save = true                       # from blank_secs on, pause animations (and VRR) until input

[display]
vrr_games_only = true                   # adaptive sync only while a game is in front

[input]
guide_hold_ms = 800                     # hold Guide this long for the task overview (200–5000)
session_hotkeys = true                  # Ctrl+Alt+Home / Insert / End in the session

[media_server]
art_cache_mb = 0                        # poster cache size on disk; 0 = 200 MB
mpv_args = []                           # your own mpv flags; set, they replace the generated profiles

[remote]                                # phone remote, off by default; see "Phone remote"
enabled = false                         # on the next start a token is written here, then open
port = 8765                             # http://<this machine>:8765/#<token> on the phone

[tv]                                    # the TV's own streaming apps; see "Streaming apps on the TV"
url = ""                                # Home Assistant, e.g. "http://homeassistant.local:8123"
token = ""                              # a long-lived access token
entity = ""                             # e.g. "remote.living_room_tv"
input = ""                              # how the TV gets back to this machine

[launch_overrides."<tile id>"]          # custom launchers and catalog apps (not Steam games)
env = { MANGOHUD = "1" }
args = ["--verbose"]
```

### Phone remote

OmniDeck has no screen for this yet, so it takes one edit by hand:

1. Set `enabled = true` under `[remote]` in `config.toml` and restart OmniDeck. It writes a `token`
   into the same section.
2. On your phone, in the same network, open `http://<this machine>:8765/#<token>`.

It controls playback, volume and OmniDeck's own screens, not the app in front. Anyone with the token
can use it, and the connection is plain HTTP, so keep it to a network you trust.

### Streaming apps on the TV

A browser on Linux gets 1080p at most from the big streaming services; the app on the TV itself
gets 4K where the service and your plan have it. OmniDeck can open that app for you: you pick
the tile, the TV changes to its own Netflix, your controller works there, and **Guide** brings
OmniDeck back. It goes through [Home Assistant](https://www.home-assistant.io/), so no HDMI-CEC
adapter is needed.

1. In Home Assistant, set up the **Android TV Remote** integration for the TV (Android TV or
   Google TV) and note the name of its `remote.…` entity. Leave its option for reading the
   current app on.
2. In your Home Assistant profile, under *Security*, create a long-lived access token.
3. Fill in `[tv]` in `config.toml`. `input` is how the TV gets back to this machine: a link to the
   HDMI input, or the name of a key for `remote.send_command`, like `TV_INPUT_HDMI_2`. On TCL
   TVs the key did nothing and this link works for HDMI 2 (`…4128` at the end is HDMI 1,
   `…4640` HDMI 3):

   ```toml
   input = "content://android.media.tv/passthrough/com.tcl.tvinput%2F.passthroughinput.TvPassThroughService%2FHW1413744384"
   ```
4. `omnideck tv` says whether that works and which tiles open there, `omnideck tv --open <link>`
   and `omnideck tv --back` try it out.
5. Restart OmniDeck and set *Settings → Launchers → Streaming apps open* to **on the TV**. The row
   is only there once `[tv]` is complete.

It knows Netflix, Disney+, Max, Hulu, Prime Video, Apple TV+, Peacock and Paramount+; so far only
Netflix has been tried on a real TV. YouTube, Twitch and the like stay in the browser, which is
not limited there. `[tv.links]` adds an app or keeps one here:

```toml
[tv.links]                              # tile id = link to open on the TV
plex-web = "plex://"
hulu = ""                               # empty: always in the browser
```

| Controller | On the TV |
|---|---|
| D-pad, left stick | Arrows (held: they repeat) |
| A / ✕ · B / ◯ | OK · Back |
| Y / △ | Play / pause |
| L1 · R1 | Rewind · fast forward |
| L2 · R2 | Volume down · up |
| Start / Options | Menu |
| Guide / PS | Back to OmniDeck |

Backing out of the app to the TV's home screen also brings OmniDeck back. If the TV does not open
the app, the tile opens in the browser as usual and OmniDeck says why.

### Debug helpers

Headless, no window: `omnideck probe`, `scan`, `config`,
`catalog`, `gridart <appid>`, `media`, `mediasrv`, `watched <id> [--un]`, `mpvprofiles`, `tv`,
`bgprep <image>`, `logs`, `doctor` (and `omnideck --help` / `--version`).

## Privacy

OmniDeck has **no telemetry, no analytics, no crash reporting, no advertising ID, and no
account**. It ships no third-party tracking or analytics SDKs, and its license (GPL-3.0) has no arbitration clause
or terms of service. Logs stay on your machine.

Every network connection OmniDeck can make, with the setting that controls it:

| Connection | When | Who sees what | Control |
|---|---|---|---|
| **Your media server** (Jellyfin) | Only once you configure `[media_server]` (or have paired `jellyfin-mpv-shim`, whose pairing is reused) | Your own server sees browse/play/artwork requests, and what you watch in mpv and where you stopped | Off until configured |
| **Your TV** (Home Assistant) | Only once you configure `[tv]` and turn *Streaming apps open: on the TV* on, when you open such a tile and until you are back | Your own Home Assistant sees which app is opened and the buttons you press there | `streaming_on_tv`, **off by default** |
| **Sites and apps you launch** | When you open a tile (Netflix, YouTube, a SearXNG search, …) | That site, in the browser/app you launched | You choose what to open |
| **Web-tile icons** | When a web tile without a cached icon is shown | `icons.duckduckgo.com` and the site itself learn the tile's domain | `fetch_remote_icons`, **off by default** (Settings → Privacy → *Fetch site icons*) |
| **Update check** | Never, in this build: the check exists but nothing in the app runs it yet | `api.github.com` would see your IP and that you run OmniDeck | `check_updates`, **off by default** (Settings → Privacy → *Update checks*), is the opt-in an automatic check must honour |
| **Box art** (SteamGridDB) | When a game has no box art | `steamgriddb.com` sees your API key and the game: its Steam app id, or its title for Lutris, Epic, GOG and Amazon games | Off until you set `steamgriddb_key` |

Notes:

- With *Fetch site icons* off, tiles show their emoji (or an icon fetched earlier, from the
  local cache) and no request is made — not even a DNS lookup. There is no Google fallback.
  Turning it off also stops lookups already in progress: the open request is dropped, no
  further one is made, and nothing they fetched is kept.
- The **phone remote** (`[remote]`) is a LAN-only server *on* your machine, off by default;
  it makes no outbound connections. To show its URL, OmniDeck asks the kernel which local
  address routes outward (a UDP `connect()` that sends no packet).
- Apps you launch — browsers, Steam, Heroic, mpv, `jellyfin-mpv-shim` — have their own
  network behavior and privacy policies; OmniDeck does not add to or proxy their traffic.
- Before this release `check_updates` defaulted to on. An existing `config.toml` that already
  contains `check_updates = true` keeps that choice — set it to `false` (or use Settings) to
  opt out.

## A note on streaming quality

Commercial streaming on Linux uses Widevine **L3** (software DRM). Netflix plays at **up to
1080p** in supported Linux browsers ([Netflix Help](https://help.netflix.com/en/node/30081)),
and most services stop at **~1080p** too — **4K is not possible** in a Linux browser. Your
**own** media (Plex/Jellyfin/mpv) plays at full quality including 4K, which is exactly
where OmniDeck's media tuning shines. For 4K from a streaming service, let OmniDeck open
[the TV's own app](#streaming-apps-on-the-tv).

### Streaming enhancement (optional)

On a display above 1080p, OmniDeck can upscale a web tile with gamescope. It is **off by
default** and set per tile: focus the tile, open its info sheet (`R1` or `I`) and press the
**Enhancement** button to step through the choices.

| Choice | What it does |
|---|---|
| **Off** | Normal launch |
| **Auto** | NIS on NVIDIA, FSR on AMD and Intel, SGSR on Qualcomm; another filter if gamescope lacks that one |
| **NIS / FSR / SGSR** | Always that filter |

Auto matches the filter to the GPU vendor. That is a rule of thumb, not a measured quality
ranking: all three run on any of these GPUs, so try them and keep the one you like.

The tile then runs in its own 1080p gamescope, scaled to the display. Other apps, games, web
searches and the display mode are unaffected. You need:

- `gamescope` with the filter you chose and its SDL backend, or its Wayland backend on a
  Wayland desktop (`gamescope --help` lists both; older releases have no SGSR)
- a Chromium-family browser (Firefox has no app mode)
- a display larger than 1920x1080 in both directions

If something is missing, the tile opens normally. The info sheet says so, and why, as soon as you
pick a choice. If gamescope gives up after the launch, the tile reopens normally by itself and the
reason is waiting on Home.

Good to know:

- **You sign in again.** Each enhanced tile has its own browser profile in
  `~/.local/share/omnideck/pwa-profiles/`, because a browser that is already running would
  otherwise open the page in its existing window. Your extensions and logins don't carry over,
  and some browsers (Brave) may ask to enable Widevine again. A profile takes about 140 MB.
  Delete the tile's folder to reset it.
- It sharpens the picture; it does **not** unlock a higher-resolution stream. The whole page is
  scaled, text included.
- A new choice applies the next time the app starts. Until you close it, opening the tile brings
  the running one forward in a session, enhanced or not; on the desktop, switch to its window
  yourself.
- On the desktop an enhanced tile opens fullscreen.
- Cloud-gaming tiles (GeForce NOW, Xbox Cloud) are excluded, to avoid adding latency.

## Roadmap

- ✅ Real gamescope **session boot** validated on NVIDIA hardware (M2, 2026-07-02: boots from
  SDDM, renders, keyboard input + app launch work; the record, with what is still pending there, is
  in `packaging/M2-RESULTS.md`)
- App/streaming **icons** (favicons + bundled icon set) for non-game tiles
- Native/flatpak catalog expansion (verified Flathub IDs)
- **Packaging**: AUR first (the `PKGBUILD` is built in CI), then Flatpak and AppImage
- Screens for what is built but not reachable yet: sleep timer, audio output, PIN, config backup,
  pairing the phone remote
- Emulator game sources (Lutris and Heroic are imported); auto display-resolution scaling
- Eventually a cut-down **Windows** build (windowed launcher; no gamescope session)

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Contributions are under GPL-3.0-or-later.

## License

[GPL-3.0-or-later](LICENSE) © OmniDeck contributors.
