---
title: "GPU frame interpolation (RIFE) and GPU upscalers for TV playback on r2d2 + OmniDeck profile set"
kind: spec
status: draft
created: 2026-12-15
updated: 2026-12-16
thread: t3-headless:feat-gpu-interpolation-f21223535160dc5d (Claude planning lane)
---

# GPU frame interpolation and upscaling

Move TV-playback motion interpolation on **r2d2** (RTX 3090 24 GB, Ryzen 7 7800X3D) from CPU
MVTools to GPU RIFE, add GPU shader upscalers where they beat libplacebo's built-in scaling, and
give OmniDeck's generated mpv profile set the same GPU path with runtime fallback.

Two deliverables share one policy:
- **Host:** `~/.config/jellyfin-mpv-shim/tv-profiles/{tv-interpolate.vpy,tv-toggles.lua}` on r2d2
  (the Jellyfin cast target).
- **Repo:** `src-tauri/profiles/*` + `src-tauri/src/media_profiles.rs` (OmniDeck's generated set).

Tickets: [`tickets/index.md`](tickets/index.md). Nothing in this spec has been installed or
changed on r2d2. All r2d2 facts below come from read-only probes taken on 2026-12-15 between
20:30 and 20:50 EST. Andrew was playing a film during the probes. I only read mpv properties
over IPC.

## 0. TL;DR

> **Superseded in part (2026-12-16).** Rows "Primary engine" and "TensorRT": the shipped ladder
> is **TensorRT (pre-built engines only) → ncnn G=1 → CPU smooth → passthrough** on both the host
> and the repo (see the host-integration and ticket-07 addenda below). "Rate policy": integer k
> only, the largest clean divisor of the display rate within 0.7 × CAP of the engine actually used.
> The rest of the table stands.

| Question | Decision |
|---|---|
| Primary engine | **RIFE via `vapoursynth-plugin-rife-ncnn-vulkan` (AUR, API4, Vulkan)** |
| Fallback | **CPU MVTools BlockFPS (the current `smooth`)**, then off. The fallback runs inside the same `.vpy`, so a missing plugin never fails the filter. |
| TensorRT (vs-mlrt) | **Not in phase 1.** VapourSynth R80+ removed API3, and upstream vs-mlrt (vstrt/vsort/vsncnn) is still API3 and will not be ported (§2.2). It is an optional phase-2 spike (ticket 08) on the third-party API4 fork. |
| ORT-CUDA, SVP 4 | **Rejected.** vsort is API3. svpflow is a 2019 API3 binary, and SVP Linux pins Python 3.12. |
| Where upscaling runs | **In the VO (libplacebo `glsl-shaders`), after interpolation.** Never in the filter. Shader tier is capped by output frame rate (§4). |
| HDR10 | Interpolate **non-linear PQ R′G′B′** (no transfer conversion). Return **YUV in the source format**. mpv restores colorimetry and HDR metadata from the `_MP_IMAGE` prop (§5). |
| Rate policy | Pick the largest display-aligned target whose *synthesized* frame rate fits the measured engine capacity (§6). Expect 1080p→72/96 on ncnn, not 144. 4K is likely limited to ×2 or off (§2.4). |
| ts-rs | **No type change.** No new config fields. Capability detection happens at runtime in the `.vpy` and Lua (§8). |

## 1. Current state (verified 2026-12-15)

- **Packages:** mpv 1:0.42.0-3.1 (`--vf=help` lists `vapoursynth`), vapoursynth **R81**
  (81-1.1, Python 3.14.10), vapoursynth-plugin-mvtools 29, libplacebo 7.387, cuda 13.5.1,
  cudnn 9.29, nvidia-utils 620.85.02, gamescope 3.17.1. Plugin autoload dir:
  `/usr/lib/python3.14/site-packages/vapoursynth/plugins` (`vapoursynth get-plugin-dir`). Loaded
  namespaces: `mv resize std text`.
- **R81 rejects API3 plugins:** `strings /usr/lib/libvapoursynth.so` contains
  `" uses API 3, which is no longer supported."`. This decides the engine question (§2.2).
- **Shim:** jellyfin-mpv-shim 3.3.0 starts **external mpv** with `--player-operation-mode=cplayer
  --config-dir=~/.config/jellyfin-mpv-shim --idle=yes --input-ipc-server=/tmp/mpv<random>`.
  The CLI socket overrides the `input-ipc-server=/run/user/1000/omnideck-profile-test.sock`
  line in mpv.conf, so tools must read the socket path from `/proc/<pid>/cmdline`. Env:
  `DISPLAY=:0 WAYLAND_DISPLAY=gamescope-0 GAMESCOPE_WAYLAND_DISPLAY=gamescope-0
  ENABLE_GAMESCOPE_WSI=1`. mpv messages go to `~/.local/state/omnideck/jellyfin-mpv-shim.log`.
  conf.json has `direct_paths: false`, so playback is an HTTPS stream whose `path` property
  **contains an API key**. Never log `path`; use `media-title`.
- **Live CPU baseline (observed, not a controlled run):** an H.264 1080p 23.976 SDR stream
  (bt.709) with `vf=@tvinterp:vapoursynth user-data=smooth-1080p288`. `estimated-vf-fps`
  143.856, `display-fps` 287.93, `hwdec-current` nvdec-copy, `video-out-params` yuv420p.
  **`frame-drop-count` was 197 at time-pos 436 s (~0.45/s, seeks included).** The "0 drops"
  baseline should be re-measured under the ticket-01 protocol. GPU at that moment: 2131 MiB
  used, **37 % util**, 129 W of a 420 W cap. This is VO + gamescope cost at 288 Hz with no GPU
  interpolation.
- **VRAM holders during playback:** sunshine 256 MiB, gamescope 103, Xwayland 16,
  WebKitWebProcess 597, steamwebhelper ~244, mpv 526. Total ~2.1 GiB of 24 GiB.
- **llm-guard works in practice:** the journal shows `acquire(mpv) -> stopped LLM pair
  (restorable)` and `llama-swap.service` / `comfyui.service` *inactive (dead)* during playback.
  Unit stop took ~1–100 ms with no model loaded (20:14:29, 20:15:54, 20:16:28). Its limits are
  covered in §7.
- **PCIe:** gen4 x16 (current = max).
- **mpv vapoursynth bridge (mpv source `video/filter/vf_vapoursynth.c`):**
  - The script output **must be YUV**. `mp_from_vs()` maps only `cfYUV`, so an RGB output fails.
  - Output frame colorimetry and HDR metadata are taken from the `_MP_IMAGE` frame prop. mpv
    attaches it to every input frame (`img = *ref_image`).
  - mpv sets only `_ColorRange`, `_ColorSpace` (AVCOL_SPC numbering), `_ChromaLocation`,
    `_SARNum/Den` and `_DurationNum/Den`. **It does not set `_Matrix`, `_Transfer` or
    `_Primaries`.**
  - **On every seek mpv destroys and recreates the whole VS script** (`vf_vapoursynth_reset →
    destroy_vs`), so RIFE re-initializes after each seek whatever the Lua heal does.
  - Fetching a frame during script init is unsupported. mpv returns a black dummy frame, and
    today's shim log has that warning for the current MVTools path at 20:29:45.

## 2. Engine decision

### 2.1 Candidates and published throughput

"Synth/s" means interpolated (synthesized) frames per second. In a ×2 run only half of the
output frames are synthesized. Required synth/s = target − source fps for integer multipliers.

| Source | GPU | Res | Model | Engine | Reported | Approx. synth/s |
|---|---|---|---|---|---|---|
| vs-mlrt wiki "RIFE" (VS R60, driver 526) | **RTX 3090** | 1920×1088 | v4.4 fp16 | TRT 1 / 2 streams | 71.3 / 107.3 fps, 626 / 962 MB | 36–54 (if ×2 output) |
| same | **RTX 3090** | 1920×1088 | v4.4 fp16 | ORT-CUDA 1 / 2 streams | 53.6 / 83.3 fps, 1771 / 2926 MB | 27–42 |
| enhancr README (pipeline incl. decode/encode) | RTX 3090 Ti | 1080p ×2 | v4.6 | NCNN / TensorRT | 86.2 / 122.7 fps | ~43 / ~61 |
| VSGAN-tensorrt-docker README (vspipe, TRT 10.9 static, RGBH) | RTX 4090 | 1080p ×2 | 4.6 / 4.22 / 4.26 / 4.26.heavy | TRT | 426.8 / 344.3 / 409.5 / 278.6 fps; 2.1–3.5 GB | 213 / 172 / 205 / 139. A 3090 is roughly 0.45–0.55× of this. |
| SVP wiki "RIFE AI interpolation" (requirements, model unspecified) | — | 1080p @60–72 | — | generic (ncnn) / TRT | needs ≥ RTX 3080 / ≥ RTX 3060 | — |
| same | — | 4K @48 | — | generic / TRT | RTX 4090 / ≥ RTX 4080 | — |
| same | — | 4K @60–72 | — | TRT | ≥ RTX 4090 | — |

URLs: https://github.com/AmusementClub/vs-mlrt/wiki/RIFE ·
https://github.com/mafiosnik777/enhancr · https://github.com/styler00dollar/VSGAN-tensorrt-docker
(README, Benchmarks) · https://www.svp-team.com/wiki/RIFE_AI_interpolation

**Estimate for r2d2 (3090), v4.6-class model. Ticket 02 must confirm or refute it before any
defaults are set:**

| Engine | 1080p synth/s | 4K synth/s (uhd / scale 0.5) |
|---|---|---|
| ncnn/Vulkan, normal (v4.6 / v4.26) | ~40–60 | ~10–25 |
| ncnn/Vulkan, lite (v4.22-lite / v4.25-lite) | ~55–90 | ~15–30 |
| TensorRT fp16 (current TRT, static shape) | ~60–120 | ~20–40 |

> **2026-12-16:** measured on r2d2. See "Addendum — Measured capacity" at the end. ncnn reaches
> 34 synth/s at fhd with v4.6 at gpu_thread 1; gpu_thread ≥ 2 faults the GPU (Xid 13).

Required synth/s for a 23.976 source: →48: 24 · →72: 48 · →96: 72 · →144: 120 · →288: 264.
At 4K: →48: 24 · →72: 48. **Implication:** ncnn should manage 1080p→72 and maybe →96. →144
probably needs TRT or a lite model at its best. →288 is out of reach for any engine. 4K→48 is
borderline and 4K→72 is unlikely. The current CPU `smooth` delivers 144 at 1080p, so the
product tradeoff in Decision D2 is real.

### 2.2 Why not vs-mlrt (TRT / ORT) in phase 1

- vs-mlrt's plugins `vstrt/vs_tensorrt.cpp`, `vsort/vs_onnxruntime.cpp` and `vsncnn/vs_ncnn.cpp`
  all `#include <VapourSynth.h>` (API3) on master. R80 removed API3, and r2d2 runs R81 (§1).
- Upstream issue AmusementClub/vs-mlrt#171 ("vstrt uses API 3, which is no longer supported",
  closed *not planned*). On 2026-10-28 the maintainer answered "Migration to API v4 is not
  planned?" with "No."
