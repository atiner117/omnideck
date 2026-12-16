---
title: "05 — Host: GPU shader upscalers on F5, capped by output rate"
kind: ticket
status: done
created: 2026-12-15
updated: 2026-12-16
thread: t3-headless:feat-gpu-interpolation-f21223535160dc5d (Claude planning lane)
---

## Goal
F5 offers a GPU shader upscaler where it actually helps (720p/SD at 1080p modes, 1080p at 4K
modes). Its tier is limited so shader cost × output fps never starves RIFE or the VO.

## Depends on
00 (shader downloads approved), 04.

## Governing spec
§4, §10.

## In scope
1. Download the three approved `.glsl` files into `r2d2:~/.config/jellyfin-mpv-shim/shaders/`.
   Record the sha256 of each in `measurements.md`.
2. **Measure before choosing.** For each shader in {none/ewa_lanczossharp, FSRCNNX 8-0-4-1,
   FSRCNNX 16-0-4-1, ravu-zoom-ar-r3}, using clip E (720p) on the current 1080p mode and, only
   if a 4K mode is usable then, clip A on 4k144:
   - Set the shader via IPC (`change-list glsl-shaders set <file>`) on the test mpv (D6).
   - Read `vo-passes` after 20 s: the fresh-pass total in µs (avg and peak).
   - Repeat with interp `off` and `ai`.
   - Record whether the shader actually hooked (`vo-passes` lists its pass names) — for 1:1
     there will be none.
3. Admission rule from spec §4: `fresh_pass_total_µs × output_fps ≤ 350 000 µs` (≤ 35 % of
   each second of GPU time). Encode it as a per-shader max output fps in tv-toggles.lua,
   derived from the measurements and commented with the date.
4. `tv-toggles.lua` (back up first if not already backed up today):
   - Add the `ai` scale entry (the winning shader from step 2) to the F5 cycle in the spec §10
     order.
   - Setting it does `glsl-shaders` = that file plus `scale=ewa_lanczossharp` for the
     remainder. Leaving it clears `glsl-shaders`.
   - If output fps > the shader's cap, use the next cheaper shader or none, with OSD
     `GPU upscaler capped at <fps> fps → <name>`.
   - With no upscale (video size ≥ display size), the OSD notes it.

## Out of scope
In-filter upscaling (rejected in spec §4). ArtCNN and Anime4K unless Andrew asks (anime).

## Acceptance
- `measurements.md` "Upscaler cost" table: shader × resolution pair × interp mode → fresh-pass
  µs avg/peak, `vo-delayed-frame-count` Δ over 60 s, GPU util.
- With clip E on the 1080p mode: F5 to `ai` shows the shader's passes in `vo-passes`. Δ
  `vo-delayed-frame-count` = 0 over 60 s with interp `off`, and also with `ai` if the cap
  allows.
- F1 reset clears `glsl-shaders` (`get_property glsl-shaders` → `[]`).

## Rollback
Restore `tv-toggles.lua.bak-20261215` and `rm -r ~/.config/jellyfin-mpv-shim/shaders`.

## Progress 2026-12-16 (implementation lane) — done

Shaders were already in place (ticket 00, sha256 in measurements.md). F5 is `lanczos
(ewa_lanczossharp, default) → FSRCNNX 8 → FSRCNNX 16 → ravu → spline36 → bilinear`, per the
coordinator's order: ticket 05's data does not justify a different one (ravu is the cheapest,
FSRCNNX 16 the most expensive; all three stay selectable).

**Admission (in tv-toggles.lua):** `cost_us × out_fps ≤ 350 000 × (1 − load)`, where `load =
synth_rate / (0.7 × CAP)` while a GPU RIFE engine runs, else 0. Costs are fresh-pass totals per
output frame at 1080p output: FSRCNNX 8 1470 µs, FSRCNNX 16 2370 µs, ravu 780 µs; ×4 at 4K
output (estimate, not measured). Over budget → the most expensive cheaper shader that fits, or
plain lanczos, with OSD "<name> over GPU budget at <fps> fps -> <effective>". 1:1 → OSD "no
upscaling at this resolution".

**Acceptance:**
- "Upscaler cost" data: preview table (measurements.md) plus the E2E rows' `vo_passes`. Met for
  1080p output; 4K output needs the 4K modes (Andrew).
- E on 1080p288: shader passes appear in `vo-passes` (FSRCNNX 8: 20 fresh passes, 1.47 ms);
  Δvo-delayed 0 with `ai` for ravu and for the capped FSRCNNX 8 request. Met.
- The first budget rule (`synth_rate / CAP`) admitted FSRCNNX 8 at TRT sd ×6, which dropped
  frames after ~25 s on the TV; fixed to the usable-capacity rule above and re-verified (→ ravu,
  0 drops).
- F1 clears `glsl-shaders` (→ `[]`). Met.
