---
title: "06 — Host: end-to-end matrix on the TV, HDR10 passthrough check, defaults proposal"
kind: ticket
status: in-progress
created: 2026-12-15
updated: 2026-12-16
thread: t3-headless:feat-gpu-interpolation-f21223535160dc5d (Claude planning lane)
---

## Goal
Real-playback numbers for every target in spec §6 with `ai` vs CPU `smooth`, a verified HDR10
path, and a defaults table Andrew can approve (D2/D4/D5/D7).

## Depends on
04, 05. D6 (TV window).

## In scope
- Matrix, using `measure-mpv.sh` (60 s window, spec §11):

  | Clip | Mode (current, or one Andrew sets) | Runs |
  |---|---|---|
  | A 1080p SDR | 1080p288 | smooth (CPU, T=144) · ai at each feasible T (72, 96, 144 if CAP allows) |
  | A | 1080p144 (only if Andrew switches mode himself, D7) | smooth · ai |
  | B 4K HDR10 | 1080p288 (downscaled to 1080p in-filter) | smooth · ai |
  | B, C, D | 4k144 / 4k60 (**only once the 4K corruption todo is resolved**; otherwise skip) | off · smooth · ai (×2 if feasible) |

- **HDR check** on B with `ai` on and the session in HDR: `video-out-params` has `gamma=pq`,
  `primaries=bt.2020`, `video-target-params` reads PQ/BT.2020. Andrew eyeballs a bright
  highlight scene: no washed-out or tone-mapped look.
- Seek test: 5 seeks of ±30 s in `ai`. Record seek→`playback-restart` ms (mean/max) and
  whether `avsync` settles under 50 ms within 3 s.
- Optional OOM drill, only with Andrew's OK because it starts a large model during the test:
  1. `llm-guard release mpv`.
  2. `sudo -n systemctl start llama-swap`.
  3. Load a ~20 GB model through the API (the key comes from the llama-swap consumer key
     tooling; never print it).
  4. Seek in `ai`. Expect the preflight or the error handler to fall back to smooth with OSD.
  5. Restore with `llm-guard acquire mpv`.
- Proposal table "defaults per display mode" (startup mode, F4 cycle, T per class, F5 default)
  for Andrew. Give it **as a proposal**; do not apply defaults beyond what tickets 03/04
  already set.

## Out of scope
Display-mode switching by the agent (F7/F8/F10/F11 or `omnideck-display`): Andrew does it, or
it is skipped. Nested gamescope. Any gamescope/DM restart.

## Acceptance
- `measurements.md` "E2E" table complete. Each row has: clip, mode, interp, T, est-vf-fps
  mean/min, drops/s, Δvo-delayed, cores, VRAM peak, GPU util, out/target gamma and primaries.
  Skipped rows say why.
- For every `ai` row adopted as a default: drops/s ≤ 0.1 and est-vf-fps ≥ 0.97 T.
- HDR row shows PQ/BT.2020 in both out and target params, or a filed finding with log excerpts
  (never the `path` property).
- The spec gets a dated "Results" addendum and the D2/D4/D5/D7 questions restated with numbers.

## Rollback
None needed (measurement only). If the optional OOM drill ran, verify `llm-guard status`
returns to the pre-test state.

## Progress 2026-12-16 (implementation lane) — agent part done, couch items open

Matrix, fault, seek and pause results: measurements.md → "Ticket 06". All on 1080p288, D6
standalone mpv, no cast during the session.

| Clip | smooth (CPU) | AI TRT | AI ncnn |
|---|---|---|---|
| A 1080p SDR | 143.86, 0 drops, 4.79 cores, 147 W | ×4 95.90, 0 drops, 1.46 cores, 2.0 GiB mpv VRAM, 65 % GPU, 312 W | ×2 47.95, 0 drops, 0.64 cores, 1.0 GiB, 47 %, 248 W |
| E 720p SDR | (ticket 05 preview: 143.86, 0 drops) | ×6 143.86, 0 drops, 1.09 cores; + ravu 0 drops; + FSRCNNX 8 → capped to ravu, 0 drops | — |
| B 4K HDR10 → 1080p | 143.86, 0 drops, 6.14 cores; PQ/BT.2020 out + target | ×4 95.90, 0 drops, 2.21 cores, 2.9 GiB, 70 %, 327 W; PQ/BT.2020 out + target | — |

**Open (needs Andrew):**
- Eyeball a bright HDR10 highlight with `ai` on (no washed-out or tone-mapped look).
- 4k144 and 4k60 rows (display-mode change): 1080p source ×3 → 71.93 with VO upscale, 4K source
  ×2 → 47.95 (borderline; the watchdog has to catch it), 4k60 passthrough + OSD hint.
- Optional OOM drill (starts a large model during playback).
- Feel: ×4 → 95.9 RIFE vs CPU smooth at 143.86 on real content.

**Defaults proposal (not applied; D2/D5 keep CPU smooth as the default):**

| Display mode | Startup | F4 ai target (TRT) | F5 default |
|---|---|---|---|
| 1080p288 | smooth (CPU) | 1080p / 4K→1080p ×4 = 95.9; 720p ×6 = 143.86 | lanczos (ravu if a 720p source and Andrew prefers it) |
| 1080p144 | smooth | 1080p ×3 = 71.93 | lanczos |
| 4k144 | smooth | 1080p ×3 = 71.93 · 4K ×2 = 47.95 (borderline) | lanczos. With AI on, both shaders exceed the estimated 4K budget (FSRCNNX 8 ≈ 423k, ravu ≈ 224k µs/s vs 186k), so F5 falls back to lanczos; with CPU smooth, ravu fits (224k ≤ 350k). The ×4 4K cost is an estimate to measure on the couch. |
| 4k60 | smooth | passthrough, OSD "use the TV's motion smoothing" | lanczos |