- Community API4 port: `Ichunjo/vs-mlrt` commit `5fdf41c` ("vstrt: port to VapourSynth API4",
  2026-09-08, vstrt only; 3 stars, last push 2026-11-14). `RyougiKukoc/vs-mlrt-api4` is archived.
  No AUR package builds the fork. The AUR `vapoursynth-plugin-mlrt-trt-runtime-git` (orphaned)
  builds upstream API3 vstrt against `vapoursynth-api3-headers` (not in the repos) and would not
  load on R81.
- TRT 11 needs vs-mlrt v16.x (all `*.test1` pre-releases, the latest being v16.4.test1 for TRT
  11.4). The "latest" stable release, which the AUR PKGBUILD fetches, is v15.16 (TRT 10.16).
  On TRT 11, fp16 inference of built-in models needs `onnxconverter-common` or
  `nvidia-modelopt` (v16.test1 notes). `python-onnxconverter-common` 1.16.0 is AUR and orphaned,
  and Python 3.14 support is unverified.
- The AUR `tensorrt` 11.5.0.63 (cuda 13.5, maintainer dbermond, updated 2026-11-20) downloads a
  public **3.75 GB** NVIDIA tarball (HTTP 200 checked) and builds the OSS parsers and plugins
  with cmake.
- vsmlrt.py itself (master) already handles TRT 11 (`parse_trt_version(...) < (11,0,0)` branches
  in `RIFEMerge`). RIFE needs RGBH/RGBS input with dims a multiple of `32/scale` unless
  `_implementation=2`, and recommends `scale=0.5` for 4K.
- ORT-CUDA: `onnxruntime-cuda` 1.29 is in extra (407 MiB download), but its VS plugin `vsort`
  is API3, so the same block applies.

### 2.3 Why RIFE ncnn/Vulkan is primary

- Plugin `styler00dollar/VapourSynth-RIFE-ncnn-Vulkan` is **API4** (`VSHelper4.h`,
  `registerFunction`). The AUR `vapoursynth-plugin-rife-ncnn-vulkan` is 9_mod_v33-4, maintained
  (repsac, updated 2026-10-28). It builds with meson against extra/`ncnn` 20261020 and installs
  into `$(vapoursynth get-plugin-dir)` together with its `models/` dir (~1.49 GB, 74 model
  dirs). The `-bin` variant installs to `/usr/lib/vapoursynth/` without models; **do not use
  it.**
- Usage (README): `rife.RIFE(clip, model, factor_num, factor_den, fps_num, fps_den, model_path,
  gpu_id, gpu_thread=2, tta, uhd, sc, skip, ...)`. It takes **RGBS only**. rife-v4 models support
  arbitrary `fps_num/fps_den`. `sc=True` reads `_SceneChangeNext` from the first source frame,
  and `mv.SCDetection` (MVTools is already installed) sets that prop, so no `misc` plugin is
  needed. The plugin pads internally (32/64/128 by model). Each output frame copies props from
  `src0` and rescales `_DurationNum/Den`, so `_MP_IMAGE` survives. Filter mode is `fmParallel`,
  with a semaphore sized by `gpu_thread`.
- Model indices verified in `RIFE/plugin.cpp` @ r9_mod_v33: **23 = v4.6, 65 = v4.22-lite,
  70 = v4.25-lite (padding 128), 72 = v4.26 (padding 64)**. Use indices, not `model_path`. The
  `model_path` padding check looks for `rife-v4.25-lite` (hyphen), and other dir names use `_`.
- No engine build step. Init is model load plus Vulkan pipeline creation. It still happens on
  **every seek** (§1), so ticket 02 measures init time.

### 2.4 The CPU→GPU→CPU copy (hwdec=auto-copy) and its cost

