#!/usr/bin/env bash
# OmniDeck — automated nested-gamescope session pre-flight (companion to M2-SESSION-TEST.md).
#
# Runs OmniDeck inside a NESTED gamescope window on your desktop and drives the input paths
# that used to need a logout to test. Inside nested gamescope the app sees the exact same
# world as the real session (GAMESCOPE_WAYLAND_DISPLAY, private Xwayland, steamcompmgr
# focus-follows-mapping), so these are real tests of hotkey.rs / switcher.rs / gamepad.rs:
#
#   1. boot        OmniDeck window appears and paints non-black
#   2. kbd-hide    Ctrl+Alt+Home hides a launched app  (X grab → switcher unmap)
#   3. kbd-show    Ctrl+Alt+Home again brings it back  (remap)
#   4. kbd-close   Ctrl+Alt+End closes it              (watchdog pgid kill)
#   5. category    app→Home and overview Home reset the selected category (when OCR available)
#   6. mapped-back already-viewable app behind Home receives X focus on return
#      whose-*     the same for apps whose window is hard to attribute: in a container, in a
#                  session of its own, without a pid, started by a script that has ended, or
#                  nobody's at all
#   7. pad-home    Guide tap hides the app; next tap restores it without relaunch
#   8. pad-deck    Guide hold opens overview AT the threshold; app stays alive
#   9. pad-pick    A on the focused recent-app card brings it back
#  10. stick       left-stick up reaches the app as gilrs LeftStickY +1 (sign convention)
#  11. term-thaw   SIGTERM to OmniDeck (= gamescope session teardown) thaws a frozen hidden
#                  app before the process dies (signals.rs) — the app must leave state 'T'
#
# Still bare-metal only: display-mode/165 Hz (real EDID), real Steam launch + focus return
# (STEAM_GAME atom), suspend, SDDM login. Everything else regresses HERE first.
#
# Needs: gamescope, xdotool, imagemagick, cargo (test tools), /dev/uinput write access
# (packaging/60-omnideck-uinput.rules). Optional: tesseract for visual Home dashboard assertions. Steam note: the virtual pad is a real evdev device — a running desktop
# Steam may also see its Guide presses; close Steam for a clean run.
#
# The virtual pad is a real input device for the whole desktop. OmniDeck's own virtual keyboard
# and mouse (navpad.rs) would be too, and would type into whichever desktop window has focus
# while the pad drives the stub app, so OMNIDECK_NAVPAD=0 keeps them off here.
#
# Usage: ./packaging/test-session.sh [/path/to/omnideck-binary]
set -u

# Everything started here inherits this. A daemon that pauses GPU work while a game runs can
# use it to tell this run from real play.
export LLM_GUARD_IGNORE=1

here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="${1:-$here/src-tauri/target/release/omnideck}"
[ -x "$BIN" ] || { echo "✗ binary not found: $BIN  (build: bun run tauri build --no-bundle)"; exit 1; }
for tool in gamescope xdotool import magick; do
  command -v "$tool" >/dev/null || { echo "✗ missing tool: $tool"; exit 1; }
done

# Test tools (see the examples' headers): x11-stub = deterministic launch target (GTK/Qt
# dialogs re-map themselves after our unmap and flake the harness); virtual-pad = uinput
# gamepad. Built up front so cargo latency never sits inside a timed test step.
echo "building test tools (cargo) …"
cargo build -q --manifest-path "$here/src-tauri/Cargo.toml" --example x11-stub --example virtual-pad \
  || { echo "✗ cargo build of test tools failed"; exit 1; }
STUB_BIN="$here/src-tauri/target/debug/examples/x11-stub"
PAD_BIN="$here/src-tauri/target/debug/examples/virtual-pad"

RUN="$(mktemp -d "${XDG_RUNTIME_DIR:-/tmp}/omnideck-test.XXXXXX")"
FIFO="$RUN/control"
GSLOG="$RUN/gamescope.log"
mkfifo -m 600 "$FIFO"

PASS=0; FAIL=0
ok()   { echo "  ✓ $1"; PASS=$((PASS+1)); }
bad()  { echo "  ✗ $1"; FAIL=$((FAIL+1)); }

