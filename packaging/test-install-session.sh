#!/usr/bin/env bash
# Unit test for install-session.sh's SDDM SessionDir resolution (--print-session-dirs).
# Builds fake SDDM config trees and checks the effective Wayland SessionDir list, the file
# that sets it, the install/link plan and the file the operator is told to fix. The
# expectations follow SDDM's own reader (src/common/ConfigReader.cpp: ConfigBase::load and
# loadInternal), not a generic INI parser. No root, no gamescope, no OmniDeck binary; safe in CI.
#
# Usage: ./packaging/test-install-session.sh
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="$here/install-session.sh"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

pass=0
fail=0

# Fresh fake root per case. Files: put <relative-path> <content>.
newroot() { root="$tmp/$1"; mkdir -p "$root"; }
put() { mkdir -p "$(dirname "$root/$1")"; printf '%b' "$2" >"$root/$1"; }

# Lines of --print-session-dirs for one kind (source|sessiondir|install|link|fix), space-joined.
plan() { OMNIDECK_SDDM_ROOT="$root" "$script" --print-session-dirs | awk -v k="$1" '$1 == k { print $2 }' | paste -sd' ' -; }

check() { # <case> <kind> <expected>
  local got
  got="$(plan "$2")"
  if [ "$got" = "$3" ]; then
    pass=$((pass + 1))
  else
    fail=$((fail + 1))
    printf 'FAIL %s [%s]\n  expected: %s\n  got:      %s\n' "$1" "$2" "$3" "$got"
  fi
}

L=/usr/local/share/wayland-sessions
U=/usr/share/wayland-sessions
INSTALL="$L/omnideck.desktop"
DROPIN=/etc/sddm.conf.d/zz-omnideck-sessiondir.conf

# The operator advice printed when no SDDM dir accepts the link. Sourced, so nothing runs;
# the --print-session-dirs argument keeps even a script without the sourcing guard from
# ever reaching the install steps.
advice() { (OMNIDECK_SDDM_ROOT="$root"; . "$script" --print-session-dirs >/dev/null; sddm_resolve; sddm_fix_advice) 2>&1; }
check_advice() { # <case> <grep -E pattern> [absent]  — absent: the pattern must NOT match
  local out hit=1
  out="$(advice)" || true
  grep -Eq -- "$2" <<<"$out" && hit=0
  if { [ "${3:-}" = absent ] && [ "$hit" = 1 ]; } || { [ "${3:-}" != absent ] && [ "$hit" = 0 ]; }; then
    pass=$((pass + 1))
  else
    fail=$((fail + 1))
    printf 'FAIL %s [advice %s /%s/]\n%s\n' "$1" "${3:-has}" "$2" "$out"
  fi
}

# 1. No SDDM config at all (GDM, or SDDM on compiled-in defaults): canonical dir only.
newroot none
check none sessiondir "$L $U"
check none install "$INSTALL"
check none link ""
check none source "(default)"
check none fix ""

# 2. CachyOS: default.conf (commented defaults) then general.conf overriding [Wayland]
#    SessionDir to /usr/share only — the reported bug. The entry must be linked there.
newroot cachyos
put usr/lib/sddm/sddm.conf.d/default.conf '[X11]\nSessionDir=/usr/local/share/xsessions,/usr/share/xsessions\n\n[Wayland]\n# Directory containing available Wayland sessions\n#SessionDir=/usr/local/share/wayland-sessions,/usr/share/wayland-sessions\n'
put usr/lib/sddm/sddm.conf.d/general.conf '[General]\nNumlock=on\n\n[Wayland]\nSessionCommand=/usr/share/sddm/scripts/wayland-session\nSessionDir=/usr/share/wayland-sessions\n'
put usr/lib/sddm/sddm.conf.d/zz-wayland.conf '[General]\nDisplayServer=wayland\n\n[Wayland]\nCompositorCommand=kwin_wayland --drm\n'
check cachyos sessiondir "$U"
check cachyos install "$INSTALL"
check cachyos link "$U/omnideck.desktop"
check cachyos source /usr/lib/sddm/sddm.conf.d/general.conf
check cachyos fix "$DROPIN"
check_advice cachyos "sudo tee $DROPIN"

# 3. A workaround by hand: an /etc drop-in restores both dirs; /etc wins over /usr/lib.
newroot dropin
put usr/lib/sddm/sddm.conf.d/general.conf '[Wayland]\nSessionDir=/usr/share/wayland-sessions\n'
put etc/sddm.conf.d/zz-autologin.conf '[Autologin]\nUser=me\nSession=omnideck\n\n[Wayland]\nSessionDir=/usr/local/share/wayland-sessions,/usr/share/wayland-sessions\n'
check dropin sessiondir "$L $U"
check dropin link ""
check dropin source /etc/sddm.conf.d/zz-autologin.conf
check dropin fix ""

