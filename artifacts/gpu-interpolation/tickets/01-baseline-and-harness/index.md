---
title: "01 — Baseline CPU measurement, measurement harness, test clips"
kind: ticket
status: done
created: 2026-12-15
updated: 2026-12-16
thread: t3-headless:feat-gpu-interpolation-f21223535160dc5d (Claude planning lane)
---

## Goal
A repeatable 60 s measurement of the current CPU path, so every later change is compared with
the same tool on the same clips. No installs and no host-config edits.

## Governing spec
§11 (protocol and test media), §1 (live baseline caveat).

## In scope
1. **Repo, `packaging/interp-bench/`** (new; committed in the feature branch):
   - `measure-mpv.sh <ipc-socket|auto> <label> [seconds=60]`:
     - `auto` finds the newest mpv with `--input-ipc-server=` in `/proc/*/cmdline` (the shim
       socket is `/tmp/mpv<random>`, not the mpv.conf path).
     - Waits for `playback-restart` (poll `time-pos` advancing), skips 10 s, then samples 1 Hz.
       IPC samples cover the properties listed in spec §11. **Never `path`.**
     - In parallel it runs `nvidia-smi … -lms 1000` and samples the mpv PID's `/proc/<pid>/stat`
       utime+stime.
     - It writes `<label>.csv`, plus `<label>.summary` with these fields: Δdrops, drops/s,
       Δvo-delayed, mean/min `estimated-vf-fps`, mean cores, peak VRAM used, min VRAM free,
       mean GPU util, power, out/target params, and `vo-passes` (JSON, last sample).
     - Dependencies: bash, socat, jq, nvidia-smi only (all present on r2d2).
   - `README.md`: one paragraph, plus the exact commands of this ticket.
2. **Test clips on r2d2** (data only, `~/Videos/interp-test/`), cut on zeus and streamed from
   xena. For example (repeat for each):
   `ssh <media-server> "ffmpeg -nostdin -v error -ss 00:25:00 -i '<film>' -t 120 -map 0:v:0 -map 0:a:0 -c copy -f matroska -" | ssh r2d2 'cat > ~/Videos/interp-test/<name>.mkv'`
   - `A-1080p-sdr-h264.mkv` from a 1080p SDR H.264 film (pick a section with camera pans).
   - `B-2160p-hdr10.mkv` from a 2160p HDR10 film (full frame, no Dolby Vision).
   - `C-2160p-hdr10-scope.mkv` from a 2160p HDR10 scope (3840×1610) film.
   - `D-2160p-sdr10.mkv` from a 2160p SDR 10-bit film.
   - `E-720p-sdr.mkv`: re-encode clip A on zeus
     (`-vf scale=1280:720 -c:v libx264 -crf 16 -preset slow`) for the F5 upscaler tests.
3. **Baseline runs (CPU, current host config, no edits):** A at `smooth`, A at `ultra`,
   B at `smooth`, at the current mode `1080p288`.
   - Only when Andrew casts the clip himself (via Jellyfin web, then "Play on R2D2"), or with
     D6 approval for a standalone mpv (spec §11 command).
   - If neither is available yet, record the run as **skipped** and do not improvise.

## Out of scope
Installing anything. Editing `tv-*` files. Changing display mode.

## Acceptance
- `bash -n packaging/interp-bench/measure-mpv.sh` passes.
- `measure-mpv.sh auto dryrun 5` against the shim's idle mpv exits 0 and writes a CSV header
  plus 5 rows (values may be null while idle).
- `ssh r2d2 'cd ~/Videos/interp-test && for f in *.mkv; do ffprobe -v error -select_streams v:0 -show_entries stream=width,height,pix_fmt,r_frame_rate,color_transfer,color_primaries:stream_side_data=side_data_type -of compact "$f"; done'`
  shows B and C with `smpte2084/bt2020`. Mastering-display side data presence is recorded
  (answers spec §14 Q4).
- `artifacts/gpu-interpolation/measurements.md` has a "Baseline (CPU)" table: the summary
  fields for each run, or "skipped: no TV window".

## Files
`packaging/interp-bench/measure-mpv.sh`, `packaging/interp-bench/README.md`,
`artifacts/gpu-interpolation/measurements.md`.

## Rollback
`git rm -r packaging/interp-bench` and `ssh r2d2 rm -r ~/Videos/interp-test`.

## Walkthrough (2026-12-16, implementation lane)
- **What changed:** new `packaging/interp-bench/{measure-mpv.sh,README.md}` (and `rife-bench.py`
  for ticket 02), test clips A–E in `r2d2:~/Videos/interp-test/`, results in
  `../../measurements.md` and `../../data/ticket-01/`. No host config was touched.
- **Review first:** `measure-mpv.sh` only ever queries a whitelist of properties (`PROPS`,
  `pid`, `media-title`, `vo-passes`, `vf`). Check that `path` cannot be added by accident. The
  `query()` jq maps responses by `request_id` and drops broadcast events.
- **Not obvious:** an idle mpv (`idle-active=true`) skips the playback wait, which is how the
  dry-run acceptance passes. The shim has no mpv until a cast starts, so the dry run used a
  headless idle mpv. Startup drops are reported as the first-sample counter in the CSV (not
  in Δdrops).
- **Verify:** `bash -n packaging/interp-bench/measure-mpv.sh`; on r2d2
  `OUT_DIR=results ./measure-mpv.sh auto dryrun 5` against any idle mpv (rc 0, header + 5 rows).
