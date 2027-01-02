# M2 — gamescope session validation (do at the workstation)

Goal: confirm OmniDeck boots as a real 10‑foot **gamescope session**, shows its UI, launches
a game, and returns cleanly. This is the milestone that proves the whole concept.

## 0. Prereqs
- `gamescope` installed (`pacman -S gamescope`). OmniDeck runs a **plain** gamescope session —
  `gamescope-session-plus` / `--steam` is **not** used or required (see install-session.sh).
- A built binary: `cd ~/Projects/omnideck && bun run tauri build --no-bundle`.
- KMS active (NVIDIA modeset on — confirmed via `/sys/class/drm/card*-*` connectors).

## 0.5 Automated pre-flight (no logout needed)
```bash
./packaging/test-session.sh    # nested gamescope on your desktop, ~1 min
```
Boots OmniDeck in a **nested** gamescope window and drives the input paths end to end:
first paint (non-black), Ctrl+Alt+Home hide/show + Ctrl+Alt+End close (real X grabs),
and the gamepad Guide short-press/hold via a virtual uinput pad (real evdev, real gilrs).
Run it before every bare-metal session test — anything it catches is a bug you don't have
to log out for. What it CANNOT cover (this checklist's remaining value): display mode /
165 Hz (real EDID), a real Steam game launch + focus return (STEAM_GAME atom), suspend,
and the SDDM login flow itself.

## 1. Install the session
```bash
cd ~/Projects/omnideck
./packaging/install-session.sh        # writes session files to /usr/local/share (sudo)
```

## 2. (Recommended) make game launches fast — Steam in the session
OmniDeck is the session client, so Steam isn't auto‑started; `steam://rungameid` will cold‑start
Steam the first time (slow) and *may* not stamp the window. For a clean test, either:
- launch **Steam Big Picture** tile first (gets Steam running in‑session), then back out and launch a game; **or**
- we add "start Steam silently on session login" to the session file next (TODO if the cold path is flaky).

## 3. Boot it
- Log out → at SDDM, pick the **"OmniDeck"** session → log in.

## 4. What to observe (report back each)
0. **Display mode**: don't trust the footer fps meter for this — WebKitGTK paces the UI at
   ~60 fps under the default software compositing regardless of the panel (spikes of
   100/240 are frame-timing noise). The ground truth is one log line:
   `grep "session display mode" ~/.local/state/omnideck/omnideck.$(date +%F).log`
   (and gamescope's own view in `~/.local/state/omnideck/gamescope-session.log`).
   To let the UI itself animate above 60, try `export OMNIDECK_GPU_COMPOSITING=1` in
   `~/.config/omnideck/session.conf` — revert if the screen comes up black.
1. **Does the OmniDeck UI appear, or BLACK SCREEN?**
   - In **plain** gamescope mode a black screen is almost always a **GPU/render** issue, *not*
     the atom (the atom drives focus-*return* after a game exits, not first paint). See §6.
2. **Controller + keyboard** navigate the XMB?
3. **Launch a game** (Games → Enter/✕): does it appear fullscreen?
   - OmniDeck should show a **"Now playing"** card (bottom-right) once Steam reports the
     game running. That card is driven by the new exit watchdog (polls Steam's
     `registry.vdf`), so its appearance confirms the watchdog detected the launch.
4. **Close the game**: does focus **return to OmniDeck**, or does gamescope hang on the last frame?
   - On exit the watchdog emits `app-exited` (the "Now playing" card disappears) and
     **re-stamps `STEAM_GAME=769`** on our window to nudge gamescope to refocus us.
   - Report which happens: (a) clean return to OmniDeck, (b) returns but card lingers,
     (c) gamescope hangs on the last frame. Each is useful data.
5. **Power menu**: top-bar **⏻** (or via overlay) → **Exit OmniDeck** ends the session →
   SDDM. **Suspend** works without confirm; **Restart/Shut down** ask to confirm first.

## 5. Getting out / safety
- **A launched app holds the screen** (PWA/native): press the controller **Guide** button or
  **Ctrl+Alt+Home** — both go Home and leave the app open; the same press goes back to it.
  **Ctrl+Alt+End** closes everything that is open. (The chords are global X grabs, so they work
  even while the app has keyboard focus.)
- **Exit OmniDeck** (Settings) quits → back to SDDM.
- If stuck: `Ctrl+Alt+F3` → log in on the TTY → `loginctl terminate-user $USER` or `sudo systemctl restart sddm`.
- Uninstall the session entirely (matches what install-session.sh creates):
  ```bash
  sudo rm /usr/local/share/wayland-sessions/omnideck.desktop /usr/local/bin/omnideck-session \
    /usr/local/bin/omnideck-session-child
  ```
  plus the symlink in SDDM's session dir if the installer made one (its `To remove:` line
  lists it; see `packaging/README.md` → SDDM's `SessionDir`).

## 6. If black screen — it's almost certainly GPU/render (not the atom)
In **plain** gamescope mode the window doesn't need `STEAM_GAME` to be *shown* — that atom drives
focus-*return* after a game exits (§4.4), not first paint. A black screen is a WebKitGTK/NVIDIA
render problem:
- Capture logs first: `journalctl --user -b | grep -iE 'omnideck|gamescope|webkit'`.
- A/B the compositing mode: software paint is the default on NVIDIA; if the screen is blank, try
  GPU compositing by launching with `OMNIDECK_GPU_COMPOSITING=1` (and vice-versa). See
  `ensure_gpu_env` in `src-tauri/src/gpu.rs`.
- The session-aware NVIDIA env is applied automatically (dmabuf-disable on X11/gamescope;
  `__NV_DISABLE_EXPLICIT_SYNC` on Wayland). If still black, record your `XDG_SESSION_TYPE`, GPU
  vendor, and driver in `M2-RESULTS.md` — that's the data that pins the fix.

## 7. Logs
- Session/client stderr → the systemd journal: `journalctl --user -b | grep -iE 'omnideck|gamescope'`
- Look for `[omnideck] gilrs ready`, `STEAM_GAME=769 set`, and any WebKit/gamescope errors.
- Watchdog trail per game launch: `watchdog: '<name>' is running` → `watchdog: '<name>'
  exited — refocusing OmniDeck`. If you see "never reported running", the registry path or
  the running-flag heuristic needs adjusting for this Steam version (note the appid).

## What a PASS looks like
UI shows on boot → controller navigates → game launches fullscreen → returns to OmniDeck on exit →
Exit OmniDeck returns to SDDM. Any step that fails is exactly the useful data to bring back.
