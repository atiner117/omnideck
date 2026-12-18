---
title: "GPU interpolation: ticket list"
kind: ticket
status: draft
created: 2026-12-15
updated: 2026-12-16
thread: t3-headless:feat-gpu-interpolation-f21223535160dc5d (Claude planning lane)
---

Dependency order. Spec: [`../index.md`](../index.md).

| # | Ticket | Depends on | Touches |
|---|---|---|---|
| 00 | [Package install list for Andrew's approval](00-package-approval/index.md) | — | nothing (approval gate) |
| 01 | [Baseline CPU measurement + measurement harness + test clips](01-baseline-and-harness/index.md) | — | repo `packaging/interp-bench/`, r2d2 `~/Videos/interp-test/` (data only) |
| 02 | [Headless RIFE benchmark → capacity table](02-headless-rife-benchmark/index.md) | 00 approved+installed, 01 | repo harness, `measurements.md` |
| 03 (done) | [Host: `ai` mode in tv-interpolate.vpy](03-host-rife-vpy/index.md) | 02 | r2d2 `tv-profiles/tv-interpolate.vpy` |
| 04 (done) | [Host: tv-toggles.lua ai mode, guard, preflight, watchdog, F9](04-host-toggles-ai-mode/index.md) | 03 | r2d2 `tv-profiles/tv-toggles.lua`, `input.conf` |
| 05 (done) | [Host: GPU shader upscalers on F5](05-host-gpu-upscalers/index.md) | 00 (shader downloads), 04 | r2d2 `shaders/`, `tv-toggles.lua` |
| 06 (in progress: couch items) | [Host: end-to-end matrix on the TV + HDR check](06-host-e2e-matrix/index.md) | 04, 05; D6 | `measurements.md` only |
| 07 (in progress: implemented + [review fixup](07-repo-gpu-profile/fixup-review/index.md), PR pending) | [Repo: interpolate-rife.vpy template + toggles + tests](07-repo-gpu-profile/index.md) | 02 (capacity), 03/04 (proven logic) | `src-tauri/profiles/*`, `media_profiles.rs`, `cli.rs` |
| 08 | [Optional phase 2: TensorRT via API4 vs-mlrt fork](08-trt-phase2-spike/index.md) | D1 phase-2 yes, 02 shows ncnn short | r2d2 packages (approval), `.vpy` engine branch |