# Poll `eval $2` until success or $1 seconds elapse. Quiet; returns the condition's status.
wait_for() {
  local deadline=$((SECONDS + $1)); shift
  until eval "$@" >/dev/null 2>&1; do
    [ $SECONDS -ge $deadline ] && return 1
    sleep 0.3
  done
}

cleanup() {
  # Only ask a LIVE launcher to quit: a FIFO writer with no reader blocks in open() forever,
  # and after the term-thaw step the launcher is gone by design.
  if [ -p "$FIFO" ] && { [ -z "${APP_PID:-}" ] || kill -0 "$APP_PID" 2>/dev/null; }; then
    { echo quit > "$FIFO"; } 2>/dev/null &
  fi
  sleep 1
  [ -n "${GS_PID:-}" ] && kill "$GS_PID" 2>/dev/null
  [ -n "${STUB_PID:-}" ] && kill "$STUB_PID" 2>/dev/null
  [ -n "${FAKE_STEAM_PID:-}" ] && kill "$FAKE_STEAM_PID" 2>/dev/null
  # Keep the session log around when something failed — the temp dir is about to go.
  [ "${FAIL:-0}" -gt 0 ] && [ -f "$GSLOG" ] && cp "$GSLOG" /tmp/omnideck-test-last.log \
    && echo "  (session log saved to /tmp/omnideck-test-last.log)"
  rm -rf "$RUN"
}
trap cleanup EXIT

echo "── nested gamescope session (1280x720 window will appear) ──"
# gamepad=debug exposes the normalized axis values in the log for the stick check.
# The harness pad is uinput (virtual): keep it even when a real pad is plugged into this box.
OMNIDECK_NAVPAD=0 OMNIDECK_TEST_CONTROL="$FIFO" OMNIDECK_ALLOW_VIRTUAL_PADS=1 \
  RUST_LOG="info,omnideck_lib::gamepad=debug" \
  gamescope -W 1280 -H 720 --xwayland-count 1 \
  -- "$BIN" >"$GSLOG" 2>&1 &
GS_PID=$!

# The nested Xwayland display, from gamescope's own log line ("Starting Xwayland on :1").
if ! wait_for 15 "grep -q 'Starting Xwayland on' '$GSLOG'"; then
  echo "✗ gamescope did not start an Xwayland — log tail:"; tail -20 "$GSLOG"; exit 1
fi
NESTED="$(grep -o 'Starting Xwayland on :[0-9]*' "$GSLOG" | head -1 | grep -o ':[0-9]*')"
export DISPLAY="$NESTED"
echo "  nested display: $NESTED   (log: $GSLOG)"

# ── 1. boot: window mapped + non-black paint ──
if wait_for 30 "xdotool search --onlyvisible --name '^omnideck$' | grep -q ."; then
  APP_WID="$(xdotool search --onlyvisible --name '^omnideck$' | head -1)"
  APP_PID="$(xdotool getwindowpid "$APP_WID" 2>/dev/null || true)"   # _NET_WM_PID = the launcher
  if wait_for 30 "import -silent -window '$APP_WID' '$RUN/boot.png' &&
                  magick '$RUN/boot.png' -format '%[fx:mean>0.02?1:0]' info: | grep -qx 1"; then
    ok "boot: OmniDeck window painted (not black)"
  else
    bad "boot: window mapped but stayed black — check $GSLOG / OMNIDECK_GPU_COMPOSITING"
  fi
else
  bad "boot: OmniDeck window never appeared"; tail -20 "$GSLOG"; exit 1
fi