# 4. /etc/sddm.conf is read last and beats every conf.d file.
newroot mainconf
put etc/sddm.conf.d/10-dirs.conf "[Wayland]\nSessionDir=$L\n"
put etc/sddm.conf '[Wayland]\nSessionDir=/opt/sessions\n'
check mainconf sessiondir "/opt/sessions"
check mainconf link "/opt/sessions/omnideck.desktop"
check mainconf source /etc/sddm.conf
check mainconf fix /etc/sddm.conf

# 4b. Review P2: the operator already followed the old advice (a drop-in that restores
#     /usr/local), but /etc/sddm.conf — read after every drop-in — still says /usr/share only.
#     The drop-in changes nothing, so the advice must name /etc/sddm.conf, not the drop-in.
newroot mainconf-overrides-dropin
put usr/lib/sddm/sddm.conf.d/general.conf "[Wayland]\nSessionDir=$U\n"
put etc/sddm.conf.d/zz-omnideck-sessiondir.conf "[Wayland]\nSessionDir=$L,$U\n"
put etc/sddm.conf "[Autologin]\nUser=me\n\n[Wayland]\nSessionDir=$U\n"
check mainconf-overrides-dropin sessiondir "$U"
check mainconf-overrides-dropin link "$U/omnideck.desktop"
check mainconf-overrides-dropin source /etc/sddm.conf
check mainconf-overrides-dropin fix /etc/sddm.conf
check_advice mainconf-overrides-dropin "Edit /etc/sddm.conf instead"
check_advice mainconf-overrides-dropin "SessionDir=$L,$U\$"
check_advice mainconf-overrides-dropin "sudo tee" absent

# 4c. An /etc/sddm.conf.d file that sorts AFTER the drop-in name wins over it too.
newroot late-dropin
put etc/sddm.conf.d/zzz-local.conf "[Wayland]\nSessionDir=$U\n"
check late-dropin source /etc/sddm.conf.d/zzz-local.conf
check late-dropin fix /etc/sddm.conf.d/zzz-local.conf
check_advice late-dropin "Edit /etc/sddm.conf.d/zzz-local.conf instead"

# 4d. ...while one that sorts BEFORE it is overridden by the drop-in, so the drop-in is the fix.
newroot early-dropin
put etc/sddm.conf.d/50-dirs.conf "[Wayland]\nSessionDir=$U\n"
check early-dropin source /etc/sddm.conf.d/50-dirs.conf
check early-dropin fix "$DROPIN"
check_advice early-dropin "reads it after /etc/sddm.conf.d/50-dirs.conf"

# 5. Files in a conf.d dir are read in byte order ("10-" before "9-"), last wins.
newroot order
put etc/sddm.conf.d/9-late.conf '[Wayland]\nSessionDir=/nine\n'
put etc/sddm.conf.d/10-early.conf '[Wayland]\nSessionDir=/ten\n'
check order sessiondir "/nine"

# 5b. ...by Qt's locale-aware collation, not byte order: case-insensitive ("B.conf" after
#     "a.conf", where C order puts it first) and "_" before "-" (C order: "-" first).
newroot collate
put etc/sddm.conf.d/B.conf '[Wayland]\nSessionDir=/from-B\n'
put etc/sddm.conf.d/a.conf '[Wayland]\nSessionDir=/from-a\n'
put usr/lib/sddm/sddm.conf.d/x-a.conf '[Wayland]\nSessionDir=/dash\n'
put usr/lib/sddm/sddm.conf.d/x_a.conf '[Wayland]\nSessionDir=/underscore\n'
check collate sessiondir "/from-B"
newroot collate2
put usr/lib/sddm/sddm.conf.d/x-a.conf '[Wayland]\nSessionDir=/dash\n'
put usr/lib/sddm/sddm.conf.d/x_a.conf '[Wayland]\nSessionDir=/underscore\n'
check collate2 sessiondir "/dash"

# 5c. Every non-hidden file in a conf.d dir is read, whatever its name (SDDM does not filter
#     on *.conf): a leftover .pacnew counts and, sorting last here, wins. Dotfiles don't.
newroot anyname
put etc/sddm.conf.d/10-dirs.conf "[Wayland]\nSessionDir=$L,$U\n"
put etc/sddm.conf.d/10-dirs.conf.pacnew "[Wayland]\nSessionDir=$U\n"
put etc/sddm.conf.d/.zz-hidden.conf '[Wayland]\nSessionDir=/hidden\n'
check anyname sessiondir "$U"
check anyname source /etc/sddm.conf.d/10-dirs.conf.pacnew

