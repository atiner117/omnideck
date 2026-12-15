---
title: "install-session.sh: honor SDDM's effective Wayland SessionDir"
kind: walkthrough
status: done
created: 2026-10-14
updated: 2026-12-15
thread: claude-code:omnideck-sddm-sessiondir (branch fix/install-session-sddm-sessiondir)
---

## Problem

CachyOS ships `/usr/lib/sddm/sddm.conf.d/general.conf` with `[Wayland]
SessionDir=/usr/share/wayland-sessions`. install-session.sh only wrote
`/usr/local/share/wayland-sessions`, so the greeter never listed OmniDeck and autologin
failed ("Unable to find autologin session entry"). Reproduced on ares, whose live config
resolves to `/usr/share/wayland-sessions` only.

## Change areas

1. `packaging/install-session.sh`: `sddm_conf_files` (SDDM's read order and file set),
   `sddm_read_session_dir` (SDDM's line parser; records the effective value and its source
   file), `sddm_resolve` (effective dir list, whether it contains /usr/local, link targets,
   and the file to fix), `sddm_fix_advice`. The entry is still written to /usr/local (GDM,
   immutable distros); when SDDM's list omits it, a symlink goes into the first listed dir
   that accepts it, else the advice names the file that actually decides SessionDir.
   (Rewritten 2026-12-15; the first version is described by the fixups table below.)
2. `--print-session-dirs` (no root) and `OMNIDECK_SDDM_ROOT` (fixture prefix); `--help`;
   unknown `-flags` rejected instead of being treated as the binary path.
3. `packaging/test-install-session.sh` (51 checks over 17 fixture trees) + CI job
   `install-session` in packaging.yml.
4. `packaging/README.md` (new) documents the resolution, the drop-in override and autologin.

## Gotchas

- `ln -sfn` replaces an existing regular `omnideck.desktop` in the SDDM dir (ares has a
  hand-installed copy from Jun 23 in /usr/share/wayland-sessions); that is intended — one
  source of truth.
- If both GDM and a non-default SDDM list exist, GDM may list the entry twice (/usr/local
  + the link in /usr/share). Accepted edge case.
- `/etc/sddm.conf` is read after /etc/sddm.conf.d, so a SessionDir there overrides the
  documented drop-in.

## Fixups 2026-12-15

Review P2 (remediation named only a drop-in that `/etc/sddm.conf` can override) and an
audit of the resolver against SDDM's real reader (`src/common/ConfigReader.cpp`,
`ConfigBase::load` + `loadInternal`; `QStringList` value reader) turned up these
mismatches, all fixed in `install-session.sh` and covered in `test-install-session.sh`:

| Was | SDDM actually | Now |
|---|---|---|
| only `*.conf` in each conf.d | every non-hidden file (`.pacnew` too) | every non-hidden file |
| C byte-order sort | `QDir::LocaleAware` (ICU collator) | `_sddm_sort_names`: CLDR-root order for ASCII names, checked against Perl `Unicode::Collate` |
| comments only at line start, `;` too | `#` anywhere; `;` is not a comment | `#` anywhere |
| `[ Wayland ]` trimmed to `[Wayland]` | section name verbatim | verbatim; `[WaylandDisplay]` aliased |
| quotes stripped | kept | kept; non-absolute entries are never link targets |
| empty `SessionDir=` → default | empty list | empty list |
| remediation always the drop-in | n/a | `sddm_resolve` records the source file and the `fix` file: the drop-in only when SDDM reads it after the source; `/etc/sddm.conf` or a later-sorting `/etc/sddm.conf.d` file otherwise |

`--print-session-dirs` gains `source` and `fix` lines. The script can be sourced for its
functions (guard after the definitions), which the test uses to check the advice text.

## Verify

```bash
./packaging/test-install-session.sh
./packaging/install-session.sh --print-session-dirs
```
The real install path was exercised in an `unshare -rm` namespace with bind-mounted
/usr/local/share/wayland-sessions, /usr/local/bin, /usr/share/wayland-sessions and a
passthrough `sudo`: link created on CachyOS config; read-only /usr/share → warning path.
Couch: on r2d2, remove the SessionDir line from zz-autologin.conf, rerun the installer,
restart SDDM, confirm autologin lands in OmniDeck.
