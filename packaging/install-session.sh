#!/usr/bin/env bash
# Install OmniDeck as a selectable gamescope session in your display manager (SDDM/GDM).
#
# OmniDeck runs as a *plain* gamescope session — gamescope composites OmniDeck's window
# directly and fullscreens it. We deliberately do NOT use `gamescope-session-plus`/`--steam`
# mode: that path only displays a window it accepts as a Steam game, so a normal app like
# OmniDeck just produces a black screen (gamescope has nothing focusable to show).
#
# Requires: gamescope   (Arch: pacman -S gamescope)
#
# Usage: ./install-session.sh [/path/to/omnideck-binary]
#          (auto-detects `omnideck` in PATH or a locally built release binary)
#        ./install-session.sh --print-session-dirs
#          print SDDM's effective Wayland SessionDir list and where the session entry
#          would go, then exit — no root, no binary or gamescope needed.
set -euo pipefail

# --- where the display manager looks for sessions ---------------------------------------
# The session entry always goes to /usr/local/share/wayland-sessions: GDM (via XDG_DATA_DIRS)
# and SDDM's built-in default scan it on every distro, and unlike /usr/share it stays writable
# on immutable distros (Bazzite/SteamOS), where /usr/share/wayland-sessions exists but is
# read-only.
#
# SDDM's list is configurable, though ([Wayland] SessionDir=, comma-separated), and distros
# override it: CachyOS ships /usr/lib/sddm/sddm.conf.d/general.conf with only
# /usr/share/wayland-sessions, so an entry in /usr/local is invisible to the greeter and
# autologin fails with "Unable to find autologin session entry". So: resolve the EFFECTIVE
# list the way SDDM does, and when it doesn't include the canonical dir, also symlink the
# entry into the first listed dir that accepts it. (`sddm --example-config` prints the
# compiled-in defaults, not the effective value, so it can't be used for this.)
CANONICAL_SESSION_DIR=/usr/local/share/wayland-sessions
SDDM_DEFAULT_SESSION_DIRS="/usr/local/share/wayland-sessions,/usr/share/wayland-sessions"
# The drop-in the installer recommends when it can't link the entry and a drop-in would win.
SDDM_DROPIN=/etc/sddm.conf.d/zz-omnideck-sessiondir.conf
# Test hook: prefix for SDDM's config paths, so --print-session-dirs can run on fixtures.
SDDM_ROOT="${OMNIDECK_SDDM_ROOT:-}"

