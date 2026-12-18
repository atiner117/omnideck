---
title: "00 — Package install list for Andrew's approval"
kind: ticket
status: done
created: 2026-12-15
updated: 2026-12-16
thread: t3-headless:feat-gpu-interpolation-f21223535160dc5d (Claude planning lane)
---

## Goal
Get an explicit yes from Andrew, in chat, for exactly what will be installed or downloaded on
r2d2. **The implementer installs nothing until then.** The coordinator relays this table.

## Phase 1 — needed for the primary engine

| Item | Source | Download / installed | Build | Purpose |
|---|---|---|---|---|
| `ncnn` 20261020-2 | extra (repo) | 5.38 MiB / 18.32 MiB. Deps `glslang`, `libgomp`, `vulkan-icd-loader` are already installed. | none | Vulkan NN runtime used by the RIFE plugin |
| `vapoursynth-plugin-rife-ncnn-vulkan` 9_mod_v33-4 | AUR (maintainer repsac, updated 2026-10-28, MIT) | git clone of a ~1.27 GB repo; installs ~1.5 GB of models + one `.so` into `/usr/lib/python3.14/site-packages/vapoursynth/plugins` | meson against system ncnn. Makedeps cmake/meson/vulkan-headers/git are already installed. Estimate 1–3 min compile on 16 threads, most of the wall time is the clone. | RIFE frame interpolation (API4, works on VapourSynth R81) |

Command, after approval: `paru -S --needed extra/ncnn vapoursynth-plugin-rife-ncnn-vulkan`.
Review the PKGBUILD in paru's diff view first. It applies `drop_shader_pack8.patch` (ncnn
PR #6270). **Do not** install `vapoursynth-plugin-rife-ncnn-vulkan-bin`: it installs to
`/usr/lib/vapoursynth/`, which R81 does not autoload, and ships no models.

Non-package downloads (GLSL files into `~/.config/jellyfin-mpv-shim/shaders/`, user-owned):

| File | Source | Size | License |
|---|---|---|---|
| `FSRCNNX_x2_8-0-4-1.glsl` | github.com/igv/FSRCNN-TensorFlow release 1.1 | 71 KB | GPL-3.0 |
| `FSRCNNX_x2_16-0-4-1.glsl` | same | 247 KB | GPL-3.0 |
| `ravu-zoom-ar-r3.glsl` (`gather/` or `compute/` variant) | github.com/bjin/mpv-prescalers | <1 MB | LGPL-3.0 |

Optional: `vapoursynth-plugin-bestsource` (extra, 150 KiB). It is only needed to dump
real-content frames for visual A/B in ticket 06. The throughput benchmarks use BlankClip and
do not need it.

## Phase 2 — only if ticket 02 shows ncnn short of targets AND Andrew wants it (ticket 08)

| Item | Source | Size | Build | Notes |
|---|---|---|---|---|
| `tensorrt` 11.5.0.63-1 (+ split pkgs) | AUR (dbermond, updated 2026-11-20) | **3.75 GB** public NVIDIA tarball (checked HTTP 200) + git submodules; several GB installed | cmake OSS parsers/plugins. Estimate 20–40 min. | cuda 13.5 matches the installed cuda 13.5.1 |
| vs-mlrt **vstrt API4 fork** (`Ichunjo/vs-mlrt` @ 5fdf41c or newer) | GitHub, **no AUR package**. Needs a local PKGBUILD adapted from `vapoursynth-plugin-mlrt-trt-runtime-git` (drop `vapoursynth-api3-headers`, point at the fork, symlink `trtexec`). | small | 1–2 min | third-party fork, 3 stars. Upstream refuses API4. |
| RIFE ONNX models | AUR `vapoursynth-plugin-mlrt-ext-models-rife` 4.26-3 (orphaned), or just the needed `rife_v4.x.7z` from vs-mlrt `external-models` (e.g. v4.26 = 19.6 MB) | 20–200 MB | none | |
| `python-onnxconverter-common` 1.16.0 | AUR (orphaned) | small | python build | vs-mlrt ≥ v16 needs it for fp16 on TRT 11. **Python 3.14 compatibility unverified.** |

## Rejected (and why)
- `vapoursynth-plugin-mlrt-{trt,ort,ncnn}-runtime*`: upstream API3. R81 prints "uses API 3,
  which is no longer supported."
- `onnxruntime-cuda` / `python-onnxruntime-cuda` (407 / 416 MiB): only useful through vsort
  (API3).
- `svp-bin` 4.7.305 / `vapoursynth-plugin-svpflow*`: proprietary. SVP Linux requires Python
  3.12 (r2d2 has 3.14), svpflow2-bin is a 2019 API3 binary, and SVP drives mpv over its own IPC
  socket, which conflicts with the shim and tv-toggles.
- `vapoursynth-plugin-vsrife-git`: torch + torch_tensorrt (multi-GB, heavy AUR build), and
  frames go through numpy in Python.
- `vapoursynth-plugin-vship-vulkan`: a metrics plugin (SSIMULACRA2/Butteraugli), not an
  interpolator.
- `sysstat`: the measurement uses `/proc` deltas instead.

## Acceptance
- Andrew's explicit approval message for phase 1 (and separately phase 2) is quoted or linked in
  `measurements.md` before ticket 02 starts.
- After install: `pacman -Q ncnn vapoursynth-plugin-rife-ncnn-vulkan` prints both, and
  `python3 -c 'import vapoursynth as vs; c=vs.core; print(hasattr(c,"rife"), c.rife.RIFE.signature)'`
  prints `True` and a signature containing `uhd` and `sc`. Check that
  `ls "$(vapoursynth get-plugin-dir)/models" | grep -c rife` is ≥ 70.

## Rollback
`sudo pacman -Rns vapoursynth-plugin-rife-ncnn-vulkan ncnn`, then
`rm -r ~/.config/jellyfin-mpv-shim/shaders`. Nothing else depends on them.