# Launch/wait/find helpers for the stub app (goes through the REAL launch path via the
# FIFO test hook, so the watchdog owns its process group — required by switcher/hotkeys).
# The stub is examples/x11-stub.rs: one plain toplevel with _NET_WM_PID set (the property
# the switcher keys ownership on) that never re-maps itself — see its header for why real
# toolkit dialogs (zenity) flake here while real launch targets don't.
stub_launch() {
  echo "launch $STUB_BIN omnideck-harness-stub" > "$FIFO"
  wait_for 10 "xdotool search --onlyvisible --name omnideck-harness-stub | grep -q ." || return 1
  # Track liveness by pid (from the window), never by pgrep -f: a command-line pattern
  # can match unrelated processes — including the shell running this script.
  STUB_PID="$(xdotool getwindowpid "$(xdotool search --name omnideck-harness-stub | head -1)")"
  # Viewable precedes focus in gamescope. Wait for the app to settle before pressing Guide.
  wait_for 8 "stable active_stub"
}
stub_visible() { xdotool search --onlyvisible --name omnideck-harness-stub 2>/dev/null | grep -q .; }
stub_alive()   { [ -n "${STUB_PID:-}" ] && kill -0 "$STUB_PID" 2>/dev/null; }
stub_kill()    { [ -n "${STUB_PID:-}" ] && kill "$STUB_PID" 2>/dev/null; }
active_deck() { [ "$(xdotool getactivewindow 2>/dev/null)" = "$APP_WID" ]; }
selected_category() {
  import -silent -window "$APP_WID" "$RUN/category.png" || return 1
  # OCR the selected label alone: full-screen OCR misses it among large game titles.
  magick "$RUN/category.png" -crop 320x120+360+330 +repage -resize 200% png:- |
    tesseract stdin stdout --psm 6 2>/dev/null |
    awk -v label="$1" '$0 == label { found=1 } END { exit !found }'
}
active_stub() {
  local win
  win="$(xdotool search --onlyvisible --name omnideck-harness-stub 2>/dev/null | head -1)"
  [ -n "$win" ] && [ "$(xdotool getactivewindow 2>/dev/null)" = "$win" ]
}

# True once `eval $1` holds across a 0.5 s gap — i.e. the state has actually settled, not
# just flickered true for one X round-trip. The switcher unmap and gamescope's focus refollow
# are separate async steps; reading between them is what made the naive check race.
stable() { eval "$1" >/dev/null 2>&1 && sleep 0.5 && eval "$1" >/dev/null 2>&1; }

# Press a chord/button ($1) and confirm the stub reached $2 ("hidden"|"shown"), stably. The
# switcher is only ever pressed by a human at human speed; firing the next toggle before the
# compositor finished the last one makes them race (two toggles 40 ms apart cancel out). So
# each step waits for a settled state before returning, and the caller pauses between steps.
toggle_expect() {
  local press="$1" want="$2" cond deadline
  # "shown" means in FRONT, not merely mapped: a mapped app behind Big Picture is the bug.
  case $want in hidden) cond="! stub_visible" ;; shown) cond="stub_visible && active_stub" ;; *) cond=$want ;; esac
  eval "$press"
  deadline=$((SECONDS + 6))
  until stable "$cond"; do
    if [ $SECONDS -ge $deadline ]; then
      echo "  diagnostic: wanted $want; stub windows / X map state:" >&2
      xdotool search --name omnideck-harness-stub 2>/dev/null | while read -r win; do
        xwininfo -id "$win" 2>/dev/null | sed -n '/Map State:/p' >&2
      done
      echo "  diagnostic: active X window: $(xdotool getactivewindow getwindowname 2>&1)" >&2
      return 1
    fi
    sleep 0.3
  done
  sleep 0.5   # let the compositor's focus refollow finish before the next chord
  return 0
}

# ── 2-4. keyboard chords (Ctrl+Alt+Home / End) ──
echo "── keyboard chords ──"
KEY="xdotool key --clearmodifiers"
if stub_launch; then
  # The grabbed Home chord goes home and then returns to the SAME live app. Insert opens
  # the overview; End is a separately invoked explicit close shortcut.
  toggle_expect "$KEY ctrl+alt+Home" hidden && ok "kbd-home: Ctrl+Alt+Home hid the app" || bad "kbd-home: app still visible"
  toggle_expect "$KEY ctrl+alt+Home" shown && ok "kbd-back: Ctrl+Alt+Home restored the app" || bad "kbd-back: app did not remap"
  toggle_expect "$KEY ctrl+alt+Insert" hidden && ok "kbd-overview: Insert opened recent apps" || bad "kbd-overview: app still visible"
  $KEY ctrl+alt+End
  if wait_for 8 "! stub_alive"; then ok "kbd-close: Ctrl+Alt+End closed the app (from the deck)"; else bad "kbd-close: process still running"; stub_kill; fi
  # Explicit close does not dismiss the overview. Clear it before the independent pad tests:
  # otherwise their first Guide tap cancels the OLD deck instead of toggling the NEW app.
  $KEY Escape
  sleep 0.5