# Trim leading/trailing whitespace from $1 into REPLY (no subshell per config line).
_trim() {
  local s="$1"
  s="${s#"${s%%[![:space:]]*}"}"
  s="${s%"${s##*[![:space:]]}"}"
  REPLY="$s"
}

# A config path as the operator knows it (without the OMNIDECK_SDDM_ROOT test prefix).
_shown() { printf '%s' "${1#"$SDDM_ROOT"}"; }

# Sort file names (stdin, one per line) the way SDDM orders a conf.d dir. SDDM lists it with
# QDir::LocaleAware, i.e. Qt's ICU collator, not byte order: letters compare case-
# insensitively (lowercase first on a tie), punctuation and symbols sort before digits, and
# digits before letters ("_" < "-" < "." < "0" < "a" < "B"). This is that (CLDR root) order
# for ASCII names; anything else sorts after the letters, by byte.
_sddm_sort_names() {
  LC_ALL=C awk '
    BEGIN {
      order = " _-,;:!?.\047\"()[]{}@*/\\&#%`^+<=>|~$0123456789abcdefghijklmnopqrstuvwxyz"
      for (i = 1; i <= length(order); i++) rank[substr(order, i, 1)] = sprintf("%03d", i)
      for (n = 1; n < 256; n++) ord[sprintf("%c", n)] = n
    }
    {
      prim = ""; tert = ""
      for (i = 1; i <= length($0); i++) {
        c = substr($0, i, 1); l = tolower(c)
        prim = prim ((l in rank) ? rank[l] : sprintf("%03d", 100 + ord[c]))
        tert = tert (c != l ? "1" : "0")
      }
      print prim "\t" tert "\t" $0
    }' | LC_ALL=C sort -t "$(printf '\t')" -k1,1 -k2,2 -k3 | cut -f3-
}

# SDDM's config files in the order it reads them (ConfigBase::load); a later file overrides
# an earlier one per key: every file in /usr/lib/sddm/sddm.conf.d, then every file in
# /etc/sddm.conf.d (each in _sddm_sort_names order), then /etc/sddm.conf. "Every file" is
# literal: SDDM does not filter on *.conf, so a stray .pacnew or .bak there is read too;
# only hidden (dot) files are skipped.
sddm_conf_files() {
  local d f names=()
  for d in "$SDDM_ROOT/usr/lib/sddm/sddm.conf.d" "$SDDM_ROOT/etc/sddm.conf.d"; do
    [ -d "$d" ] || continue
    mapfile -t names < <(for f in "$d"/*; do [ -f "$f" ] && printf '%s\n' "${f##*/}"; done | _sddm_sort_names)
    for f in "${names[@]}"; do
      if [ -r "$d/$f" ]; then printf '%s\n' "$d/$f"; fi
    done
  done
  f="$SDDM_ROOT/etc/sddm.conf"
  if [ -f "$f" ] && [ -r "$f" ]; then printf '%s\n' "$f"; fi
  return 0
}

# Read [Wayland] SessionDir across the given files exactly as SDDM's loadInternal parses
# them, into SDDM_SESSIONDIR_SET (0/1), SDDM_SESSIONDIR_VALUE and SDDM_SESSIONDIR_SOURCE (the
# file whose assignment is effective, i.e. the last one read). Per line: trim; a '#'
# anywhere starts a comment; "key=value" is an assignment (key and value trimmed);
# otherwise "[name]" opens a section. The section name is taken verbatim ("[ Wayland ]" is
# not [Wayland]); the pre-0.14 name [WaylandDisplay] still counts as [Wayland]. ';' is not a
# comment character, but ";SessionDir" is not the key either, so the effect is the same.
sddm_read_session_dir() {
  local f line section
  SDDM_SESSIONDIR_SET=0 SDDM_SESSIONDIR_VALUE="" SDDM_SESSIONDIR_SOURCE=""
  for f in "$@"; do
    section=General
    while IFS= read -r line || [ -n "$line" ]; do
      [ "$section" = WaylandDisplay ] && section=Wayland
      _trim "$line"; _trim "${REPLY%%#*}"; line="$REPLY"
      case "$line" in
        *=*)
          [ "$section" = Wayland ] || continue
          _trim "${line%%=*}"; [ "$REPLY" = SessionDir ] || continue
          _trim "${line#*=}"
          SDDM_SESSIONDIR_SET=1 SDDM_SESSIONDIR_VALUE="$REPLY" SDDM_SESSIONDIR_SOURCE="$f" ;;
        '['*']') section="${line:1:${#line}-2}" ;;
      esac
    done <"$f"
  done
  return 0
}

# The login manager in use, by the name of its service (sddm, gdm, lightdm, ly), or nothing.
login_manager() {
  local unit
  unit="$(readlink "$SDDM_ROOT/etc/systemd/system/display-manager.service" 2>/dev/null)" || return 0
  unit="${unit##*/}"
  printf '%s' "${unit%.service}"
}

