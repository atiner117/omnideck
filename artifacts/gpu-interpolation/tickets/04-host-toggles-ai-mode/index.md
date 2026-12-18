---
title: "04 — Host: tv-toggles.lua ai mode, llm-guard sync, VRAM preflight, degrade ladder, watchdog, F9"
kind: ticket
status: done
created: 2026-12-15
updated: 2026-12-16
thread: t3-headless:feat-gpu-interpolation-f21223535160dc5d (Claude planning lane)
---

## Goal
F4 reaches the GPU path. It is gated so a busy GPU, a failure or a too-slow run degrades
visibly instead of freezing the picture.

## Depends on
03.

## Governing spec
§6 watchdog, §7, §9, §10. Product defaults follow D2/D3/D5. Until Andrew answers, implement
the *proposed* cycle and keep the startup default at today's `smooth`.

## In scope
Files: `r2d2:~/.config/jellyfin-mpv-shim/tv-profiles/tv-toggles.lua` and `../input.conf`
(documentation only). First `cp -n <f> <f>.bak-20261215` for both.

1. `qualities = {'off','smooth','ai'}`, plus `'ultra'` only if D3 says keep. F4 cycles. The
   user-data passed is `ai-<mode()>`.
2. Before appending an `ai` filter:
   - Run `~/.local/bin/llm-guard acquire mpv` **synchronously**
     (`mp.command_native{name='subprocess', playback_only=false, capture_stdout=true}`).
     This is idempotent and flock-serialized with llm-guard.lua's own acquire.
   - Then the VRAM preflight: `nvidia-smi --query-gpu=memory.free
     --format=csv,noheader,nounits`.
   - Below `need[class]` from ticket 02 (fallback values 3 GiB fhd / 6 GiB uhd): append
     `smooth` instead, with OSD `AI interp skipped: GPU busy (X GiB free) → smooth (CPU)`.
   - The class comes from `video-params/w,h` when known, else assume fhd.
3. Error handler (the existing `log-message` hook):
   - If the active mode was `ai`, remove `@tvinterp` and re-append `smooth` **once**, with OSD
     `AI interp failed → smooth (CPU)`.
   - A failure in `smooth` keeps today's behaviour (all filters off, "restored native video").
   - Guard against re-entrancy as today.
4. Watchdog per spec §6, using a periodic timer that runs only while `interp=='ai'`.
   - Step down by appending with an explicit target through a user-data suffix, e.g.
     `ai-1080p288-t72`, which the `.vpy` honours as a cap. Then fall to `smooth`, then off.
   - At most 2 steps per file. Remember the reached rung per resolution class in a Lua table.
5. F9 status:
   - Read the status JSON (`utils.read_file` / `io.open`).
   - Line 1: `TV <mode> | interp ai: rife v4.x 23.98→71.93 (est 71.9 fps)`.
   - Line 2: `drops 10s: N | VRAM free X GiB | scale <name>`.
   - Keep the existing F7/F8/F10/F11 hint line.
6. `mp.register_script_message('tv-interp', fn(mode))` and `('tv-scale', fn(name))` for
   deterministic tests. They change nothing else.
7. Seek heal: measure seek→`playback-restart` latency with heal on and off for `ai` (mpv
   already recreates VS on every seek). If heal adds > 300 ms, skip the heal for `ai` only, and
   note it in the spec.

## Out of scope
F5 shaders (ticket 05). Display-mode keys: F7/F8/F10/F11 logic must be unchanged (diff
review).

## Acceptance
- `luac -p tv-toggles.lua`, or `mpv --no-config --script=tv-toggles.lua --idle=once --vo=null`,
  loads without error and does not touch the TV. Check the log (`--log-file=/tmp/tvt.log`) for
  script errors.
- With the shim mpv idle and D6 approval, play clip A via the spec §11 standalone command:
  - `script-message tv-interp ai`: within 5 s, `vf` shows `user-data=ai-…` and the status JSON
    says `rife-ncnn`.
  - `nvidia-smi` shows mpv VRAM growth.
  - `journalctl -t llm-guard --since -2min` shows an acquire for mpv, or "already holding".
- Fault drills:
  - `OMNIDECK_RIFE_FORCE_MISSING=1` gives the `plugin-missing` OSD and smooth.
  - `OMNIDECK_RIFE_CAPACITY=10` makes the watchdog step down within ≤ 20 s and OSD it.
  - A fake low-VRAM preflight via an env stub such as `TV_TOGGLES_VRAM_FREE_MIB=1000`, a
    test-only override, gives the "GPU busy" path.
- Each drill gets a row in `measurements.md`.
- `diff -u tv-toggles.lua.bak-20261215 tv-toggles.lua` shows no change to the
  `request_mode`/F7–F11 code.