The VS filter only sees system-memory frames, so the path is: NVDEC → copy-back (`nvdec-copy`)
→ mpv repacks NV12/P010 to planar → VS `resize` to RGBS (CPU, zimg) → **RIFE uploads both
neighbour frames and downloads the result for every synthesized frame**
(`d->rife->process(src0R..src1B, dst...)` in plugin.cpp) → RGBS→YUV (CPU) → mpv uploads to the VO.

| Per frame | 1080p | 4K (3840×2160) |
|---|---|---|
| NVDEC copy-back (8-bit NV12 / 10-bit P010) | 3.1 MB | 24.9 MB |
| RGBS frame (3 × fp32) | 24.9 MB | 99.5 MB |
| RIFE PCIe traffic per synthesized frame (2 up + 1 down) | 74.6 MB | 298.6 MB |
| at 48 synth/s | 3.6 GB/s | **14.3 GB/s** (9.6 up / 4.8 down) |
| at 120 synth/s | 9.0 GB/s | — |
| at 264 synth/s (→288) | 19.7 GB/s | — |

The gen4 x16 link (~31.5 GB/s per direction, theoretical) can carry it. The cost lands on host
memory bandwidth and on the CPU-side RGB↔YUV conversions, which run at the *output* rate for
synthesized frames. Mitigations built into the design:
1. **Downscale before RIFE whenever the display is smaller than the source.** The existing
   `bound_w/bound_h` logic in tv-interpolate.vpy already does this, in YUV, before the RGB
   conversion. A 4K film on 1080p288 is then interpolated at 1080p.
2. **Convert back only the synthesized frames.** Original frames pass through as untouched
   source YUV (§5), which also avoids a 4:2:0→4:4:4→4:2:0 chroma round trip on originals.
3. RGBH would halve the traffic, but only vs-mlrt accepts RGBH (phase 2).

## 3. Policy objects (shared by host and repo)

- **Quality modes:** `off`, `smooth` (CPU BlockFPS, unchanged), `ai` (GPU RIFE, new), `ultra`
  (CPU FlowFPS, existing; whether it stays in the F4 cycle is Decision D3).
- **Resolution class** of the frame RIFE actually sees, after the display-bound downscale:
  `sd` ≤ 1280×720, `fhd` ≤ 1920×1088, `qhd` ≤ 2560×1440, `uhd` above that. For `uhd`, set
  `uhd=True` (scale-0.5 flow).
- **Capacity table** `CAP[class]` in synth/s for the chosen model and `gpu_thread`, measured
  by ticket 02 and written into the `.vpy` as constants with the measurement date. Env override
  `OMNIDECK_RIFE_CAPACITY=<synth/s>` for tests and other GPUs.

## 4. Upscaling decision

- **Order: VO after interpolation, never in the filter.**
  - Upscaling before RIFE makes RIFE run at 4× the pixels: worse inference cost and 4× the PCIe
    and CPU traffic of §2.4.
  - Upscaling in the filter after RIFE ships 4K frames back through system memory at the output
    rate.
  - libplacebo shaders run on the GPU with no transfers and see the true chroma and colorspace.
  - The cost: VO shaders run once **per output frame**. With RIFE ×6 that is 144 shader passes
    per second instead of 24, so the shader tier must be capped by output rate.
- **When an upscaler matters at all:** on the current 1080p288 / 1080p144 modes a 1080p source
  is 1:1, so F5 does nothing for it. Upscalers matter for 720p/SD sources at 1080p (1.5×) and
  for 1080p sources at the 4K modes (2×). The 4K modes are currently blocked by the TCL 4K120/144
  corruption todo (noncontig driver workaround pending reboot).
- **Candidates:**
  - **FSRCNNX_x2_8-0-4-1** and **16-0-4-1** (igv/FSRCNN-TensorFlow release 1.1, GPL-3.0,
    71 KB / 247 KB). Luma doublers trained on general imagery, so they fit live action. They
    apply only at ≥1.3× scale (`//!WHEN`), and 1.5× is finished by the main scaler and `dscale`.
  - **ravu-zoom-ar-r3** (bjin/mpv-prescalers, LGPL-3.0). Arbitrary ratio, `gather/` and
    `compute/` variants are faster, and the README recommends the `-ar` variants.
  - **ArtCNN C4F16/C4F32.** The README says it is trained on anime, so it is a poor fit for live
    action. Use it only if Andrew asks for anime.
  - **Anime4K:** anime only, rejected.
  - **nnedi3 GLSL:** too expensive per output frame at ≥72 fps, rejected.
  - **RealESRGAN-compact via vs-mlrt:** needs TRT (API3-blocked) and in-filter placement, so it
    collides with RIFE. Even then it fits only at source rate (4090 TRT ~61 fps for 1080p 2×,
    VSGAN table). Rejected for real time.
- **Measured, not assumed:** ticket 05 records per-pass GPU time from mpv's `vo-passes`
  property for each shader at each resolution pair. Admission rule: `fresh-pass total × output
  fps ≤ 35 % of a frame budget at display rate`, with the remainder kept for RIFE and
  gamescope. Expected shape: FSRCNNX 8 admissible up to 4K72, 16-0-4-1 only ≤ 48 fps output
  or without RIFE.
- **The shim's bundled shader pack is empty on Arch** (`default_shader_pack/` is 4 KB, no
  pack.json), so the shader files must be downloaded (listed in ticket 00 for approval; they
  are not packages).

## 5. 10-bit / HDR10 through the chain

- **MVTools (`smooth`/`ultra`):** works directly on YUV420P8/P10, no conversion, props pass
  through. HDR is already fine there.
- **RIFE path:**
  1. Input YUV420P10 (PQ, BT.2020nc, limited) or P8 (bt.709).
  2. Set `_Matrix` from mpv's `_ColorSpace` per frame. The numbering is the same: H.273 / AVCOL_SPC
     1 = 709, 5/6 = 601, 9 = 2020ncl. When it is unspecified (2), use 709 for width ≥ 1280,
     else 170m. mpv does not set `_Matrix` (§1), and zimg needs a matrix for YUV→RGB.
  3. `resize.Bicubic(format=RGBS)` **with no transfer or primaries conversion**. RIFE sees
     non-linear PQ R′G′B′ in [0,1].
  4. RIFE.
  5. Synthesized frames → `resize.Bicubic(format=<source YUV format>, matrix=<same>,
     range=<source>, chromaloc=<source>)`. Original frames are the untouched source clip.
  6. Output YUV. mpv restores PQ, BT.2020 and HDR metadata from `_MP_IMAGE`, which RIFE copies
     from `src0`.
- **Is interpolating PQ-encoded RGB acceptable?** Yes, and it is the better option. RIFE is
  trained on gamma-encoded 8-bit RGB. PQ is also a perceptual, non-linear code-value space in
  [0,1], so flow estimation sees statistics like those of gamma SDR. Linearizing PQ would give
  values spanning about 5 orders of magnitude, which the network has never seen. The residual
  error is a slight blend-brightness bias in occlusion regions, the same class as SDR-gamma
  blending, and it only affects synthesized frames. fp32 holds 10-bit exactly. No dithering is
  needed going back to 10-bit, and zimg's default rounding is fine.
- **A per-frame matrix needs no frame fetch at init.** Use `std.ModifyFrame`/`FrameEval`
  callbacks at the source rate (input side) and a small dict of pre-built conversion clips keyed
  by matrix on the output side (`FrameEval(prop_src=...)`). A unit test forbids `get_frame(` in
  the template (§8).
- **Acceptance:** for HDR10 clip B with `ai` on, `video-out-params` has `gamma=pq,
  primaries=bt.2020` and `video-target-params` reads `pq/bt.2020` when the session is in HDR.
  This also closes the open "real HDR10 passthrough untested" item.