# Resolve everything the installer needs from SDDM's config, into globals:
#   SDDM_FILES[]            config files in read order
#   SDDM_SESSIONDIR_SOURCE  file that sets the effective SessionDir ("" = built-in default)
#   SDDM_DIRS[]             effective Wayland session dirs, in SDDM's search order
#   SDDM_SCANS_CANONICAL    1 when SDDM_DIRS contains CANONICAL_SESSION_DIR
#   SDDM_LINK_DIRS[]        when it doesn't: the absolute dirs the entry may be linked into
#   SDDM_FIX_FILE           when it doesn't: the file whose SessionDir must change to put the
#                           canonical dir back on the list. That is the SDDM_DROPIN only when
#                           SDDM would read the drop-in AFTER the current source; a value in
#                           /etc/sddm.conf (read last) or in a later-sorting /etc/sddm.conf.d
#                           file would override the drop-in, so then it is that file itself.
# The value is split on ',' with each entry trimmed and empty ones dropped (SDDM's
# QStringList reader). An empty "SessionDir=" is an EMPTY list, not the default. Quotes are
# not stripped (SDDM doesn't), and trailing '/' and duplicates are ignored for comparison.
sddm_resolve() {
  local raw entry seen=" " parts=() src_name drop_name
  mapfile -t SDDM_FILES < <(sddm_conf_files)
  sddm_read_session_dir "${SDDM_FILES[@]}"
  if [ "$SDDM_SESSIONDIR_SET" = 1 ]; then raw="$SDDM_SESSIONDIR_VALUE"; else raw="$SDDM_DEFAULT_SESSION_DIRS"; fi
  SDDM_DIRS=() SDDM_LINK_DIRS=() SDDM_SCANS_CANONICAL=0 SDDM_FIX_FILE=""
  IFS=, read -r -a parts <<<"$raw"
  for entry in "${parts[@]}"; do
    _trim "$entry"; entry="$REPLY"
    while [ "${#entry}" -gt 1 ] && [ "${entry%/}" != "$entry" ]; do entry="${entry%/}"; done
    [ -n "$entry" ] || continue
    case "$seen" in *" $entry "*) continue ;; esac
    seen="$seen$entry "
    SDDM_DIRS+=("$entry")
    [ "$entry" = "$CANONICAL_SESSION_DIR" ] && SDDM_SCANS_CANONICAL=1
  done
  case "$(login_manager)" in
    '' | sddm* | gdm* | plasmalogin*) ;;
    # LightDM and ly never look in /usr/local, and SDDM's settings mean nothing to them.
    *) SDDM_SCANS_CANONICAL=1 SDDM_LINK_DIRS=(/usr/share/wayland-sessions); return 0 ;;
  esac
  [ "$SDDM_SCANS_CANONICAL" = 1 ] && return 0
  for entry in "${SDDM_DIRS[@]}"; do
    case "$entry" in /*) SDDM_LINK_DIRS+=("$entry") ;; esac  # SDDM can't use a relative one either
  done
  SDDM_FIX_FILE="$SDDM_ROOT$SDDM_DROPIN"
  case "$SDDM_SESSIONDIR_SOURCE" in
    "$SDDM_ROOT/etc/sddm.conf") SDDM_FIX_FILE="$SDDM_SESSIONDIR_SOURCE" ;;
    "$SDDM_ROOT/etc/sddm.conf.d/"*)
      src_name="${SDDM_SESSIONDIR_SOURCE##*/}" drop_name="${SDDM_DROPIN##*/}"
      if [ "$src_name" != "$drop_name" ] &&
         [ "$(printf '%s\n' "$drop_name" "$src_name" | _sddm_sort_names | tail -n 1)" = "$src_name" ]; then
        SDDM_FIX_FILE="$SDDM_SESSIONDIR_SOURCE"
      fi ;;
  esac
  return 0
}

# Operator instructions for when SDDM doesn't scan the canonical dir and no listed dir took
# the link. Names the file that actually decides SessionDir (SDDM_FIX_FILE), so the advice
# can't be silently overridden by /etc/sddm.conf. Needs sddm_resolve first.
sddm_fix_advice() {
  local want="$CANONICAL_SESSION_DIR" src fix
  [ "${#SDDM_DIRS[@]}" -gt 0 ] && want="$want,$(IFS=,; printf '%s' "${SDDM_DIRS[*]}")"
  src="$(_shown "$SDDM_SESSIONDIR_SOURCE")" fix="$(_shown "$SDDM_FIX_FILE")"
  echo
  echo "⚠ SDDM's Wayland SessionDir is set in $src to: ${SDDM_DIRS[*]:-(an empty list)}"
  echo "  No listed directory accepted a link, so SDDM will not list OmniDeck."
  if [ "$SDDM_FIX_FILE" = "$SDDM_SESSIONDIR_SOURCE" ]; then
    echo "  SDDM reads $fix after $(_shown "$SDDM_ROOT$SDDM_DROPIN"), so a drop-in would be"
    echo "  overridden. Edit $fix instead: in its [Wayland] section, set"
    echo "    SessionDir=$want"
  else
    echo "  Put the canonical dir on SDDM's list with a drop-in (SDDM reads it after $src):"
    echo "    sudo mkdir -p $(dirname "$fix")"
    echo "    printf '[Wayland]\\nSessionDir=%s\\n' '$want' | sudo tee $fix"
  fi
  echo "  Check with \`${BASH_SOURCE[0]} --print-session-dirs\`, then restart SDDM (or reboot)."
}