else
  bad "kbd: stub app never appeared (test hook / launch path broken?)"
fi

# The backend's direction result must drive the UI category, not just expose OmniDeck's
# window with the old Games rail still selected. OCR is optional on hosts without tesseract.
if command -v tesseract >/dev/null; then
  echo "── Home dashboard category ──"
  $KEY h Right
  if wait_for 6 "selected_category Games" && stub_launch; then
    toggle_expect "$KEY ctrl+alt+Home" hidden
    if wait_for 6 "active_deck && selected_category Home"; then
      ok "category-tap: app-to-Home selected dashboard"
    else
      bad "category-tap: previous category remained selected"
    fi
    $KEY ctrl+alt+Insert
    sleep 0.5
    $KEY Escape
    if wait_for 6 "active_deck && ! stub_visible" && stub_alive; then
      ok "category-cancel: overview opened from Home stays Home on dismiss"
    else
      bad "category-cancel: stale snapshot reopened app from Home"
    fi
    toggle_expect "$KEY ctrl+alt+Home" shown
    toggle_expect "$KEY ctrl+alt+Insert" hidden
    $KEY Left Return
    if wait_for 6 "active_deck && selected_category Home" && stub_alive; then
      ok "category-overview: Home card selected dashboard without closing app"
    else
      bad "category-overview: Home card did not select dashboard"
    fi
    $KEY ctrl+alt+End
    wait_for 6 "! stub_alive" || stub_kill
  else
    if [ -f "$RUN/category.png" ]; then
      echo "  diagnostic: selected label OCR: $(magick "$RUN/category.png" -crop 320x120+360+330 +repage -resize 200% png:- | tesseract stdin stdout --psm 6 2>/dev/null | tr '\n' ',')" >&2
    fi
    bad "category: could not select Games or launch test app"
  fi
else
  echo "  – skipped category visual check: tesseract unavailable"
fi

# An app may be mapped *behind* an already-focused dashboard. Mapping it again is a no-op;
# the return-to-app path must explicitly perform a targeted focus-following map transition.
echo "── mapped background app focus ──"
if stub_launch; then
  xdotool windowunmap "$APP_WID"
  sleep 0.2
  xdotool windowmap "$APP_WID"
  if wait_for 5 "active_deck && stub_visible"; then
    $KEY ctrl+alt+Home
    if wait_for 6 "active_stub" && stub_alive; then
      ok "mapped-back: Guide shortcut refocused an already-mapped app"
    else
      bad "mapped-back: visible app stayed behind dashboard"
    fi
  else
    bad "mapped-back: test setup could not focus dashboard over visible stub"
  fi
  $KEY ctrl+alt+Home
  $KEY ctrl+alt+End
  wait_for 6 "! stub_alive" || stub_kill
else
  bad "mapped-back: stub app never appeared"
fi

# Whose window is it? OmniDeck launched all of these, but the window does not say so. Guide
# did nothing in any of them (Flatpak apps, Lutris games, glxgears).
echo "── whose window is it ──"
send() { echo "$1" > "$FIFO"; }   # not the chords: this is about windows, not keys
script() { printf '#!/bin/sh\n%s\n' "$2" > "$RUN/$1"; chmod +x "$RUN/$1"; }
S="$STUB_BIN omnideck-harness-stub"
script plain "exec $S"
script no-pid "exec $S no-pid"
script container "exec bwrap --dev-bind / / --proc /proc --unshare-pid $S"
script session "setsid $S & trap \"kill \$!\" TERM; wait; wait"   # as umu does it
script starter "$S & sleep 1"
script nobodys "setsid -f $S"
whose() { # whose NAME KEPT-BY-CLOSE
  echo "launch $RUN/$1" > "$FIFO"
  if ! wait_for 10 "stable active_stub"; then bad "whose-$1: stub app never appeared"; return; fi
  STUB_PID="$(pgrep -n -x x11-stub)"   # the window's own pid is missing or from inside a container
  sleep 2                              # past the end of the starter
  toggle_expect "send tap" "$2" && wait_for 5 "stable active_deck" \
    && toggle_expect "send tap" shown && ok "whose-$1: Home and back" || bad "whose-$1: Home and back"
  send hold
  wait_for 6 "stable active_deck" && sleep 0.5 && $KEY Escape && wait_for 6 "stable active_stub" \
    && ok "whose-$1: closing the overview returns to it" || bad "whose-$1: closing the overview returns to it"
}
for how in plain no-pid container session starter; do
  [ $how != container ] || bwrap --dev-bind / / --unshare-pid true 2>/dev/null || { echo "  – skipped whose-container: no bwrap"; continue; }
  whose $how hidden
  send close
  if wait_for 8 "! stub_alive"; then ok "whose-$how: close reaches it"; else bad "whose-$how: still running after close"; stub_kill; fi
  wait_for 6 "active_deck"; $KEY Escape; sleep 0.5