## 6. Rate policy (targets per display mode)

The target `T` is a display-aligned rate: `hz/k` for integer `k`, ≥ 2× source, and ≤ the mode's
nominal cap from the current tv-interpolate.vpy (`hz` if ≤ 144 else `hz/2`). For fractional
sources the target is `T·1000/1001`, as today. Synthesized rate `S(T) = T − src` when `T/src` is
an integer, else `≈ T`. RIFE v4 synthesizes arbitrary timesteps, so 30p→144 works, but almost
every frame is synthesized. **Choose the largest `T` with `S(T) ≤ 0.7 × CAP[class]`.** If no `T`
qualifies, fall back to CPU `smooth` (fhd and below) or passthrough (uhd), and record why.
Sources ≥ 59 fps pass through, as today. Whether 48–59 fps sources get ×2 is part of D2.

| Display mode | 23.976 source, judder-free targets | Expected ncnn outcome (to be measured) |
|---|---|---|
| 1080p288 | 47.95 / 71.93 / 95.9 / 143.86 (×2/×3/×4/×6; ×12 = 287.7 is above the hz/2 nominal cap) | 1080p: 72 or 96 · 4K source: downscaled to 1080p first, so the same |
| 1080p144 | 47.95 / 71.93 / 143.86 (×2/×3/×6) | 1080p: 72 (no ×4 at 144 Hz) |
| 4k144 | 47.95 / 71.93 / 143.86 (no ×4: 144/96 is not an integer) | 4K source: 48 or passthrough · 1080p source: 72 (144 only if CAP allows) + VO upscale |
| 4k60 | 59.94 (×2.5, fractional) | 4K: probably passthrough |
| 4k120 | 59.94 / 119.88 (×2.5 / ×5) | 4K: probably passthrough |

**Runtime watchdog (Lua).** After an 8 s warm-up, sample every 2 s over a 10 s window. If
`frame-drop-count` grows by more than 1 % of output frames, or `estimated-vf-fps` is below
0.97 × T, step down one rung (next lower `T` → CPU smooth → off). Allow at most 2 step-downs per
file, OSD each one, and remember the reached rung per resolution class for the rest of the mpv
process.

## 7. VRAM budget and llama-swap coexistence

- Budget: 24 GiB − ~2.1 GiB desktop/session − mpv VO ~0.5 GiB ⇒ **~21 GiB free while llm-guard
  holds**. RIFE ncnn needs are unpublished. vs-mlrt shows 0.6–2.9 GB at 1080p for TRT/ORT, and
  VSGAN shows 2.1–3.5 GB for torch-TRT. Ticket 02 measures the peak per class and `gpu_thread`.
- **Verified llm-guard behaviour** (`~/.local/bin/llm-guard`, `~/.config/llm-guard/config.sh`):
  - Refcounted under a flock. `LLM_SCOPE=sudo` stops `llama-swap.service` and `comfyui.service`
    with `sudo -n systemctl stop`, which is synchronous: the stop returns after the process
    exits and its CUDA context is gone.
  - It caps power 420 W on acquire and 300 W on release.
  - `llm-guard.lua` calls `acquire` on `file-loaded` (blocking subprocess in *its own* script
    thread) and `release` 8 s after idle, or detached at shutdown.
- **Race:** `tv-toggles.lua` appends the filter in its own `file-loaded` handler, a different
  script thread, so RIFE init can overlap the llama-swap stop. Fix: before appending an `ai`
  filter, tv-toggles runs `llm-guard acquire mpv` **synchronously**. The call is idempotent; if
  the other script holds the lock it blocks until the stop finishes. Then it runs a VRAM
  preflight.
- **Guard can report success without stopping anything:** `stop_pair` ends in `|| true`, and
  acquire logs "stopped LLM pair" regardless (llm-guard lines 36 and 60–61). A manual start
  during playback is also allowed (`RESPECT_MANUAL_START`). So the **real gate is the
  preflight:** `nvidia-smi --query-gpu=memory.free --format=csv,noheader,nounits` ≥
  `need[class]` (ticket-02 peak + 1 GiB; until measured, 3 GiB fhd / 6 GiB uhd. **Measured
  2026-12-16 at v4.6 G=1: 2 GiB for sd and fhd; uhd about 5 GiB, estimated. See the addendum.**). On failure:
  CPU smooth, OSD `AI interp skipped: GPU busy (X GiB free)`.
- **If a 20 GB model is resident:** about 1.9 GiB is free. The preflight blocks `ai`, and CPU
  smooth runs. If memory is taken *after* init (a manual start mid-film), the next seek
  re-initializes RIFE (mpv recreates the script) and allocation can fail. NVIDIA on Linux fails
  device-local allocations instead of spilling to system memory, so this surfaces as a
  vapoursynth error and the Lua handler steps down to CPU smooth. Not verified on r2d2;
  ticket 06 has an optional OOM drill.
- **TRT (phase 2 only):** never build an engine inside mpv. Engines are pre-built offline per
  fixed shape. A missing engine means falling back to ncnn at runtime.

## 8. Repo integration (OmniDeck)

> **Superseded in part (2026-12-16).** TRT is in the repo template (same ladder and library pin
> as the host). llm-guard: the template supports it **only as an explicit opt-in**
> (`OMNIDECK_LLM_GUARD=<path>` or `script-opts=omnideck-llm_guard=<path>`); it is never found on
> `PATH`. The probe is `interp_plugins()` (rife + trt, plus the pre-built engine count) and prints
> under `doctor` → "mpv VapourSynth", not `probe`. The status file is per mpv process
> (`omnideck-interp-status-<pid>.json`). Tests are behavioural (a Lua harness over a mock `mp`, and
> the `.vpy` target policy run in python3), not substring pins. See the "Review fixes" addendum.

- New template **`src-tauri/profiles/interpolate-rife.vpy`**:
  - Same display-rate resolution as interpolate-basic.vpy (env > `display_fps` >
    `{{DISPLAY_FPS_HINT}}`).
  - `hasattr(core, "rife")` check. When missing, run the same BlockFPS path as basic and write a
    status reason.
  - §5 colour handling, §6 rate policy, scene detection via `mv.SCDetection` on a ≤960-px-wide
    luma proxy.
  - Writes `$XDG_RUNTIME_DIR/omnideck-interp-status.json`: `{engine, model, class, src_fps,
    target, synth_rate, cap, reason}`.
  - `# {{TIER_INFO}}` header like the others. No new placeholder.
- **`omnideck-toggles.lua`:**
  - F4 gains `ai` (ordering per D3).
  - Port the host's `log-message` error handler. The repo copy has none today.
  - VRAM preflight when `nvidia-smi` exists; no llm-guard (host-specific).
  - Watchdog (§6).
  - F9 reads the status JSON and shows engine, model, target and measured `estimated-vf-fps`,
    plus drops.
  - `script-message omnideck-interp <mode>` for deterministic tests.
- **`media_profiles.rs`:**
  - Add the template to `TEMPLATES`.
  - Add `rife_available()`, a cached probe with a 5 s timeout (`python3 -c "import vapoursynth
    as vs; print(hasattr(vs.core,'rife'))"`). Use it **only in `report()` / CLI**, never on the
    play path.
  - Unit tests pin: template present and rendered; `hasattr(core, "rife")` fallback; YUV output
    (no `RGB` output format at `set_output`); `_ColorSpace`→`_Matrix` mapping; no `get_frame(`;
    status-file path; `uhd=` for the uhd class; Lua has `ai`, the error handler and the
    script-message.