print_session_dirs() {
  local f d
  sddm_resolve
  for f in "${SDDM_FILES[@]}"; do printf 'config      %s\n' "$(_shown "$f")"; done
  if [ -n "$SDDM_SESSIONDIR_SOURCE" ]; then printf 'source      %s\n' "$(_shown "$SDDM_SESSIONDIR_SOURCE")"
  else printf 'source      (default)\n'; fi
  for d in "${SDDM_DIRS[@]}"; do printf 'sessiondir  %s\n' "$d"; done
  printf 'install     %s/omnideck.desktop\n' "$CANONICAL_SESSION_DIR"
  for d in "${SDDM_LINK_DIRS[@]}"; do printf 'link        %s/omnideck.desktop\n' "$d"; done
  if [ -n "$SDDM_FIX_FILE" ]; then printf 'fix         %s\n' "$(_shown "$SDDM_FIX_FILE")"; fi
  return 0
}

# The OmniDeck binary: the one given, else the one on PATH, else this checkout's build. Always a
# whole path, because the session starts in another folder; a link stays a link, so that a later
# build behind it is used.
find_binary() { # [path]
  local bin="${1:-}"
  [ -n "$bin" ] || bin="$(command -v omnideck 2>/dev/null || true)"
  [ -n "$bin" ] || bin="$(dirname "${BASH_SOURCE[0]}")/../src-tauri/target/release/omnideck"
  [ -f "$bin" ] && [ -x "$bin" ] && realpath -s -- "$bin"
}

# Sourced (packaging/test-install-session.sh does this): provide the functions only.
[ "${BASH_SOURCE[0]}" = "$0" ] || return 0

case "${1:-}" in
  --print-session-dirs) print_session_dirs; exit 0 ;;
  -h | --help) sed -n '2,/^set -euo/{/^set -euo/d;s/^# \{0,1\}//;p}' "${BASH_SOURCE[0]}"; exit 0 ;;
  -*) echo "✗ unknown option: $1 (try --help)" >&2; exit 2 ;;
esac

# --- locate the OmniDeck binary ---
BIN="$(find_binary "${1:-}")" || { echo "✗ OmniDeck binary not found. Pass it: ./install-session.sh /path/to/omnideck"; exit 1; }

command -v gamescope >/dev/null || {
  echo "✗ gamescope not found. Install it (Arch: pacman -S gamescope)."; exit 1; }

# Non-fatal: WebKitGTK plays the UI's sounds through GStreamer's autoaudiosink, which lives
# in gst-plugins-good — a package webkit2gtk does not depend on. Missing it is silent
# (literally: no error, no sound), so say so here where it can still be fixed cheaply.
if command -v gst-inspect-1.0 >/dev/null && ! gst-inspect-1.0 --exists autoaudiosink; then
  echo "⚠ GStreamer autoaudiosink not found — navigation sounds and ambient music will be"
  echo "  silent in the session. Install it (Arch: pacman -S gst-plugins-good)."
fi

# gamescope's client wrapper (runs OmniDeck, then thaws + terminates anything the deck
# switcher left SIGSTOPped so the session can actually end) — ships next to this script.
CHILD_SRC="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/omnideck-session-child.sh"
[ -r "$CHILD_SRC" ] || { echo "✗ $CHILD_SRC missing — it ships next to install-session.sh."; exit 1; }

# Canonical location (see the header above for why /usr/local; SDDM's list is handled below).
WAYLAND_SESSIONS="$CANONICAL_SESSION_DIR"
LAUNCHER=/usr/local/bin/omnideck-session
CHILD=/usr/local/bin/omnideck-session-child
sddm_resolve

echo "Installing OmniDeck gamescope session"
echo "  binary:   $BIN"
echo "  launcher: $LAUNCHER  (+ $CHILD)"
echo "  session:  $WAYLAND_SESSIONS/omnideck.desktop   (needs sudo)"
if [ "$SDDM_SCANS_CANONICAL" = 0 ]; then
  echo "  SDDM scans only: ${SDDM_DIRS[*]:-(nothing)}  (set in $(_shown "$SDDM_SESSIONDIR_SOURCE"))"
  echo "                   the entry is also symlinked into the first of those that accepts it"
fi

# Everybody has to read these, the login screen too. sudo adds the user's umask to its own.
umask 022
sudo mkdir -p "$WAYLAND_SESSIONS" "$(dirname "$LAUNCHER")"
sudo install -m755 "$CHILD_SRC" "$CHILD"

