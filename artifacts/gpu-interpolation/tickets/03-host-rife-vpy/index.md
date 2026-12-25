---
title: "03 — Host: `ai` quality in tv-interpolate.vpy (RIFE ncnn, colour-safe, fallback)"
kind: ticket
status: done
created: 2026-12-15
updated: 2026-12-16
thread: t3-headless:feat-gpu-interpolation-f21223535160dc5d (Claude planning lane)
---

## Goal
`user-data=ai-<mode>` makes tv-interpolate.vpy run GPU RIFE with the spec §6 target policy.
It never fails the filter for a missing plugin or an infeasible target.

## Depends on
02 (capacity constants, default model, `gpu_thread`).

## Governing spec
§2.3, §2.4, §5, §6, §9.

## In scope (file: `r2d2:~/.config/jellyfin-mpv-shim/tv-profiles/tv-interpolate.vpy`)
First: `cp -n tv-interpolate.vpy tv-interpolate.vpy.bak-20261215`.

1. Accept quality `ai` alongside `smooth` and `ultra` (the regex and error message change).
   Existing `smooth`/`ultra` behaviour must stay byte-for-byte equivalent in output.
2. Keep the existing source-fps detection, `AssumeFPS` and display-bound downscale. The
   downscale happens in YUV *before* any RGB conversion.
3. `ai` branch:
   - `if not hasattr(core, "rife")`: run the `smooth` path and set reason `plugin-missing`.
   - Resolution class and target `T` per §6 using the `CAP` constants from ticket 02 (dated
     comment) and `OMNIDECK_RIFE_CAPACITY` env override. No feasible `T` means `smooth` for
     ≤ fhd or passthrough for uhd, with a reason.
   - Scene detection on a luma proxy ≤ 960 px wide: `mv.Super` → `mv.Analyse` →
     `mv.SCDetection` (thscd1=400, thscd2=130 like today). Copy only
     `_SceneChangeNext/_SceneChangePrev` onto the RGB clip with
     `std.CopyFrameProps(rgb, sc, props=[...])` (R81 signature verified).
   - Colour (§5):
     - Per-frame `_Matrix` from `_ColorSpace`, with the 2 → 709/170m rule. Then
       `resize.Bicubic(format=vs.RGBS)` with **no** transfer or primaries arguments.
     - `RIFE(model=…, fps_num/fps_den=T, gpu_thread=…, uhd=(class=="uhd"), sc=True)`.
     - Keep the synthesized frames only: for integer k use `SelectEvery`. For fractional, use
       a `FrameEval` that returns the source frame when the output timestamp coincides with a
       source frame.
     - Convert back to the **source YUV format** (same subsampling and bits, same
       matrix/range/chromaloc) through a matrix-keyed dict of pre-built clips and `FrameEval`.
     - `Interleave` with the original YUV frames for integer k.
   - **No `get_frame()` at init** (mpv returns a black dummy frame).
   - Write `$XDG_RUNTIME_DIR/omnideck-interp-status.json`: engine (`rife-ncnn` | `mvtools` |
     `passthrough`), model, class, src_fps, target, synth_rate, cap and reason. Write it
     atomically (temp + `os.replace`) and swallow write errors.

## Out of scope
Lua changes (ticket 04). Shaders. TRT.