- **ts-rs: no change.** No `MediaServerConfig` field is added, `src/lib/bindings` stays
  untouched, and `check:e2e` is unaffected. A future `[media_server] interp_engine` knob would
  be a separate ticket.
- **CI parity:** `bun run check`, `bun run build`, `bun run test`, `cargo clippy --release
  --all-targets -- -D warnings`, `cargo test --release`, and the bindings diff must be clean.
  `cargo deny`/`audit` are not needed (no new crates). Draft PR only, with no AI trailers.

## 9. Fallback ladder (both deliverables)

| Failure | Detection | Degrade to | OSD |
|---|---|---|---|
| RIFE plugin missing | `.vpy` `hasattr(core,"rife")` | CPU BlockFPS in the same script | `AI interp unavailable (plugin missing) → smooth (CPU)` |
| VRAM short / guard failed | Lua preflight | CPU smooth | `GPU busy (X GiB free) → smooth (CPU)` |
| Init/OOM/runtime error | Lua `log-message` with prefix vapoursynth/vf/lavfi | remove filter, re-append as CPU smooth once; on a second failure, off | `AI interp failed → smooth (CPU)` / existing "restored native video" |
| Too slow | Lua watchdog (§6) | next lower T → CPU smooth → off | `AI interp too slow (x/y fps) → T` |
| No feasible T (e.g. 4K on 4k144) | `.vpy` policy | CPU smooth (≤fhd) / passthrough (uhd) | status reason shown on F9 |
| TRT engine missing (phase 2) | `.vpy` file check | ncnn | `TRT engine not built → ncnn` |

## 10. F4/F5/F9 UX (proposed; Andrew decides D2–D5)

> **Superseded (2026-12-16).** F4 is `off → smooth → ai → ultra → off` (ultra stays). Startup:
> `smooth` on the r2d2 host, `off` in the repo; `ai` is opt-in, never the default. F5 is
> `lanczos/high → FSRCNNX 8 → FSRCNNX 16 → ravu → spline36 → bilinear` (shader entries only when
> installed in the repo). A fallback changes only the **running** mode: F4 cycles from the
> **selected** one, F9 shows `ai -> smooth (fallback)`, and the next file tries ai again.

- **F4:** `off → smooth (CPU) → ai (GPU) → off`. `ultra` stays in the file but leaves the cycle
  unless D3 says keep. OSD: `Interpolation: AI (RIFE v4.x, 24→72)`.
- **F5:** `high (ewa_lanczossharp) → ai (FSRCNNX, or ravu if ticket 05 shows it cheaper) →
  regular (spline36) → off (bilinear)`. When no upscale happens (1:1), the OSD says
  `(no upscaling at this resolution)`. The shader tier auto-caps by output rate (§4).
- **F9:** line 1 shows mode, engine, model, `src→T` and live `estimated-vf-fps`. Line 2 shows
  drops in the last 10 s, VRAM free and scale/shader. The existing display-mode hint line stays.
- **Startup default (proposed):** `ai` if feasible for the source, else `smooth` (today:
  `smooth`). 4K sources: `off` unless ticket 02 shows ×2 fits.

## 11. Measurement protocol (tickets 01, 02, 05, 06)

- **Window:** 60 s, starting 10 s after `playback-restart`, with no seeks inside. 1 Hz samples.
- **mpv IPC (socket discovered from `/proc/<mpv pid>/cmdline`):**
  - Counters: `estimated-vf-fps`, `frame-drop-count`, `vo-delayed-frame-count`,
    `mistimed-frame-count`, `avsync`.
  - Rates: `display-fps`, `container-fps`.
  - Params: `video-out-params/{pixelformat,gamma,primaries}` and
    `video-target-params/{gamma,primaries}`.
  - Other: `hwdec-current`, `vf`, `media-title` (**never `path`**), and `vo-passes` once at the
    end.
- **GPU:** `nvidia-smi --query-gpu=memory.used,memory.free,utilization.gpu,power.draw
  --format=csv,noheader,nounits -lms 1000` and `nvidia-smi --query-compute-apps=pid,used_memory
  --format=csv`.
- **CPU:** deltas of utime+stime from `/proc/<mpv pid>/stat` ÷ CLK_TCK ÷ wall time = cores.
  sysstat/pidstat is **not installed** and must not be added.
- **Headless first (ticket 02):** `vspipe` over a harness that injects `video_in` (a BlankClip
  of the right format and size), `container_fps`, `display_fps` and `user_data`, then executes
  the real `.vpy`. RIFE cost does not depend on content. This needs no display and no mpv.
- **On the TV (tickets 05/06):**
  - Preferred: Andrew casts the test file; the agent only samples IPC.
  - Otherwise: standalone mpv, only with Andrew's explicit "TV is free" (D6) and only while
    the shim mpv reports `idle-active=true`. Command: `env DISPLAY=:0 WAYLAND_DISPLAY=gamescope-0
    GAMESCOPE_WAYLAND_DISPLAY=gamescope-0 ENABLE_GAMESCOPE_WSI=1 mpv
    --config-dir=$HOME/.config/jellyfin-mpv-shim --input-ipc-server=$XDG_RUNTIME_DIR/interp-bench.sock
    --fullscreen --start=<t> --length=75 <clip>`.
  - **Never** restart gamescope or the DM, never press F7/F8/F10/F11, never run a nested
    gamescope on r2d2.
- **Test media** (films from the home media server, probed with ffprobe there; titles and paths
  are not recorded here). The media is **not mounted on r2d2**. Cut 120 s `-c copy` clips on the
  media server and stream them into `r2d2:~/Videos/interp-test/` (ticket 01):
  - A (1080p SDR H.264, the baseline): h264 High, 1920×1080, yuv420p, 24000/1001, colours untagged.
  - B (4K HDR10, full frame, no DV): hevc Main 10, 3840×2160, yuv420p10le, smpte2084/bt2020,
    24000/1001.
  - C (4K HDR10 scope): 3840×1610 PQ/BT.2020.
  - D (4K SDR 10-bit): 3840×2160 bt709 10-bit.
  - Avoid Dolby Vision files for HDR10 tests (a DOVI configuration record).
  - No 720p file was found yet. Ticket 01 makes one with a libx264 re-encode.
- Results go to `artifacts/gpu-interpolation/measurements.md`, one table per ticket, with date,
  clip, mode, all sampled metrics and the exact command.

## 12. Hard rules for implementers

- No package install until ticket 00 is approved by Andrew in chat. Do not touch the driver,
  kernel, gamescope or the DM. Never restart the gamescope session or the display manager.
- Before editing any r2d2 host file, run `cp -n <file> <file>.bak-20261215` (it must not
  overwrite; `*.bak-20261215-qm8l` already exist and are different files).
- Repo: worktree branch `feat/gpu-interpolation`, draft PR only, no AI co-author trailers, and
  Andrew merges.
- Never print or log the Jellyfin stream `path` (it carries an API key), a token or a cred file.

## 13. Decisions needed (Andrew)

- **D1:** Approve the phase-1 install list (ticket 00: extra/ncnn + AUR
  vapoursynth-plugin-rife-ncnn-vulkan + 3 shader downloads). Separately, decide later whether
  to allow phase 2 (tensorrt 3.75 GB plus an unpackaged third-party API4 vs-mlrt fork).
- **D2:** If RIFE cannot reach 144 at 1080p (likely on ncnn), which default: **RIFE at 72/96**
  (cleaner motion, fewer MVTools artifacts) or **CPU smooth at 144** (smoother, more artifacts,
  ~4.8 cores)? Should 48–59 fps sources (50p TV) be RIFE'd ×2?