# 6. Parsing as SDDM does it: [X11] SessionDir is ignored; whitespace and CRLF are trimmed;
#    '#' starts a comment anywhere on a line; empty and duplicate list entries and trailing
#    slashes don't count; ';' is no comment char but ";SessionDir" isn't the key either.
newroot parse
put etc/sddm.conf.d/a.conf '[X11]\nSessionDir=/x11-only\n'
put etc/sddm.conf.d/b.conf ' [Wayland] \r\n ; SessionDir=/commented\r\n  SessionDir  =  /a/ , /b//,, /a ,/c # /d\r\n[X11]\nSessionDir=/also-x11\n'
check parse sessiondir "/a /b /c"
check parse link "/a/omnideck.desktop /b/omnideck.desktop /c/omnideck.desktop"

# 6b. Section names are matched verbatim: "[ Wayland ]" is a different section, so its
#     SessionDir is ignored and the built-in default stays.
newroot spaced-section
put etc/sddm.conf '[ Wayland ]\nSessionDir=/spaced\n'
check spaced-section sessiondir "$L $U"

# 6c. The pre-0.14 section name [WaylandDisplay] is still read as [Wayland].
newroot legacy-section
put etc/sddm.conf '[WaylandDisplay]\nSessionDir=/legacy\n'
check legacy-section sessiondir "/legacy"

# 6d. Quotes are part of the path for SDDM (it doesn't strip them), so a quoted entry is a
#     relative path it can't use: never a link target.
newroot quoted
put etc/sddm.conf '[Wayland]\nSessionDir="/q",/r\n'
check quoted sessiondir '"/q" /r'
check quoted link "/r/omnideck.desktop"

# 7. A list that already contains the canonical dir (anywhere) needs no link.
newroot listed
put etc/sddm.conf "[Wayland]\nSessionDir=$U,$L/\n"
check listed sessiondir "$U $L"
check listed link ""

# 8. An empty SessionDir= is an empty list for SDDM (not its built-in default): it scans
#    nothing, there is nowhere to link, and the file that emptied it is the one to fix.
newroot empty
put etc/sddm.conf '[Wayland]\nSessionDir=\n'
check empty sessiondir ""
check empty link ""
check empty source /etc/sddm.conf
check empty fix /etc/sddm.conf
check_advice empty "SessionDir=$L\$"

# 9. Unknown flags are rejected instead of being taken as the binary path.
if "$script" --bogus >/dev/null 2>&1; then
  fail=$((fail + 1)); echo "FAIL flags: --bogus was accepted"
else
  pass=$((pass + 1))
fi

# 9b. LightDM and ly only look in /usr/share, whatever an unused SDDM's settings say.
for dm in lightdm ly sddm gdm; do
  newroot "dm-$dm"
  put etc/sddm.conf "[Wayland]\nSessionDir=$L\n"
  mkdir -p "$root/etc/systemd/system"
  ln -s "/usr/lib/systemd/system/$dm.service" "$root/etc/systemd/system/display-manager.service"
  case "$dm" in lightdm | ly) check "dm-$dm" link "$U/omnideck.desktop" ;; *) check "dm-$dm" link "" ;; esac
done

# 10. The binary is written into the launcher as a whole path: the session starts in another
#     folder. A link stays a link; a folder or a plain file is no binary.
check_binary() { # <case> <argument> <expected>
  local got
  got="$(cd "$tmp/bin" && . "$script" --print-session-dirs >/dev/null && find_binary "$2")" || got=none
  if [ "$got" = "$3" ]; then pass=$((pass + 1)); else fail=$((fail + 1)); printf 'FAIL binary %s\n  expected: %s\n  got:      %s\n' "$1" "$3" "$got"; fi
}
mkdir -p "$tmp/bin/sub dir"
printf '#!/bin/sh\n' >"$tmp/bin/sub dir/omnideck"
chmod +x "$tmp/bin/sub dir/omnideck"
ln -s "sub dir/omnideck" "$tmp/bin/current"
: >"$tmp/bin/plain"
check_binary relative "./sub dir/omnideck" "$tmp/bin/sub dir/omnideck"
check_binary up "sub dir/../current" "$tmp/bin/current"
check_binary whole "$tmp/bin/sub dir/omnideck" "$tmp/bin/sub dir/omnideck"
check_binary folder "sub dir" none
check_binary plain plain none
check_binary missing nothing none

echo "install-session: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