done
# Not ours: Home covers it without hiding it, and close leaves it alone.
behind() { stub_visible && active_deck; }
whose nobodys behind
send close; sleep 1
if stub_alive; then ok "whose-nobodys: close leaves it alone"; else bad "whose-nobodys: close killed a foreign app"; fi
stub_kill; wait_for 6 "active_deck"; $KEY Escape; sleep 0.5

# Steam client coexistence (couch bug 2026-09-29): Steam Big Picture is an UNOWNED window,
# stamped STEAM_GAME=769, mapped after OmniDeck. Without `-e`, gamescope gives every window an
# app id and focuses the most recently mapped one — so unmapping an owned app handed the
# screen to Steam, not Home. Stand-in: a stub started outside the launch hook (so the
# watchdog does not own it) carrying the same atom.
echo "── Steam client coexistence ──"
"$STUB_BIN" omnideck-fake-steam >/dev/null 2>&1 & FAKE_STEAM_PID=$!
if wait_for 8 "xdotool search --onlyvisible --name omnideck-fake-steam | grep -q ."; then
  xprop -id "$(xdotool search --name omnideck-fake-steam | head -1)" -f STEAM_GAME 32c -set STEAM_GAME 769
  if stub_launch; then
    toggle_expect "$KEY ctrl+alt+Home" hidden
    if wait_for 6 "stable active_deck"; then
      ok "steam-home: Home reached OmniDeck over a newer Steam window"
    else
      bad "steam-home: focus went to '$(xdotool getactivewindow getwindowname 2>&1)', not OmniDeck"
    fi
    toggle_expect "$KEY ctrl+alt+Home" shown && ok "steam-back: second tap restored the same app" \
      || bad "steam-back: app did not come back"
    # A live Steam game (any `reaper SteamLaunch`, even one OmniDeck did not launch) behind the
    # app: Guide still reaches Home, over the app, Steam and the game.
    sh -c 'sleep 30; true' SteamLaunch & FAKE_REAPER=$!
    # Map order newest-first must be app, Steam, deck — the deck re-map above made it newer.
    FAKE_WID="$(xdotool search --name omnideck-fake-steam | head -1)"
    STUB_WID="$(xdotool search --name omnideck-harness-stub | head -1)"
    xdotool windowunmap --sync "$FAKE_WID"; xdotool windowmap --sync "$FAKE_WID"
    xdotool windowunmap --sync "$STUB_WID"; xdotool windowmap --sync "$STUB_WID"
    wait_for 5 "stable active_stub"
    eval "$KEY ctrl+alt+Home"
    sleep 1.5
    if active_deck; then
      ok "steam-game: Home reached OmniDeck while a Steam game is live"
    else
      bad "steam-game: focus went to '$(xdotool getactivewindow getwindowname 2>&1)' with a game live"
    fi
    kill "$FAKE_REAPER" 2>/dev/null
    $KEY ctrl+alt+End
    wait_for 6 "! stub_alive" || stub_kill
  else
    bad "steam: stub app never appeared"
  fi
else
  bad "steam: fake Steam window never appeared"
fi
kill "$FAKE_STEAM_PID" 2>/dev/null; FAKE_STEAM_PID=
wait_for 6 "active_deck" || true