# Launcher: run gamescope as the session compositor, fullscreen, with OmniDeck as the
# sole client. No --steam. When OmniDeck quits, gamescope exits and you return to the
# greeter. `-f` fullscreens the app; gamescope uses the monitor's native resolution.
# OmniDeck runs under omnideck-session-child, which thaws switcher-frozen apps after it
# exits — otherwise gamescope waits forever on a SIGSTOPped process that ignores SIGTERM.
sudo tee "$LAUNCHER" >/dev/null <<EOF
#!/usr/bin/env bash
# OmniDeck gamescope session launcher (generated by install-session.sh).
# --force-windows-fullscreen sizes every launched app (incl. the full Brave browser, which
# otherwise opens windowed/pillarboxed) to fill the display.
# --adaptive-sync enables VRR when the display supports it (no-op otherwise).
#
# Without flags gamescope uses the display's EDID-*preferred* mode, which on many gaming
# monitors is 60 Hz even when the panel does 144/165. Put per-host overrides in
#   ~/.config/omnideck/session.conf   (sourced as bash), e.g.:
#     GAMESCOPE_FLAGS="-W 2560 -H 1440 -r 165 -O DP-3"
GAMESCOPE_FLAGS=""
CONF="\${XDG_CONFIG_HOME:-\$HOME/.config}/omnideck/session.conf"
[ -r "\$CONF" ] && . "\$CONF"
# Keep gamescope's own output (mode selection, VRR, Xwayland) — SDDM's session log is
# truncated per login, which left "did -r 165 apply?" unanswerable after the fact.
GSLOG="\${XDG_STATE_HOME:-\$HOME/.local/state}/omnideck/gamescope-session.log"
mkdir -p "\$(dirname "\$GSLOG")"
[ -f "\$GSLOG" ] && mv -f "\$GSLOG" "\$GSLOG.old"   # keep one previous session
# A custom wrapper that runs its own gamescope should use the same client line:
#   gamescope … -- $CHILD "$BIN"
# shellcheck disable=SC2086  # word-splitting GAMESCOPE_FLAGS is the point
exec gamescope -f --force-windows-fullscreen --adaptive-sync \\
  --xwayland-count 1 --hide-cursor-delay 3000 \$GAMESCOPE_FLAGS -- "$CHILD" "$BIN" > "\$GSLOG" 2>&1
EOF
sudo chmod 755 "$LAUNCHER"

# wayland-sessions entry — makes "OmniDeck" appear in the display-manager session list.
sudo tee "$WAYLAND_SESSIONS/omnideck.desktop" >/dev/null <<EOF
[Desktop Entry]
Name=OmniDeck
Comment=OmniDeck 10-foot media & game launcher (gamescope session)
Exec=$LAUNCHER
Type=Application
DesktopNames=gamescope
EOF
sudo chmod 644 "$WAYLAND_SESSIONS/omnideck.desktop"

# SDDM doesn't scan the canonical dir on this system (e.g. CachyOS): link the entry into the
# first dir SDDM does scan that accepts it, so the greeter lists it and autologin finds it.
SESSION_LINK=""
for d in "${SDDM_LINK_DIRS[@]}"; do
  if sudo mkdir -p "$d" 2>/dev/null && sudo ln -sfn "$WAYLAND_SESSIONS/omnideck.desktop" "$d/omnideck.desktop" 2>/dev/null; then
    SESSION_LINK="$d/omnideck.desktop"
    echo "  linked:   $SESSION_LINK -> $WAYLAND_SESSIONS/omnideck.desktop"
    break
  fi
done
if [ "$SDDM_SCANS_CANONICAL" = 0 ] && [ -z "$SESSION_LINK" ]; then
  sddm_fix_advice >&2
elif [ "${#SDDM_LINK_DIRS[@]}" -gt 0 ] && [ -z "$SESSION_LINK" ]; then
  echo "⚠ ${SDDM_LINK_DIRS[0]} accepted no link, so $(login_manager) may not list OmniDeck." >&2
fi

RM_LINK=""
[ -n "$SESSION_LINK" ] && RM_LINK=" \"$SESSION_LINK\""

cat <<EOF

✓ Installed. Log out and pick "OmniDeck" from your display manager's session list.
  OmniDeck fullscreens itself inside gamescope; quitting it (power menu) returns you here.

Optional: force a display mode (gamescope defaults to the EDID-preferred mode — often
60 Hz on high-refresh monitors). Create ~/.config/omnideck/session.conf with e.g.:
  GAMESCOPE_FLAGS="-W 2560 -H 1440 -r 165 -O DP-3"

To remove:  sudo rm "$WAYLAND_SESSIONS/omnideck.desktop" "$LAUNCHER" "$CHILD"$RM_LINK
EOF