## Acceptance (on r2d2; no TV needed)
- Harness check: `vspipe` with the ticket-02 harness and `user_data=ai-1080p288` on a
  1920×1080 YUV420P8 clip (`_ColorSpace=1`) and a 3840×2160 YUV420P10 clip (`_ColorSpace=9`).
  For each, record:
  - the output format name (must equal the input's);
  - output fps = T;
  - every k-th frame bit-identical to the source (`std.PlaneStats` diff = 0 on frames 0, k, 2k);
  - the status JSON content.
- `user_data=smooth-1080p288` and `ultra-1080p288` give the same output fps and format as the
  `.bak-20261215` file (run both and compare).
- Simulate a missing plugin with `OMNIDECK_RIFE_FORCE_MISSING=1` (a test-only
  env read by the script, not done by uninstalling). Result: `engine=mvtools,
  reason=plugin-missing`, no exception.
- `grep -c 'get_frame(' tv-interpolate.vpy` = 0.

## Rollback
`cp tv-interpolate.vpy.bak-20261215 tv-interpolate.vpy` (takes effect on the next filter append).

## Progress 2026-12-16 (implementation lane) — done

Superseding decisions (Andrew via the coordinator, 2026-12-16): TRT via vsmlrt is the primary
engine and ncnn the fallback, so this ticket also carries ticket 08's item 6 (the engine branch).
Backup suffix is `.bak-20261216` (the coordinator's instruction), not `-20261215`.

Installed: `r2d2:~/.config/jellyfin-mpv-shim/tv-profiles/tv-interpolate.vpy` (backup
`tv-interpolate.vpy.bak-20261216`). Copy: [`host-snapshot/tv-interpolate.vpy`](../../host-snapshot/tv-interpolate.vpy).
Results: measurements.md → "Ticket 03".

**Acceptance:**
- 1080p P8 (cs 1) and 2160p P10 (cs 9): output format = input, fps = T, frames 0/k/2k
  bit-identical to the source, `_MP_IMAGE` kept on synthesized frames, status JSON written. Met.
- smooth/ultra output identical to the backup (fps, format, md5 of 24 frames; 8 combinations). Met.
- `OMNIDECK_RIFE_FORCE_MISSING=1` → `engine=mvtools, reason=plugin-missing`. Met.
- `grep -c 'get_frame('` = 0. Met.

### Walkthrough
- **user-data grammar:** `<quality>-<mode>[-e<trt|ncnn>][-t<hz>][-f<hz>]`. `-e` comes from the Lua
  VRAM preflight, `-t` from the watchdog (cap), `-f` from drills.
- **Constants live in one block** (`CAP`, `HEADROOM`, `NEED_MIB_SPEC`, model/stream settings, engine
  shapes) with a comment citing measurements.md. The Lua parses `NEED_MIB_SPEC` from this file.
- **Target rule:** integer k only (no akarin), target = k × source must divide the display rate
  and stay ≤ the nominal cap (hz, or hz/2 above 144); pick the largest k with
  `source × (k−1) ≤ 0.7 × CAP[engine][class]`. No clean k at ≤ 60 Hz or for qhd/uhd → passthrough
  with the hint "use the TV's motion smoothing" (4k60).
- **Engine order:** TRT when `core.trt` and vsmlrt import, a shape fits (1280×736, 1920×1088,
  3840×2176 at scale 0.5) and the engine file named exactly as vsmlrt would name it exists
  (`vsmlrt.get_engine_path` with the trt-build settings). Otherwise `reason=trt-engine-missing`
  (or `trt-plugin-missing`) and ncnn v4.6 G=1. Inside the TRT branch `vsmlrt.convert_model` is
  replaced with a function that raises and `trtexec_path` points nowhere, so an engine can never
  be built in mpv even if the check were wrong.
- **Colour:** per-frame `_Matrix/_Range/_ChromaLocation` from mpv's props (R81 aliases
  `_ColorRange` to `_Range`; never delete it), RGBH/RGBS with no transfer/primaries change, only
  synthesized frames converted back through a dict of conversions keyed by (matrix, range,
  chromaloc), originals untouched, all props copied from the source frame they follow.
- **Scene changes:** MVTools `SCDetection` on a ≤ 960 px luma proxy, both directions; the props
  are copied onto the RGB clip, and both engines skip interpolation on a cut.
- **Gotcha (found here, fixed):** TRT in mpv segfaulted on the next VS core creation (every seek).
  `pin_trt_libraries()` at the top of the script pins the TRT libs with `RTLD_NODELETE`. Do not
  remove it.
- **Rollback:** `cp tv-interpolate.vpy.bak-20261216 tv-interpolate.vpy` (next filter append).