# ── 5-7. gamepad Guide button (virtual pad over uinput) ──
# Steam on the desktop sees global uinput and can open Big Picture over the nested test;
# run keyboard-only rather than touching the user's Steam session in that case.
echo "── gamepad Guide (virtual pad) ──"
if [ "${OMNIDECK_TEST_KEYBOARD_ONLY:-0}" = 1 ]; then
  echo "  – skipped: keyboard-only requested (desktop Steam can intercept the virtual Guide)"
elif [ -w /dev/uinput ]; then
  PAD="$PAD_BIN"
  if stub_launch; then
    toggle_expect "$PAD guide-short" hidden && ok "pad-home: Guide tap hid the app" || bad "pad-home: app still visible"
    toggle_expect "$PAD guide-short" shown && ok "pad-back: Guide tap restored the app" || bad "pad-back: app did not remap"
    # Hold long (3 s): overview opens at the threshold while still held; never close the
    # process. Guide release must not count as a short tap and undo the overview.
    eval "$PAD guide-hold 3000" & PAD_PID=$!
    if wait_for 6 "grep -q 'guide: hold — task overview' '$GSLOG' && ! stub_visible" && stub_alive && kill -0 "$PAD_PID" 2>/dev/null; then
      ok "pad-overview: Guide hold opened task overview while app stayed alive"
    else
      bad "pad-overview: hold failed to show overview or unexpectedly closed app"
    fi
    wait "$PAD_PID" 2>/dev/null
    toggle_expect "$PAD press-south" shown && ok "pad-pick: A on recent card restored the app" || bad "pad-pick: app did not remap"
    # Stick sign convention end to end: raw ABS_Y min (= physically up) must reach the app
    # as gilrs LeftStickY +1 — the value the UI (negating once) turns into "move up".
    eval "$PAD stick-up"
    if wait_for 3 "grep -qE 'axis LeftStickY = (0\.[89][0-9]?|1\.0*)' '$GSLOG'"; then
      ok "stick: up arrives as LeftStickY +1 (gilrs convention)"
    else
      bad "stick: LeftStickY +1 never seen in the log — sign convention broken"
    fi
  else
    bad "pad: stub app never appeared on relaunch"
  fi

  # ── 11. term-thaw: session teardown must not strand a frozen app ──
  # Guide tap hides the stub; it is silent, so the switcher SIGSTOPs it (state 'T'). Then
  # SIGTERM the launcher itself — exactly what gamescope does on teardown. signals.rs must
  # thaw the stub before the process dies: a stopped X client can't notice its display going
  # away, and gamescope then waits on it forever. LAST step: the launcher is gone afterwards.
  echo "── termination thaw (SIGTERM = session teardown) ──"
  stub_state() { awk '{ sub(/.*\) /, ""); print substr($0, 1, 1) }' "/proc/${STUB_PID:-0}/stat" 2>/dev/null; }
  if [ -z "${APP_PID:-}" ]; then
    bad "term-thaw: launcher pid unknown (no _NET_WM_PID on its window)"
  elif stub_launch; then
    if toggle_expect "$PAD guide-short" hidden && wait_for 4 "[ \"\$(stub_state)\" = T ]"; then
      kill -TERM "$APP_PID"
      if wait_for 6 "[ -n \"\$(stub_state)\" ] && [ \"\$(stub_state)\" != T ]"; then
        ok "term-thaw: SIGTERM to the launcher thawed the frozen hidden app (state $(stub_state))"
      else
        bad "term-thaw: hidden app still SIGSTOPped after the launcher got SIGTERM (state '$(stub_state)')"
      fi
      wait_for 6 "! kill -0 $APP_PID" && ok "term-thaw: launcher exited on SIGTERM" \
        || bad "term-thaw: launcher still alive 6 s after SIGTERM"
    else
      bad "term-thaw: stub was not hidden+frozen by the Guide tap (state '$(stub_state)') — nothing to thaw"
    fi
    stub_kill
  else
    bad "term-thaw: stub app never appeared"
  fi
else
  echo "  – skipped: no write access to /dev/uinput (see packaging/60-omnideck-uinput.rules)"
fi

echo
echo "── result: $PASS passed, $FAIL failed ──"
[ $FAIL -eq 0 ] && echo "Nested pre-flight PASS. Bare metal still owns: 165 Hz mode, Steam launch/return, suspend, SDDM login."
exit $((FAIL > 0))
