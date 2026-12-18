---
title: "02 — Headless RIFE benchmark on r2d2 → capacity table"
kind: ticket
status: done
created: 2026-12-15
updated: 2026-12-16
thread: t3-headless:feat-gpu-interpolation-f21223535160dc5d (Claude planning lane)
---

## Goal
Replace the estimate in spec §2.1 with measured synth/s, VRAM and init time for RIFE
ncnn/Vulkan on r2d2's 3090. This produces the `CAP[class]` and `need[class]` constants used by
tickets 03, 04 and 07. No display and no mpv.

## Depends on
00 (phase 1 approved and installed), 01 (harness dir exists).

## In scope
- `packaging/interp-bench/rife-bench.py` (run with `vspipe` or `python3`):
  - Builds `core.std.BlankClip(format=YUV420P8|YUV420P10, width, height, length=480,
    fpsnum=24000, fpsden=1001)`.
  - Adds per-frame variation, e.g. `std.Expr` noise or `std.Loop` over a short real clip if
    bestsource was approved, so nothing gets cached.
  - Sets `_ColorSpace` (1 or 9) and `_ColorRange=1` like mpv does.
  - Runs: YUV→RGBS (matrix from the prop) → `core.rife.RIFE(model=M, factor_num=k,
    gpu_thread=G, uhd=U, sc=False)` → select **synthesized frames only** → RGBS→YUV.
  - Times `out.get_frame(i)` over all frames with `concurrent` requests (`out.frames()` or
    vspipe with `-r` / requests). The implementer checks `vspipe --help` on R81 for flag names.
  - Reports synth/s = synthesized frames / wall. Init time = time to the first output frame.
    Peak VRAM comes from `nvidia-smi -lms 200` in parallel. CPU cores come from /proc deltas.
- **Matrix:**
  - Models 23 (v4.6), 65 (v4.22-lite), 70 (v4.25-lite), 72 (v4.26).
  - Sizes: 1280×720, 1920×1080, 3840×2160 (U=0 and U=1), 3840×1608 (U=1).
  - k ∈ {2, 3, 6}. `gpu_thread` ∈ {1, 2, 3}.
  - Cut the matrix if it runs long; fhd plus uhd for models 65 and 72 at G=2 is the minimum.
- **Run conditions:** only while nothing is playing (shim mpv `idle-active=true`) and llm-guard
  holds nothing. Before starting, run `llm-guard acquire bench` and confirm llama-swap is
  inactive with `systemctl is-active llama-swap`. Always `llm-guard release bench` at the end,
  including on error (trap).
- The guard stops llama-swap and ComfyUI for the whole run (delegate MCP calls to r2d2 fail
  meanwhile), so the coordinator tells Andrew the window before it starts. Budget ~15 min.
- Seek/re-init cost: time creating the RIFE node plus the first frame 5× in a row (this is what
  every mpv seek pays, spec §1).

## Out of scope
mpv. The TV. Host `tv-*` edits. TRT.

## Acceptance
- `measurements.md` has a "Headless RIFE (ncnn)" table with one row per (model, size, U, k, G):
  synth/s, output fps, init s, peak VRAM MiB, CPU cores, plus the exact command and date.
- The spec gets a dated **"Measured capacity"** addendum (update `../../index.md` §2.1 and §7,
  and do not silently overwrite the estimate):
  - the chosen default model and `gpu_thread`;
  - `CAP[sd|fhd|qhd|uhd]` (synth/s) and `need[class]` (peak VRAM + 1 GiB);
  - which spec §6 targets are feasible per mode.
- `llm-guard status` after the run shows `holders(0)` and restores the units, or the run log
  says why not.

## Files
`packaging/interp-bench/rife-bench.py`, `packaging/interp-bench/README.md`,
`artifacts/gpu-interpolation/measurements.md`, `artifacts/gpu-interpolation/index.md` (addendum).

## Rollback
Delete the bench script. No host state changes beyond a released guard.

## Walkthrough (2026-12-16, implementation lane)
- **Result:** the capacity addendum is at the end of `../../index.md`; the full table is in
  `../../measurements.md`. Default: model 23 (v4.6), gpu_thread 1. CAP: sd 66, fhd 34,
  uhd ~8 synth/s. Only ×2 (→47.95) fits, and at fhd only at the edge of the 0.7 rule.
- **Not obvious:**
  - gpu_thread ≥ 2 faults the GPU (Xid 13, then device lost) about every 40 s, and the plugin
    returns bad frames with no error. The bench marks such rows `valid: false`.
  - The `std` pass was stopped at row 20/30 when this showed up, and `followup`, `rel` and three
    single soak runs replaced the rest.
  - k = 3/6 rows were mostly skipped: per-synth cost does not depend on k (72 fhd k=3 G=2: 33.7,
    k=2 G=2: about 32).
  - The qhd class was not measured.
- **Review first:** the Xid attribution for the `std` rows is by timestamp (no per-row pid yet).
  `data/ticket-02/bench-run.log` plus `journalctl -k --since 01:26 --until 01:44` on r2d2 can
  re-check it.
- **Verify:** `python3 -m py_compile packaging/interp-bench/rife-bench.py`. On r2d2, while
  nothing plays and under `llm-guard acquire bench`:
  `python3 rife-bench.py --model 23 --size 1920x1080 --gpu-thread 1 --synth 1500` should give
  about 34 synth/s with `xid_lines: 0`.