- **D3:** Keep CPU `ultra` (FlowFPS) in the F4 cycle once `ai` exists?
- **D4:** 4K sources: RIFE ×2 (if measured feasible), off, or the TV's own motion smoothing
  (he rated it above CPU 4K interpolation)? Does the QM8L apply MEMC to a 144 Hz PC input at
  all, or only at ≤60 Hz?
- **D5:** Startup default: `ai` when feasible, or keep `smooth`?
- **D6:** When may an agent put a standalone test mpv on the TV (it takes focus on DISPLAY=:0)?
  Or does Andrew prefer to cast each test clip himself?
- **D7:** Movie display mode: 1080p288 (more judder-free rungs, including 96) or 1080p144?
- **D8 (later):** Should the r2d2 shim eventually include OmniDeck's generated profile set
  instead of its own tv-profiles? Out of scope here.

## 14. Open technical questions (resolved by tickets)

- ncnn RIFE throughput, VRAM and init time per class/model/`gpu_thread` on the 3090 (ticket 02).
- Seek-to-`playback-restart` latency with `ai`. mpv recreates VS on every seek; if the Lua
  seek-heal causes a second re-init, disable heal for `ai` (tickets 02/04).
- GPU contention: the VO at 288 Hz already uses ~37 % of the GPU. Does RIFE plus the VO raise
  `vo-delayed-frame-count`? (ticket 06)
- Whether `-c copy` clip cutting preserves HDR10 mastering metadata (ffprobe the clip, ticket 01).

## Addendum 2026-12-16 — tickets 00/01 (implementation lane)

Details and raw data: [`measurements.md`](measurements.md). No decision above changes.

- **D1 phase 1, the llm-guard bench window and D6 are approved, and D2/D5 = `ai` is the default
  when feasible** (quoted in measurements.md). Phase 2 is not approved.
- **Installed:** ncnn 20261020-2 and vapoursynth-plugin-rife-ncnn-vulkan 9_mod_v33-4. The
  coordinator installed them with Andrew's sudo; snapper snapshots 398/399 bracket the install.
  The 3 shaders are in `~/.config/jellyfin-mpv-shim/shaders/`, with sha256s in measurements.md.
- **Controlled CPU baseline at 1080p288** (replaces the §1 observation as the reference):
  - 1080p SDR `smooth` →143.86: 0 drops/60 s, 4.87 cores.
  - `ultra` →71.93: 0 drops, 3.23 cores.
  - 4K HDR10 `smooth` (downscaled to 1080p) →143.86: 0.034 drops/s, 6.04 cores, 61 drops in
    the first ~12 s.
  - VRAM free during playback is ≥ 21.2 GiB.
- §14 Q4 answered: `-c copy` cuts keep the in-band HDR10 mastering SEI. The source of clip
  C carries none, only VUI tags.