## Rollback
Restore both `.bak-20261215` files. The next mpv start picks them up. The running shim mpv only
reloads scripts on restart: do **not** restart the shim while Andrew is watching.

## Progress 2026-12-16 (implementation lane) — done

Superseding decisions: F4 is `off → smooth → ai → ultra → off`, the default stays `smooth` (D2/D5
revised, D3 keep ultra). GPU fault detection, a VRAM preflight and the two ticket-01 bugs were
added to scope by the coordinator.

Installed (backups `.bak-20261216`): `tv-profiles/tv-toggles.lua`, `mpv.conf`, `input.conf`.
Copies in [`host-snapshot/`](../../host-snapshot/), originals in `host-snapshot/orig/`.
Results: measurements.md → "Tickets 04/05" and "Ticket 06".

**Acceptance:**
- `luac -p` and a `--vo=null` load: no script errors. Met.
- `script-message tv-interp ai`: status within ~0.7 s (TRT fhd), engine in status, mpv VRAM
  grows (2056 MiB vs 507 smooth), llm-guard acquire runs synchronously before it. Met.
- Drills: plugin-missing, low-VRAM ("GPU busy"), watchdog step-down (forced ncnn ×6 → ×2 →
  smooth). Met (headless `--vo=null`; the watchdog also fired for real on the TV, E + FSRCNNX 8).
- `request_mode` and F7/F8/F10/F11 bindings unchanged (`diff` against the backup shows them
  byte-identical). Met.
- Seek heal: skipped for `ai` (mpv re-inits VS on every seek; TV seek → restart 616–646 ms with
  0 vf changes). Measured heal cost for ai was not needed: one TRT re-init is 0.5 s alone, above
  the 300 ms bar.

### Walkthrough
- **Load once:** the `scripts/tv-toggles.lua` symlink stays (scripts/ autoload is how
  `llm-guard.lua` already loads for casts); the `scripts-append` line left `mpv.conf`. Logs now
  show only `tv_toggles`.
- **Entering ai** (`F4`, `tv-interp ai`, file-loaded): `llm-guard acquire mpv` (sync), then
  `nvidia-smi memory.free` vs `need[trt][class]` → plain `ai-<mode>`; else vs `need[ncnn][class]`
  → `-encnn`; else smooth with "AI interp skipped: GPU busy (X GiB free)". Class = the frame the
  vpy sees after its display-bound downscale.
- **Status:** the vpy writes `$XDG_RUNTIME_DIR/omnideck-interp-status.json`; the Lua polls it
  (pid + user-data + time must match) and shows the engine OSD or the fallback reason. State is
  also published as `user-data/tv-toggles` for tests.
- **Faults → CPU smooth, latched until the next F4:** error-level messages from the
  vapoursynth/vf/lavfi prefixes, warn-level ones with GPU text (`vkQueueSubmit failed`, CUDA,
  TensorRT, out of memory, …), and a kernel Xid poll (`journalctl -k -g 'NVRM: Xid'` every 4 s,
  matching mpv's pid or Xid 79). ncnn writes its device-lost errors to stderr only, so the Xid
  poll is the detector for that case. A second failure in smooth keeps the old behaviour
  (filters off).
- **Watchdog (spec §6):** 2 s ticks, 8 s warm-up after any (re)init/seek/pause, 10 s window;
  drops > 1 % of T × span or mean est-vf-fps < 0.97 T. Step 1–2: `-t<floor(T)−1>` (rung
  remembered per class for the mpv process); no lower k or third trigger → smooth.
  `estimated-vf-fps` stays at T even when starved, so in practice drops trigger it.
- **Seek heal (CPU modes only):** ignores refresh seeks caused by our own vf changes (1.5 s
  window) and seeks while paused, which ended the ticket-01 loop; rapid seeks re-append once,
  0.4 s after the last restart.
- **F9:** mode, engine/class/src→T, est fps, drops in 10 s, VRAM free, effective scaler and its
  note, last fallback, the old denoise/deband/crop line and the F7–F11 hints.
- **Test hooks:** `tv-interp`, `tv-scale`, `tv-ai-engine trt|ncnn`, `tv-ai-force <hz>`; env
  `TV_TOGGLES_VRAM_FREE_MIB`, `TV_TOGGLES_AI_ENGINE`.
- **Rollback:** restore the three `.bak-20261216` files; the next mpv start picks them up.

## Review fixes 2026-12-16 (04b)
F4 trap, fallback swap, status re-read after seeks, position-based refresh-seek test, paused-seek
heal and bounded nvidia-smi/llm-guard calls fixed in `tv-toggles.lua` (backup
`.bak-20261216b`). Details and drills: [`../07-repo-gpu-profile/fixup-review/index.md`](../07-repo-gpu-profile/fixup-review/index.md),
[`../../data/ticket-04b/`](../../data/ticket-04b/).