- §5 step 5 clarification for ticket 03: VS R81 maps mpv's `_ColorRange` (0 full / 1 limited)
  to `_Range` (limited = 0 / full = 1). The `range=` argument of `core.resize` uses 0 = limited.
  So pass limited explicitly (or rely on the frame's `_Range`); never pass `_ColorRange`'s
  value through.
- Host bugs for ticket 04:
  - `tv-toggles.lua` is loaded twice (`scripts-append` in mpv.conf plus the `scripts/` symlink).
  - A filter change while paused makes the seek heal loop endlessly.

## Addendum 2026-12-16 — Measured capacity (ticket 02; supersedes the §2.1 estimate table, which stays above for reference)

Headless `rife-bench.py` on r2d2's 3090 (driver 620.85.02, VS R81, ncnn 20261020). Full
table, commands and raw JSONL: [`measurements.md`](measurements.md) → "Headless RIFE (ncnn)".

**What changes the plan.**

1. **Use gpu_thread = 1 only.** At gpu_thread ≥ 2, RIFE ncnn triggers NVIDIA Xid 13
   (`SKEDCHECK36_DEPENDENCE_COUNTER_UNDERFLOW`) followed by `VK_ERROR_DEVICE_LOST`.
   - Rate: 8 faults in about 340 s of processing, roughly one every 40–45 s. At G=1 there were
     0 faults in about 316 s, including a 150 s soak.
   - After the fault the plugin keeps returning frames without a VapourSynth error. Judging by
     timing and GPU utilisation, those frames are garbage.
   - Neither the §9 `log-message` fallback nor the §6 rate watchdog can detect this.
   - **Open risk for tickets 03/04/06:** G=1 had no faults in this sample, but the sample is not
     proof that G=1 never faults. Nothing in the chain detects a device loss at runtime. One
     option for ticket 04 is to watch the mpv log for `vkQueueSubmit failed`. That is a design
     decision for the coordinator.
2. **Throughput is roughly 40–60 % of the §2.1 estimate.**
   - ncnn RIFE is GPU-bound at 58–96 % util and 265–360 W.
   - The lite models are not faster than v4.6 here.
   - **Recommended default: model 23 (v4.6), gpu_thread 1, `sc` as planned.**
     - Fastest model measured.
     - Smallest VRAM.
     - No faults.
     - v4.26 at G=1 is about 15–25 % slower: 24–29 synth/s at fhd.

**Capacity constants, ncnn vs TensorRT (v4.6, measured 2026-12-16; TRT columns added by
ticket 08).** ncnn is gpu_thread 1, its only fault-free setting. TRT is vstrt fp16 with RGBH I/O,
2 streams and static padded shapes; see the ticket-08 addendum. `need` = peak VRAM Δ + 1 GiB,
rounded up. All numbers are headless.

| Class | ncnn CAP | ncnn 0.7×CAP | ncnn need | TRT CAP | TRT 0.7×CAP | TRT need |
|---|---|---|---|---|---|---|
| sd ≤ 1280×720 | **66** | 46.2 | 2 GiB (Δ 658 MiB) | **316** (1280×736) | 221 | 3 GiB (Δ 1451) |
| fhd ≤ 1920×1088 | **34** | 24.0 | 2 GiB (Δ 766 MiB) | **146** (1920×1088; 68 s soak 146.3) | 102 | 4 GiB (Δ 2835) |
| qhd ≤ 2560×1440 | ~19, not measured | 13 | 3 GiB (est.) | ~82, not measured (fhd × pixel ratio) | ~58 | ~5 GiB (est.) |
| uhd | ~8 (`uhd=True`, G=1 est.) | 5.6 | 5 GiB | **37.9** (`scale=0.5`, 3840×2176) | 26.5 | 11 GiB (Δ 9497) |

Seek/re-init: about 0.26 s at fhd and 0.4 s at uhd per seek (warm). The first use in a process
takes 0.7–1.1 s.

**Feasible §6 targets for a 23.976 source — ncnn only.** The TRT version is in the ticket-08
addendum. S is the synthesized rate needed. The rule is S ≤ 0.7 × CAP.

| Mode | Source class seen by RIFE | ×2 → 47.95 (S 24) | ×3 → 71.93 (S 48) | ×4 → 95.9 (S 72) | ×6 → 143.86 (S 120) | Other |
|---|---|---|---|---|---|---|
| 1080p288 | fhd (1080p, or 4K downscaled to 1080p) | **borderline**: 24.0 vs 23.98, headless only | no | no | no | ×12 → 288: no |
| 1080p288 | sd (720p) | **yes** | no (48 > 46.2) | no | no | |
| 1080p144 | fhd | borderline, as above | no | — | no | |
| 4k144 | uhd (4K source) | **no** (24 > 5.6) | no | — | no | |
| 4k144 | fhd (1080p source) | borderline, plus VO upscale | no | — | no | |
| 4k60 | uhd | — | — | — | — | ×2.5 → 59.94 (S ≈ 60): **no** |
| 4k60 | fhd | — | — | — | — | ×2.5 → 59.94: **no** |

**Answers to the coordinator's targets:**
- 1080p→144 at 1080p288: **not feasible.** It needs 120 synth/s; the measured maximum is 34 at
  G=1, or 43 at the faulting G=2.
- 1080p→288: **not feasible.**
- 4K at 4k144 with ≥ 72: **not feasible.** Even ×2 is not feasible.
- 4K at 4k60: **not feasible.**

**Recommendation under D2/D5 (RIFE default where feasible).** The highest clean multiple RIFE
sustains is **×2 → 47.95** for fhd and sd sources, in every mode. fhd is right at the 0.7 rule
before VO/gamescope contention, about 20 % GPU at 288 Hz (ticket 01). So the fhd ×2 default
must rely on the watchdog falling back to CPU `smooth`, and ticket 06 has to confirm it on the
TV. uhd sources pass through, per §6.

**Escalation for Andrew via the coordinator:** under the current D2, `ai` replaces CPU `smooth`
at 143.86 (0 drops, 4.9 cores) with RIFE at 47.95. That is a large drop in output rate. D2
should be re-confirmed with this number. Reaching 72 or more at 1080p needs TensorRT: the
§2.1 TRT estimate is 60–120 fhd synth/s, which means ticket 08 / phase 2, currently not
approved.

- §7 VRAM budget update: `need[fhd]` is 2 GiB, not 3. RIFE at G=1 adds under 0.8 GiB at
  sd/fhd. G≥2 roughly doubles VRAM (2–8 GiB) and is excluded anyway.

## Addendum 2026-12-16 — ticket 08 TensorRT spike (measured; the `.vpy` engine branch is not built)

Decisions (relayed; quoted in measurements.md):
- **D1 phase 2: approved as a spike.**
- **D2/D5 revised:** the default stays CPU `smooth`, and `ai` (RIFE) is an opt-in F4 mode. This
  supersedes the "ai default when feasible" note in the first addendum and the §10 startup
  proposal.
- **D3:** keep `ultra` in the cycle.
- **F5:** add the GPU shaders, but keep `ewa_lanczossharp` as the default.

Installed on 2026-12-16 by the coordinator (snapper 400/401):
- `tensorrt` 11.5.0.63-1 (the AUR PKGBUILD, packaged as that split package only);
- the local `vapoursynth-plugin-mlrt-trt-api4` 17.1-1 (fork `71c4c86` plus a vsmlrt str/bytes patch);
- the local `python-onnxconverter-common` 1.16.0-1 (PyPI wheel; the GitHub source is gone);
- `python-onnx` (repo).

Details and raw data: measurements.md → "TensorRT".

**§2.2 is resolved for phase 2.** The API4 fork loads on R81, and TRT fp16 is **4.3× ncnn at
fhd** (146 against 34 synth/s) and 4.8× at sd. 21 engine builds and bench rows, plus a 68 s
soak, produced **0 Xid lines and 0 CUDA errors**, including at 2 and 3 streams.

**Recommended TRT config (for the host-integration ticket):**
- **Model and precision:** v4.6, fp16, RGBH in and out, `num_streams=2`, `use_cuda_graph=True`,
  `static_shape=True`.
- **Engines:** one per padded shape: 1280×736, 1920×1088, and uhd 3840×2176 at `scale=0.5`.
- **Why these:**
  - v4.26 is 39 % slower at fhd (88.7).
  - 3 streams adds only 5 % (152.7) for +0.85 GiB and +1 CPU core.
- **VRAM (peak Δ):** 1.6–2.8 GiB at fhd, 1.5 GiB at sd, 9.5 GiB at uhd.
- **Init and seek cost:**
  - cold init 0.63 s at fhd (2.0 s at uhd);
  - warm re-init, paid on every mpv seek: 0.50 s at fhd, 0.24 s at sd, 2.2 s at uhd. ncnn
    takes 0.26 s.
- **Engine builds:** about 21–41 s each, offline. Engine sizes: 196 MiB (sd), 422 MiB (fhd),
  1657 MiB (uhd).
- **Power:** 2 streams runs at 356–415 W against the 420 W cap that llm-guard sets.

**Feasible §6 targets with TRT (S ≤ 0.7 × CAP, headless).** VO and gamescope take about 20 % of
the GPU at 288 Hz, so verify on the TV.

| Mode | Source class | ×2 → 47.95 (S 24) | ×3 → 71.93 (S 48) | ×4 → 95.9 (S 72) | ×6 → 143.86 (S 120) | Other |
|---|---|---|---|---|---|---|
| 1080p288 | fhd | yes | yes | **yes** (72 ≤ 102) | no (120 > 102; raw CAP 146) | ×12 → 288: no |
| 1080p288 | sd | yes | yes | yes | **yes** (120 ≤ 221) | ×12 (S 264): no |
| 1080p144 | fhd | yes | yes | — | no | |
| 4k144 | uhd | **borderline** (24 ≤ 26.5) | no | — | no | |
| 4k144 | fhd (1080p source) | yes | **yes** | — | no | |
| 4k60 | uhd | — | — | — | — | ×2.5 → 59.94: no (60 > 26.5) |
| 4k60 | fhd | — | — | — | — | ×2.5: capacity yes, but vsmlrt's fractional `multi` needs the `akarin` plugin (not installed) |

**Coordinator targets, ncnn vs TRT:**

| Target | ncnn (v4.6, G=1) | TRT (v4.6, fp16, 2 streams) | Verdict |
|---|---|---|---|
| 1080p → 143.86 at 1080p288 (S 120) | no (24) | no under the rule (102; raw 146, 3 streams 153 → 107) | **neither**. The best is TRT ×4 → 95.9; CPU `smooth` stays the only 144 path |
| 1080p → 288 at 1080p288 (S 264) | no | no | **neither** (also above the hz/2 nominal cap) |
| 4K source at 4k144, ≥ 72 (S 48) | no (5.6) | no (26.5) | **neither**. TRT reaches ×2 → 47.95, borderline |
| 4K source at 4k60, 59.94 (S ≈ 60) | no | no | **neither** |

**Open items for host integration (a separate ticket):**
- The 0.5 s seek re-init.
- Padding to ×32 / ×64 and cropping back.
- The engine-exists check: fall back to ncnn when the engine is missing, and never run trtexec
  inside mpv.
- Python-only meshgrid and scene-change `FrameEval` without `akarin`.
- llama-swap coexistence at the 4 GiB fhd / 11 GiB uhd need.

## Addendum 2026-12-16 — host integration (tickets 03–06; implementation lane)

Installed on r2d2 (backups `.bak-20261216`): `tv-interpolate.vpy`, `tv-toggles.lua`, `mpv.conf`,
`input.conf`. Copies: [`host-snapshot/`](host-snapshot/). Numbers: measurements.md → "Host
integration". The repo template (ticket 07) has not been changed yet.

**Decisions applied (Andrew via the coordinator; they supersede §0, §2.3, §9 and §10 where they differ):**
- `ai` engine order is **TensorRT (vsmlrt, v4.6 fp16 RGBH, 2 streams, pre-built static engines)
  → ncnn v4.6 G=1 → CPU smooth / passthrough**. Never G ≥ 2; never trtexec or an engine build
  inside mpv (the TRT branch disables vsmlrt's converter and trtexec path).
- F4 `off → smooth → ai → ultra → off`; startup default stays `smooth`. F5 `lanczos → FSRCNNX 8 →
  FSRCNNX 16 → ravu → spline36 → bilinear`; lanczos stays the default.
- §6 targets are integer k only (no akarin): the largest k whose k × source divides the display
  rate within the nominal cap and whose S ≤ 0.7 × CAP of the engine actually used. 4k60 →
  passthrough with the OSD hint "use the TV's motion smoothing".

**New findings (each changes the plan as noted):**
1. **TRT segfaults mpv on VS core re-creation.** mpv makes a new VS core per script instance (every
   seek or filter change); re-loading `libnvinfer_plugin.so.11` after TRT has run crashes in
   `libnvinfer`. The headless bench never re-created a core, so ticket 08 could not see it. Fix:
   the .vpy pins `libvstrt.so` + the TRT libs with `RTLD_NODELETE`. **Ticket 07 must carry the same
   pin if the repo template ever gets a TRT branch.**
2. **R81 `_ColorRange` is an alias of `_Range`** (deleting one deletes both). Extends the ticket-01
   note in the first addendum.
3. **The §4 shader admission must charge RIFE's share of its usable capacity**
   (`synth_rate / (0.7 × CAP)`), not of raw CAP: 720p TRT ×6 + FSRCNNX 8 passed the looser rule and
   dropped frames on the TV after ~25 s.
4. **`estimated-vf-fps` does not fall when RIFE is starved** (it stays at T); the §6 watchdog
   effectively triggers on `frame-drop-count`. Device faults that keep frames flowing (ncnn after
   Xid) need the kernel Xid poll; ncnn's Vulkan errors go to stderr, not to mpv's log.
5. **Seek heal is off for `ai`** (§14 Q2 answered): mpv already re-inits VS per seek; TV seek →
   `playback-restart` 616–646 ms at fhd TRT. The CPU-mode heal ignores self-caused refresh seeks
   and paused seeks (ends the ticket-01 loop) and is debounced.

**Measured on the TV (1080p288), TRT vs CPU:** 1080p SDR ×4 → 95.9 with 0 drops at 1.46 cores
(smooth: 143.86, 0 drops, 4.79 cores); 4K HDR10 → 1080p ×4 → 95.9 with 0 drops at 2.21 cores and
PQ/BT.2020 kept in out and target params (smooth: 6.14 cores); 720p ×6 → 143.86 with 0 drops;
ncnn fallback fhd ×2 → 47.95 with 0 drops. 0 Xid lines in the session.

**Open for Andrew (couch):** HDR highlight eyeball with `ai`; the 4k144/4k60 rows (mode change);
the shader cost at 4K output (the ×4 factor is an estimate); the feel of RIFE at 95.9 vs MVTools
at 143.86.

## Addendum 2026-12-16 — ticket 07 (repo template; implementation lane)

The repo set follows the host ladder: **TRT (plugin + pre-built engine) → ncnn G=1 → CPU BlockFPS
→ passthrough**, with the TRT library pin. This supersedes §8's "TRT out of scope" and "no
llm-guard" (llm-guard, nvidia-smi and the Xid poll are optional and skipped when absent). F4
starts **off** (the repo's existing default; Andrew's "smooth stays the default" applies to the
r2d2 host). Generic-host deviations (display size passed as user-data, CPU smooth instead of
passthrough when a display rate has no clean multiple) are listed in
[`tickets/07-repo-gpu-profile/index.md`](tickets/07-repo-gpu-profile/index.md) → Walkthrough.

## Addendum 2026-12-16 — review fixes (ticket 07 fixup, host ticket 04b)

The independent review ([`review/index.md`](review/index.md), HOLD) found the F4 cycle trap and a
fallback that left the RIFE script in the chain, on both deliverables. Decisions (details and
verification: [`tickets/07-repo-gpu-profile/fixup-review/index.md`](tickets/07-repo-gpu-profile/fixup-review/index.md)):
- **Selected vs running mode.** F4 and the OSD use the selected mode; every fallback (VRAM
  preflight, `.vpy` CPU/passthrough status, filter/GPU fault, watchdog) changes only the running
  mode and swaps the chain to the real CPU smooth entry (repo `interpolate-basic.vpy`, host
  `smooth-<mode>`) or removes it (passthrough). Within a file the fallback is final; **the next file
  retries ai** (class, VRAM and rate can differ per file).
- **Status after every re-init.** mpv re-creates the script on each seek; the Lua re-reads the
  status after `playback-restart` and acts on it (engine change, or CPU/passthrough → swap).
- **Seek heal** ignores only the refresh seek of our own vf change (same position within 1.5 s);
  paused seeks heal on unpause (now also on the host).
- **No unbounded blocking calls**: nvidia-smi (2 s) and llm-guard acquire (15 s) run under
  coreutils `timeout`; F9 is async with a cached VRAM value. The repo skips them without `timeout`.
- **llm-guard** is opt-in in the repo (env or script-opt); the host keeps it (Andrew's host).
- TRT CAPs were measured under the 420 W guard cap (measurements.md).
- **Round 2 (re-review N1–N7):**
  - **CPU fallback only for sources up to 1080p (repo):** above that the fallback is native
    video, because `interpolate-basic.vpy` has no downscale. The host's `smooth-<mode>` already
    downscales, so the host needs no change.
  - **The repo's opt-in guard is acquired only when a judder-free GPU target exists** (the
    `clean_ks` mirror). A failed acquire is not held.
  - **CI requires the Lua harness:** `lua5.4` plus `OMNIDECK_REQUIRE_SCRIPT_TESTS=1`.
  - Details: `tickets/07-repo-gpu-profile/fixup-review/index.md` → "Round 2".

## Sources

- vs-mlrt: https://github.com/AmusementClub/vs-mlrt (wiki RIFE; `scripts/vsmlrt.py` master;
  releases v15.16 … v16.4.test1; issue #171).
- API4 fork: https://github.com/Ichunjo/vs-mlrt/commit/5fdf41c ·
  https://github.com/RyougiKukoc/vs-mlrt-api4 (archived).
- RIFE ncnn plugin: https://github.com/styler00dollar/VapourSynth-RIFE-ncnn-Vulkan (README,
  `RIFE/plugin.cpp` @ r9_mod_v33, tree sizes via the GitHub API).
- AUR PKGBUILDs (fetched 2026-12-15 from aur.archlinux.org cgit): vapoursynth-plugin-rife-ncnn-vulkan
  (+ `-bin`), vapoursynth-plugin-mlrt-{trt,ort}-runtime-git, -mlrt-ncnn-runtime,
  -mlrt-ext-models-rife, -vsrife-git, tensorrt, svp-bin, vapoursynth-plugin-svpflow2-bin.
  AUR RPC for maintainer and dates.
- mpv: `video/filter/vf_vapoursynth.c` (release/0.42).
- VapourSynth API3 deprecation: https://forum.doom9.org/showthread.php?t=186972 · R81 lib string
  on r2d2.
- Benchmarks: enhancr README · VSGAN-tensorrt-docker README · SVP wiki RIFE AI interpolation ·
  SVP wiki Linux (Python 3.12 requirement).
- Upscalers: https://github.com/igv/FSRCNN-TensorFlow/releases/tag/1.1 ·
  https://github.com/bjin/mpv-prescalers · https://github.com/Artoriuz/ArtCNN (anime training).
