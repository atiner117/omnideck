---
title: "GPU interpolation: measurements (tickets 00–08, review fixes)"
kind: walkthrough
status: done
created: 2026-12-16
updated: 2026-12-16
thread: t3-headless:feat-gpu-interpolation-f21223535160dc5d (Claude implementation lane)
---

# Measurements

Spec: [`index.md`](index.md). Tools: [`packaging/interp-bench/`](../../packaging/interp-bench/README.md).
Raw data for ticket 01: [`data/ticket-01/`](data/ticket-01/) (CSV per second, nvidia-smi samples,
summaries). All runs on r2d2, display mode `1080p288` (`~/.config/omnideck/display-mode` and
the live `display-fps` 287.927), session in HDR (`video-target-params` = pq/bt.2020 for HDR10
input).

## Approvals (ticket 00)

Relayed by the coordinator from Andrew on 2026-12-16 in the implementation thread:

> - D1 phase 1 APPROVED: install `extra/ncnn` + AUR `vapoursynth-plugin-rife-ncnn-vulkan` (NOT
>   `-bin`) and download the three GLSL shaders (FSRCNNX_x2_8-0-4-1, FSRCNNX_x2_16-0-4-1,
>   ravu-zoom-ar-r3) into `~/.config/jellyfin-mpv-shim/shaders/` on r2d2. Phase 2 (TensorRT) NOT
>   approved — do not install it.
> - llama-swap/ComfyUI pause for the benchmark APPROVED now (~15 min via `llm-guard acquire
>   bench`, released with a trap), but only while nothing is playing (shim mpv
>   `idle-active=true` or no mpv file loaded). If Andrew is watching, do the non-GPU parts first
>   and re-check; if still playing at the end, report the benchmark as blocked rather than
>   interrupting.
> - D6 APPROVED: an agent may run brief standalone mpv on the TV (`DISPLAY=:0`, same flags/env as
>   the shim: `ENABLE_GAMESCOPE_WSI=1 GAMESCOPE_WAYLAND_DISPLAY=gamescope-0`, config dir
>   `~/.config/jellyfin-mpv-shim`, its own `--input-ipc-server` socket), ~60–90 s per run, only
>   when the shim is not playing. Never restart gamescope, the display manager, or the shim
>   unit; never change display mode. Kill only the mpv PIDs you started.
> - D2/D5: RIFE becomes the default when feasible (that's for later tickets; just note it).

Noted for tickets 03/04: **D2/D5 = RIFE (`ai`) is the startup default when feasible.**
(Revised on 2026-12-16, see below: the default stays CPU `smooth`.)

### Decisions of 2026-12-16 (after ticket 02), relayed by the coordinator

> - **D1 phase 2 APPROVED as a spike:** AUR `tensorrt` 11.5.0.63, the API4 vs-mlrt fork
>   (`Ichunjo/vs-mlrt`, vstrt only) via a local PKGBUILD, RIFE ONNX models, and
>   `python-onnxconverter-common` if it's really needed. Another ~15 min llama-swap pause for
>   the benchmark is fine under the same rules as before (only while nothing plays,
>   `llm-guard acquire bench` with a trap release).
> - **D2/D5 revised:** the default stays CPU `smooth`; RIFE is an opt-in F4 mode.
> - **D3:** keep `ultra`.
> - **F5:** add the GPU shaders, keep `ewa_lanczossharp` as the default.

Constraints with it: the implementation lane has no sudo on r2d2 and the coordinator runs every
root command. Engines are built offline (`trtexec`/vsmlrt), never inside mpv, into a user cache
dir (`~/.cache/omnideck-trt/`). The driver and kernel are not touched.

## Installed versions (ticket 00)

**Installed 2026-12-16, about 01:20, by the coordinator.** r2d2 sudo needs a password, so the
implementation lane could not run pacman. Andrew typed the password into a private card, and
the coordinator ran:
- `pacman -S ncnn`
- `makepkg -ef` in the reviewed tree below
- `pacman -U` of the built package

Snapper snapshots 398/399 bracket the install.

| Package | Version | Source |
|---|---|---|
| `ncnn` | 20261020-2 | extra |
| `vapoursynth-plugin-rife-ncnn-vulkan` | 9_mod_v33-4 | AUR, built from `r2d2:~/build/aur-review/vapoursynth-plugin-rife-ncnn-vulkan` |

Unchanged: vapoursynth 81-1.1, mpv 1:0.42.0-3.1, nvidia-utils 620.85.02, paru 2.2.1-1,
socat 1.8.1.3-2.1, jq 1.8.2-1.1.

Post-install checks (implementation lane, 01:25):
- `pacman -Q` prints both packages.
- `hasattr(core,"rife")` is True.
- The signature is `clip:vnode;model:int:opt;factor_num;factor_den;fps_num;fps_den;model_path;gpu_id;gpu_thread;tta;uhd;sc;skip;skip_threshold;list_gpu`.
- The plugin dir holds `librife.so` and `models/` with 74 `rife*` dirs.
- Model indices checked in the built source (`RIFE/plugin.cpp`):
  - 23 = `rife-v4.6_ensembleFalse`
  - 65 = `rife-v4.22_lite_ensembleFalse`
  - 70 = `rife-v4.25-lite_ensembleFalse` (padding 128)
  - 72 = `rife-v4.26_ensembleFalse` (padding 64)

PKGBUILD review (before the build, 00:59–01:01):
- Fetched with `paru -G` (AUR HEAD `1aa939a`, 2026-10-28, repsac-by).
- The source is pinned to `git+https://github.com/styler00dollar/VapourSynth-RIFE-ncnn-Vulkan.git#tag=r9_mod_v33`
  with a sha256.
- `prepare()` applies `drop_shader_pack8.patch`. It only deletes the pack8 warp pipeline block
  in `RIFE/warp.cpp` (ncnn PR #6270). It then sets meson's `install_dir` to
  `$(vapoursynth get-plugin-dir)`.
- The build is `arch-meson -D use_system_ncnn=true`. There is no install script and no network
  access outside the pinned source.

### Shaders (approved non-package downloads)

The shaders are in `r2d2:~/.config/jellyfin-mpv-shim/shaders/` (user-owned, new dir), downloaded
2026-12-16 01:26.

| File | URL | Bytes | sha256 |
|---|---|---|---|
| `FSRCNNX_x2_8-0-4-1.glsl` | https://github.com/igv/FSRCNN-TensorFlow/releases/download/1.1/FSRCNNX_x2_8-0-4-1.glsl | 71296 | `e800dbc5c1c95185cc82216c597724533ff5f2880179f256eef600f03e8dc2ae` |
| `FSRCNNX_x2_16-0-4-1.glsl` | https://github.com/igv/FSRCNN-TensorFlow/releases/download/1.1/FSRCNNX_x2_16-0-4-1.glsl | 246868 | `d5a24a271e5d9a3f7f7a053b150c460a44c25b3cf7f770857d57cc3a2e1c9965` |
| `ravu-zoom-ar-r3.hook` (`gather/` variant) | https://raw.githubusercontent.com/bjin/mpv-prescalers/b3f0a59d68f33b7162051ea5970a5169558f0ea2/gather/ravu-zoom-ar-r3.hook (master HEAD, 2024-01-11, LGPL-3.0) | 5235444 | `02efb7750b6ec36d596f87aa4faadd79761eb188aa017ffa6886c9e3ad3ff66b` |

Ticket 00 was slightly wrong about ravu. mpv-prescalers ships `.hook` files of about 5 MB
(embedded LUT), not `.glsl` files under 1 MB. I took the `gather/` variant, which the spec
prefers, and only that one. The upstream variants are root, `compute/` and `gather/`, each with
luma, `-rgb` and `-yuv` versions.

## Test clips (ticket 01)

`r2d2:~/Videos/interp-test/`. Each is a 120 s cut from 00:25:00 on zeus, `-map 0:v:0 -map 0:a:0
-c copy` to Matroska, streamed through xena (command in the README). E is a libx264 re-encode
(`-vf scale=1280:720 -c:v libx264 -crf 16 -preset slow -c:a copy`).

| Clip | Source | Codec | Size | pix_fmt | rate | transfer / primaries | Mastering display SEI |
|---|---|---|---|---|---|---|---|
| A-1080p-sdr-h264.mkv (126 MB) | film, 1080p WEB | h264 | 1920×1080 | yuv420p | 24000/1001 | untagged | — |
| B-2160p-hdr10.mkv (255 MB) | film, 2160p HDR10 WEB | hevc | 3840×2160 | yuv420p10le | 24000/1001 | smpte2084 / bt2020 (bt2020nc) | **yes**, 300/300 frames (max 1000 cd/m², min 0; CLL 0/0), same as source |
| C-2160p-hdr10-scope.mkv (161 MB) | film, 2160p HDR10 scope | hevc | 3840×1610 | yuv420p10le | 24000/1001 | smpte2084 / bt2020 (bt2020nc) | no. **The source has none either** (300 frames at 25:00 checked), only VUI tags |
| D-2160p-sdr10.mkv (77 MB) | film, 2160p SDR 10-bit | hevc | 3840×2160 | yuv420p10le | 24000/1001 | bt709 / bt709 | — |
| E-720p-sdr.mkv (163 MB) | A, re-encoded | h264 | 1280×720 | yuv420p | 24000/1001 | untagged | — |

No clip has stream-level side data. The HDR10 mastering metadata is in-band (HEVC SEI), and
`-c copy` keeps it. **This answers spec §14 Q4: stream-copy cutting preserves HDR10 mastering
metadata.**

## Harness checks (ticket 01)

- `bash -n packaging/interp-bench/measure-mpv.sh`: OK. `python3 -m py_compile packaging/interp-bench/rife-bench.py`: OK.
- `measure-mpv.sh auto dryrun 5`, rc=0: header plus 5 rows, all IPC values null (idle), GPU
  columns filled. There is no shim mpv to test against: the shim starts mpv only when a cast
  begins (`pgrep -x mpv` was empty). The dry run used an idle headless
  `mpv --no-config --idle=yes --vo=null` on r2d2 instead. A headless playback test (`dryplay`,
  4 s) also exercised the wait-for-playback path: rc=0, est-vf-fps 23.976.
- `rife-bench.py --fake` (CPU stand-in for RIFE) ran the full chain at 1280×720, 1920×1080 k=3,
  and 3840×1608 uhd 10-bit, plus `--matrix min --fake` (4 subprocess rows). Frames differ
  (md5 of frames 0 and 1), and `_Matrix`/`_ColorSpace` props are set. Without the plugin the
  real mode exits 3 with `{"error": "rife plugin not loaded …"}`.

## Baseline (CPU) — ticket 01, 2026-12-16 01:04–01:09 EST

Standalone mpv on the TV under D6. The shim had no mpv process (nothing playing). The host
`tv-interpolate.vpy` and `tv-toggles.lua` were used unchanged. `smooth` is tv-toggles' default,
and `ultra` was one F4 keypress over IPC after `@tvinterp` appeared, verified from the vf
`user-data` before measuring. Window: 60 s at 1 Hz, starting 10 s after time-pos advanced, no
seeks. `llm-guard.lua` acquired on file-loaded: llama-swap and comfyui stopped, cap 420 W. It
released when the mpv was killed: units restored, cap 300 W (journal 01:04:30–01:08:39).

Command per run (wrapper `tv-run.sh` in `r2d2:~/build/interp-bench`, not committed). It checks
that no other mpv is playing, watches for a cast during the run, and kills only its own PID.

```bash
env DISPLAY=:0 WAYLAND_DISPLAY=gamescope-0 GAMESCOPE_WAYLAND_DISPLAY=gamescope-0 ENABLE_GAMESCOPE_WSI=1 \
  mpv --player-operation-mode=cplayer --config-dir=$HOME/.config/jellyfin-mpv-shim \
      --input-ipc-server=$XDG_RUNTIME_DIR/interp-bench.sock --fullscreen --start=0 --length=88 \
      --log-file=results/<label>.mpv.log ~/Videos/interp-test/<clip>
OUT_DIR=results ./measure-mpv.sh $XDG_RUNTIME_DIR/interp-bench.sock <label> 60
```

| Run | Clip | vf user-data | est-vf-fps mean / min | Δdrops (60 s) | drops/s | drops before window¹ | Δvo-delayed | mpv CPU cores (mean) | VRAM used peak / free min MiB | mpv VRAM MiB | GPU util % | GPU W | out params | target params | hwdec | VO fresh passes Σavg |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| base-A-smooth-1080p288 | A 1080p SDR | smooth-1080p288 | 143.856 / 143.856 | 0 | 0.000 | 3 | 0 | **4.87** | 2012 / 22100 | 489 | 19.3 | 151.8 | yuv420p bt.1886 bt.709 | bt.1886 bt.709 | nvdec-copy | 0.263 ms (3) |
| base-A-ultra-1080p288 | A 1080p SDR | ultra-1080p288 | 71.928 / 71.928 | 0 | 0.000 | 4² | 0 | **3.23** | 2031 / 22082 | 507 | 15.0 | 142.5 | yuv420p bt.1886 bt.709 | bt.1886 bt.709 | nvdec-copy | 0.263 ms (3) |
| base-B-smooth-1080p288 | B 4K HDR10 → 1080p | smooth-1080p288 | 143.856 / 143.856 | **2** (at ~32.8 s) | 0.034 | **61** | 0 | **6.04** (5.80–6.64) | 2828 / 21284 | 1294 | 24.0 | 154.8 | yuv420p10 pq bt.2020 | pq bt.2020 | nvdec-copy | 0.398 ms (4) |

¹ `frame-drop-count` at the first sample, ~12 s into playback: drops while the filter starts.
² Includes the F4 switch from smooth to ultra at ~1 s.

- `mistimed-frame-count` returned null (unavailable in this configuration) in every run.
- The CPU path holds its targets on this clip set. 1080p `smooth` →143.86 has 0 drops at
  ~4.9 cores. A 4K HDR10 source at `smooth` →143.86 (downscaled to 1080p first) costs ~6 cores,
  drops ~0.03/s in steady state and 61 frames at start. The live observation in spec §1
  (197 drops by 436 s) included seeks, and each seek re-inits the filter.
- Idle reference with no mpv (OmniDeck UI at 288 Hz behind it): 1681 MiB used, ~26 % util,
  ~119 W at the 300 W cap.

## Headless RIFE (ncnn) — ticket 02, 2026-12-16 01:26–01:43 EST

Raw data: [`data/ticket-02/`](data/ticket-02/). It holds the JSONL per pass, the rendered
tables and `bench-run.log`, with the exact command of every row in its `cmd` field.

### Run conditions
- Before each window I confirmed `pgrep -x mpv` was empty.
- Guard handling: `llm-guard acquire bench` with a trap release. Every window logged
  `acquire(bench) -> stopped LLM pair (restorable)` and `llama-swap: inactive comfyui:
  inactive`, then on exit `release(bench) -> restored LLM pair` and `power cap -> 300W`.
- A watcher stopped the matrix if an mpv appeared. None did.
- Guard windows (about 14 min held in total):

  | Window | Held | Ran |
  |---|---|---|
  | 1 | 01:26:35–01:32:30 | `std` matrix, stopped at row 20/30 once the Xid problem showed |
  | 2 | 01:33:50–01:37:20 | `followup` + `rel` |
  | 3 | 01:37:50–01:40:33 | 150 s gpu_thread=1 soak |
  | 4 | 01:41:40–01:43:00 | v4.6 at gpu_thread=1 |

- Wrappers: `bench-run.sh`, `bench-long.sh` and `bench-g1.sh` in `r2d2:~/build/interp-bench`
  (scratch, not committed). Each is acquire, trap, watcher, then the commands below.
- GPU idle with the guard held: 1422 MiB used. Only sunshine (256 MiB) and gamescope (103 MiB)
  held compute contexts. Power cap 420 W.

Commands (from `~/build/interp-bench`):

```bash
python3 rife-bench.py --matrix std --synth 480 --reinit 5 --jsonl results/rife-std.jsonl --stop-file results/STOP
python3 rife-bench.py --matrix followup --synth 480 --reinit 5 --jsonl results/rife-followup.jsonl --stop-file results/STOP
python3 rife-bench.py --matrix rel --synth 96 --reinit 0 --jsonl results/rife-rel.jsonl --stop-file results/STOP
python3 rife-bench.py --model 72 --size 1920x1080 --factor 2 --gpu-thread 1 --synth 4300 --reinit 0
python3 rife-bench.py --model 23 --size 1920x1080 --factor 2 --gpu-thread 1 --synth 1500 --reinit 3
python3 rife-bench.py --model 23 --size 1280x720  --factor 2 --gpu-thread 1 --synth 2000 --reinit 3
```

Each row runs in its own process.

### How to read the columns
- **Inputs:** 8-bit YUV up to 1920 wide, 10-bit above. Matrix 709 (fhd/sd) or 2020 (uhd),
  `requests=16` (as mpv uses).
- **synth/s:** synthesized frames per wall second over the timed frames.
- **out fps equiv:** synth/s × k/(k−1), the output rate that capacity sustains.
- **VRAM Δ:** the RIFE process's peak over the 1422 MiB idle.
- **init cold:** fresh process to first frame (Vulkan device, model load, pipelines).
- **warm re-init:** a new chain plus its first frame inside the same process. This is what each
  mpv seek pays, because mpv rebuilds the VS script on every seek.

### Results

| model | size | uhd | k | G | synth/s | out fps equiv | init cold s | warm re-init s | VRAM Δ MiB | CPU cores | GPU util % | GPU W | valid | pass |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 23 v4.6 | 1280x720 | 0 | 2 | 1 | 66.06 | 132.13 | 0.688 | 0.246 | 658 | 0.83 | 53.5 | 264.9 | yes | single |
| 23 v4.6 | 1280x720 | 0 | 2 | 2 | 110.53 | 221.06 | 0.662 | 0.241 | 864 | 1.87 | 89.5 | 315.3 | yes | std |
| 23 v4.6 | 1920x1080 | 0 | 2 | 1 | 34.28 | 68.57 | 0.735 | 0.264 | 766 | 0.88 | 58.6 | 273.4 | yes | single |
| 23 v4.6 | 1920x1080 | 0 | 2 | 2 | 42.69 | 85.37 | 1.119 | 0.264 | 1201 | 2.23 | 83.7 | 316.0 | yes | std |
| 23 v4.6 | 3840x1608 | 1 | 2 | 2 | 14.2 | 28.4 | 0.817 | 0.353 | 3190 | 1.93 | 79.1 | 315.7 | yes | std |
| 23 v4.6 | 3840x2160 | 1 | 2 | 2 | 11.14 | 22.28 | 0.88 | 0.4 | 3996 | 2.12 | 77.2 | 315.7 | yes | std |
| 65 v4.22-lite | 1280x720 | 0 | 2 | 2 | 84.94 | 169.89 | 0.646 | 0.246 | 1177 | 1.61 | 91.0 | 338.8 | yes | std |
| 65 v4.22-lite | 1920x1080 | 0 | 2 | 1 | 27.93 | 55.86 | 0.677 | 0.265 | 1249 | 0.82 | 63.4 | 297.1 | yes | std |
| 65 v4.22-lite | 1920x1080 | 0 | 2 | 2 | 37.82 | 75.65 | 0.755 | 0.275 | 2185 | 2.22 | 91.0 | 342.0 | yes | std |
| 65 v4.22-lite | 1920x1080 | 0 | 2 | 3 | 42.03 | 84.07 | 0.711 | 0.262 | 3154 | 1.85 | 96.5 | 353.0 | yes | followup |
| 65 v4.22-lite | 1920x1080 | 0 | 2 | 3 | ~~86.66~~ | — | 0.703 | 0.244 | 2134 | 4.08 | 14.0 | 145.1 | **no**: Xid 13 | std |
| 65 v4.22-lite | 3840x1608 | 1 | 2 | 2 | 12.1 | 24.2 | 0.857 | 0.371 | 6099 | 1.74 | 81.0 | 337.0 | yes | std |
| 65 v4.22-lite | 3840x2160 | 0 | 2 | 2 | 10.33 | 20.66 | 0.883 | 0.419 | 8017 | 1.63 | 89.3 | 356.7 | yes | std |
| 65 v4.22-lite | 3840x2160 | 1 | 2 | 1 | 6.22 | 12.43 | 0.945 | 0.426 | 4192 | 0.92 | 55.9 | 276.7 | yes | std |
| 65 v4.22-lite | 3840x2160 | 1 | 2 | 2 | 8.4 | 16.81 | 0.986 | 0.417 | 8005 | 2.06 | 74.8 | 319.2 | yes | std |
| 70 v4.25-lite | 1280x720 | 0 | 2 | 2 | 60.78 | 121.56 | 0.701 | 0.265 | 1237 | 1.25 | 76.5 | 297.7 | yes | followup |
| 70 v4.25-lite | 1280x720 | 0 | 2 | 2 | ~~126.02~~ | — | 0.659 | 0.251 | 1094 | 1.91 | 24.6 | 196.8 | **no**: Xid 13 | std |
| 70 v4.25-lite | 1920x1080 | 0 | 2 | 2 | 33.89 | 67.78 | 1.066 | 0.288 | 2373 | 1.83 | 86.3 | 342.5 | yes | std |
| 70 v4.25-lite | 3840x1608 | 1 | 2 | 2 | 12.44 | 24.88 | 0.912 | 0.397 | 6325 | 1.66 | 92.0 | 351.2 | yes | std |
| 70 v4.25-lite | 3840x2160 | 1 | 2 | 2 | 7.8 | 15.6 | 0.946 | 0.449 | 8125 | 1.58 | 77.1 | 319.7 | yes | std |
| 72 v4.26 | 1280x720 | 0 | 2 | 2 | ~~138.5~~ | — | 0.702 | 0.253 | 1086 | 2.03 | 18.4 | 169.0 | **no**: Xid 13, vk errors 922 | followup |
| 72 v4.26 | 1280x720 | 0 | 2 | 2 | ~~90.86~~ | — | 0.659 | 0.249 | 1237 | 1.58 | 49.0 | 254.8 | **no**: Xid 13 | std |
| 72 v4.26 | 1920x1080 | 0 | 2 | 1 | 26.89 | 53.78 | 0.703 | 0.285 | 1281 | 0.75 | 65.2 | 297.3 | yes | followup |
| 72 v4.26 | 1920x1080 | 0 | 2 | 1 | 28.89 | 57.78 | 0.742 | — | 1245 | 0.75 | 64.3 | 305.8 | yes | single |
| 72 v4.26 | 1920x1080 | 0 | 2 | 2 | ~~38.73~~ | — | 0.763 | 0.264 | 2229 | 1.56 | 71.2 | 301.2 | **no**: Xid 13, vk errors 337 | followup |
| 72 v4.26 | 1920x1080 | 0 | 2 | 2 | ~~80.72~~ | — | 0.774 | 0.259 | 2078 | 2.68 | 22.8 | 165.4 | **no**: Xid 13 | std |
| 72 v4.26 | 1920x1080 | 0 | 3 | 2 | 33.7 | 50.55 | 0.719 | 0.287 | 2219 | 1.29 | 86.1 | 341.9 | yes | followup |
| 72 v4.26 | 1920x1080 | 0 | 6 | 2 | ~~32.47~~ | — | 0.755 | 0.256 | 2229 | 1.21 | 78.7 | 332.6 | **no**: Xid 13, vk errors 93 | followup |
| 72 v4.26 | 1920x1080 | 0 | 2 | 3 | 36.28 | 72.55 | 0.766 | 0.288 | 3238 | 1.77 | 95.0 | 361.8 | yes | followup |
| 72 v4.26 | 3840x1608 | 1 | 2 | 2 | 12.18 | 24.35 | 0.9 | 0.403 | 6189 | 1.58 | 91.6 | 354.4 | yes | std |
| 72 v4.26 | 3840x2160 | 1 | 2 | 2 | 7.48 | 14.96 | 0.982 | 0.445 | 8125 | 1.69 | 75.6 | 319.2 | yes | std |

**Reliability repeats (`rel`, v4.26 fhd k=2, 16 alternating runs of 96 frames, all valid).**

| gpu_thread | synth/s min / mean / max | VRAM Δ |
|---|---|---|
| 1 | 22.07 / 24.23 / 25.05 | 1239 MiB |
| 2 | 30.47 / 32.16 / 34.84 | 2023 MiB |

The single 150 s soak (v4.26, G=1) reached 28.89 synth/s. The short runs are about 15 % lower
because of warm-up.

### Finding 1 (blocking for G ≥ 2): NVIDIA Xid 13 then VK_ERROR_DEVICE_LOST

**What the kernel logged.** Eight python3 processes logged this, three lines each:
`NVRM: Xid (PCI:0000:01:00): 13, pid=…, name=python3, Graphics Exception:
SKEDCHECK36_DEPENDENCE_COUNTER_UNDERFLOW failed`.
- The child's stderr then fills with `vkQueueSubmit failed -4` / `vkWaitForFences failed -4`
  (−4 = `VK_ERROR_DEVICE_LOST`), from 93 to 922 lines per run.
- I matched the Xid timestamps to the rows' timed windows: the fault fires **during steady-state
  processing**, not at init or teardown.
- **Every fault was at gpu_thread ≥ 2.** It hit models 65 (G=3), 70 and 72 (G=2) at k=2 and k=6,
  at 720p and 1080p. Model 23 was never hit, but it only had two G=2 rows, and the smoke run
  (72, G=2) was hit too.
  - At G≥2: 8 faults in about 340 s of processing, roughly one every 40–45 s.
  - At G=1: 0 faults in about 316 s, including the 150 s soak and 8 short runs.
- **What happens after the fault (inferred from the numbers, not from inspecting output
  frames).** The plugin keeps returning frames, faster than the GPU could compute them. Faulted
  rows show 14–49 % GPU utilisation at 80–139 "synth/s", against 75–96 % for valid rows. No
  VapourSynth error is raised, because ncnn prints to stderr.
- **Consequences:**
  - mpv's `log-message` fallback (prefix vapoursynth/vf/lavfi) would not see the fault.
  - The rate watchdog would not see it either, since frames still arrive on time.
  - In playback this would most likely show as garbage or frozen synthesized frames.
- gamescope and the session were unaffected: Xid 13 stays in the faulting process's channel.
- **Recommendation: ship gpu_thread=1 only.**
- The std rows predate per-row Xid detection. I marked the four faulted std rows, plus the
  smoke run, invalid by matching Xid timestamp to row window. The followup/rel/single rows carry
  `xid_lines` / `vk_errors` / `valid` from the bench itself.

### Finding 2: throughput is far below the spec §2.1 estimate

At fhd, v4.6 is the fastest model:
- 34.3 synth/s at G=1.
- 42.7 at G=2 (the Xid-exposed setting).

The lite models are not faster than the full models with ncnn on this card. For example
v4.22-lite fhd G=1 does 27.9, against 34.3 for v4.6.

**The headless runs are GPU-bound** (58–96 % util, 265–360 W, 0.8–2.2 CPU cores). In real
playback the VO and gamescope at 288 Hz take another ~20 % of the GPU (ticket 01 baseline), so
usable capacity will be lower than these numbers.

### Seek / re-init cost

| Class | Warm re-init (new chain + first synthesized frame, same process) | Cold (first use in a process) |
|---|---|---|
| sd 1280×720 | 0.24–0.27 s | 0.65–0.70 s |
| fhd 1920×1080 | 0.26–0.29 s | 0.68–1.12 s |
| uhd (`uhd=1`) | 0.35–0.45 s | 0.82–0.99 s |

- The model does not affect re-init time.
- For mpv this means about 0.3 s added per seek at fhd (more on the first `ai` use in an mpv
  process), plus the normal 16-request refill. Ticket 04's heal must not trigger a second
  re-init per seek.

### Shader VO cost (preview for ticket 05)

Standalone mpv on the TV under D6, 01:44–01:48. Clip E (1280×720 SDR) with host `smooth`
(→143.86), 1080p288, 30 s windows, plus `--glsl-shaders=<file>`. Fresh-pass GPU times come from
`vo-passes` at the end of the window. All four runs had 0 drops and est-vf-fps 143.856. Raw:
[`data/ticket-05-preview/`](data/ticket-05-preview/).

| Shader | Fresh passes Σavg per frame | × 144 fps = GPU share | GPU util % / W (whole GPU) | Notes |
|---|---|---|---|---|
| none (ewa_lanczossharp) | 0.39 ms | 5.6 % | 20.7 / 156 | |
| ravu-zoom-ar-r3 (gather) | 0.78 ms (RAVU pass 0.50) | 11.3 % | 26.7 / 169 | |
| FSRCNNX_x2_8-0-4-1 | 1.35 ms | 19.4 % | 35.0 / 186 | doubles to 2560×1440, then mitchell down to 1080p |
| FSRCNNX_x2_16-0-4-1 | 2.37 ms | 34.1 % | 50.0 / 313 | |

Against the spec §4 admission rule (≤ 35 % at the output rate):
- All four pass at 144 fps output. FSRCNNX 16 is at the edge.
- At the 48 fps RIFE output all are cheap.
- Run on top of RIFE (GPU-bound), FSRCNNX 16 would compete directly with RIFE.
- Shader cost scales with output pixels, so 4K output will roughly quadruple these numbers;
  ticket 05 measures that.

## TensorRT (vstrt API4 fork) — ticket 08, 2026-12-16 07:13–07:56 EST

Raw data: [`data/ticket-08/`](data/ticket-08/). That folder holds `trt-build-pre.jsonl` (engine
builds, including three early failed attempts), `trt-fp32.jsonl` and `trt-smoke-fp32.json`
(bench rows), and `bench-trt.log` (guard windows, per-command Xid check).
The fp16 run is in `trt-build.jsonl`, `rife-trt.jsonl` / `rife-trt.md` and `trt-soak.json`.

**Pre-install fp32 rows (07:13–07:42).** These rows ran from the build trees: `libvstrt.so` from the
vstrt-api4 build, vsmlrt.py from its `prepare()` (patched), and TensorRT 11.5.0.63 libs/trtexec
from the unpacked NVIDIA tarball through `LD_LIBRARY_PATH` and a `trtexec-pre` wrapper. The
`tensorrt` package installs the same `libnvinfer`/`trtexec` binaries. Only **fp32** was possible:
fp16 on TRT 11 needs `python-onnx` + `python-onnxconverter-common` (vsmlrt `convert_model()`),
which wait for the root step. vsmlrt 3.23.2, `use_cuda_graph=True`, `static_shape=True`,
builder opt level 3, RGBS I/O, engine cache `~/.cache/omnideck-trt/`, models in
`~/.local/share/omnideck-trt/models/`.

Guard windows (same rules as ticket 02: `pgrep -x mpv` empty, `llm-guard acquire bench` with a
trap release, an mpv watcher, an Xid check after every command):

| Window | Held | Ran |
|---|---|---|
| 1–3 | 07:27:10–07:27:11, 07:29:49–07:29:50, 07:31:42–07:31:43 | failed at setup (vsmlrt str/bytes, then the trtexec env); no GPU work |
| 4 | 07:33:43–07:34:22 | first engine (v4.6 1920×1088) + smoke row |
| 5 | 07:36:00–07:39:11 | 3 more engines + 6 rows incl. a 60 s soak |

Each window logged `stopped LLM pair (restorable)` / `restored LLM pair`, `power cap -> 420W/300W`.

### Engine builds (fp32, offline via trt-build.py)

| Model | Source → padded | Build s | Engine MiB | First synth frame s |
|---|---|---|---|---|
| v4.6 | 1920×1080 → 1920×1088 | 27.3 | 717 | 0.31 |
| v4.6 | 1280×720 → 1280×736 | 20.0 | 343 | 0.14 |
| v4.26 | 1920×1080 → 1920×1088 | 26.1 | 308 | 0.30 |
| v4.26 | 1280×720 → 1280×768 | 21.1 | 164 | 0.15 |

### Results (fp32, k=2 unless noted)

S = vstrt `num_streams`. `valid` is yes for every row (0 Xid lines, 0 CUDA errors, no engine
built during the row).

| model | size | k | S | synth/s | out fps equiv | init cold s | warm re-init s | VRAM Δ MiB | CPU cores | GPU util % | GPU W |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 23 v4.6 | 1920x1080 | 2 | 1 | 42.26 | 84.51 | 0.711 | 0.565 | 3151 | 1.43 | 76.5 | 351 |
| 23 v4.6 | 1920x1080 | 2 | 2 | **69.53** | 139.07 | 0.848 | 0.694 | 4587 | 2.69 | 97.2 | 389 |
| 23 v4.6 | 1920x1080 (60 s soak, 4200 frames) | 2 | 2 | **69.52** | 139.04 | 0.849 | — | 2433 | 2.57 | 99.5 | 415 |
| 23 v4.6 | 1920x1080 | 6 | 2 | 69.98 | 83.98 | 0.845 | — | 2433 | 2.39 | 95.6 | 390 |
| 72 v4.26 | 1920x1080 | 2 | 1 | 36.07 | 72.14 | 0.655 | 0.523 | 3251 | 1.38 | 79.7 | 347 |
| 72 v4.26 | 1920x1080 | 2 | 2 | 53.72 | 107.44 | 0.814 | 0.662 | 5587 | 2.54 | 97.9 | 393 |
| 23 v4.6 | 1280x720 | 2 | 2 | **146.99** | 293.99 | 0.508 | 0.339 | 2277 | 2.61 | 95.6 | 388 |

Reading it:
- **TRT fp32 is 2.0× ncnn at fhd** (v4.6: 69.5 vs ncnn's 34.3 at gpu_thread 1) and 2.2× at
  720p (147 vs 66). That is above ticket 08's 1.5× bar even before fp16.
- **No Xid at 2 streams** in about 85 s of processing, including the 60 s soak. ncnn faulted
  about every 40–45 s at gpu_thread ≥ 2. This sample is not proof that TRT never faults.
- The 2-stream rows are **power-bound**: 97–99 % util at 389–415 W against the 420 W cap that
  llm-guard sets.
- Under the spec §6 rule (S ≤ 0.7 × CAP), headless fp32 would allow:
  - fhd ×3 → 71.93 (S 48 ≤ 48.7): borderline;
  - 720p ×4 → 95.9 (S 72 ≤ 102.9);
  - not fhd ×4 / ×6.
  - fp16 should raise this. Not measured yet.
- **Warm re-init is 0.5–0.7 s** (ncnn: 0.26 s). That is engine deserialize, CUDA graph capture
  and vsmlrt's pure-Python meshgrid (no `akarin` plugin here). Every mpv seek pays it (spec §1).
- VRAM Δ is noisy across rows (2.3–5.6 GiB for similar configs: the sampler window overlaps the
  previous process's teardown). Budget about 5–6 GiB at fhd for 2 streams until fp16 rows
  narrow it.
- fp16, RGBH and uhd were measured after the install. See the next section.

### TensorRT fp16, installed packages — 2026-12-16 07:49–07:56 EST

Installed by the coordinator at about 07:47 (snapper 400/401): `tensorrt` 11.5.0.63-1,
`vapoursynth-plugin-mlrt-trt-api4` 17.1-1, `python-onnxconverter-common` 1.16.0-1 and
`python-onnx` 1:1.23.2-2.1. Post-install checks (implementation lane):
- `import vsmlrt` from site-packages gives 3.23.2.
- `plugins_path` is the R81 autoload dir, and `trtexec_path` is `…/plugins/vsmlrt-cuda/trtexec`
  → `/usr/bin/trtexec` (11.5.0.63).
- `core.trt.Version()` → v17.1 / TRT 110500 / CUDA 13050.
- `hasattr(core, "rife")` is still True.
- `onnxconverter_common.float16.convert_float_to_float16` works on Python 3.14: a dry run wrote
  the fp16 ONNX.

Guard windows:
- 07:47:47–07:47:58: aborted at setup, no GPU work. vsmlrt needs `output_format=1` with RGBH
  input; this is fixed in `trt_setup()`.
- **07:49:58–07:56:25: the whole run.** About 6.5 min held: 6 engine builds, the 16-row
  `--matrix trt`, and the soak.
- It logged `stopped LLM pair (restorable)` → `restored LLM pair`, `power cap -> 300W`.
- Afterwards llm-guard showed `holders(0)`, and `llama-swap` and `comfyui` were active. GPU at
  1681 MiB, limit 300 W.
- `pgrep -x mpv` was empty before the run, and the watcher never fired.
- Kernel log since 07:49: **0 `NVRM: Xid` lines**. Child stderr: **0 CUDA errors**.

Commands (from `~/build/interp-bench`, each as one `bench-trt.sh` argument):

```bash
python3 trt-build.py --model 23 72 --size 1920x1080 1280x720 --jsonl results/trt-build.jsonl
python3 trt-build.py --model 23 --size 3840x2160 --uhd 1 --jsonl results/trt-build.jsonl
python3 trt-build.py --model 72 --size 3840x2160 --jsonl results/trt-build.jsonl
python3 rife-bench.py --engine trt --matrix trt --synth 480 --reinit 3 --jsonl results/rife-trt.jsonl --stop-file results/STOP
python3 rife-bench.py --engine trt --model 23 --size 1920x1080 --factor 2 --gpu-thread 2 --synth 10000 --reinit 0
```

Engine builds (fp16, RGBH I/O, builder opt level 3, offline):

| Model | Source → padded | Build s | Engine MiB | First synth frame s |
|---|---|---|---|---|
| v4.6 | 1920×1080 → 1920×1088 | 24.0 | 422 | 0.32 |
| v4.6 | 1280×720 → 1280×736 | 21.1 | 196 | 0.14 |
| v4.26 | 1920×1080 → 1920×1088 | 24.2 | 108 | 0.29 |
| v4.26 | 1280×720 → 1280×768 | 21.4 | 57 | 0.15 |
| v4.6 `scale=0.5` | 3840×2160 → 3840×2176 | 31.5 | 1657 | 1.19 |
| v4.26 | 3840×2160 → 3840×2176 | 40.7 | 395 | 1.20 |

Results. S is `num_streams`. Every row is valid, and none built an engine. uhd rows time 160
synthesized frames; the others time 480.

| model | size | uhd/scale | k | S | synth/s | out fps equiv | init cold s | warm re-init s | VRAM Δ MiB | CPU cores | GPU util % | GPU W |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| 23 v4.6 | 1920x1080 | — | 2 | 1 | 86.59 | 173.18 | 0.603 | 0.440 | 1983 | 1.70 | 75.2 | 323 |
| 23 v4.6 | 1920x1080 | — | 2 | 2 | **145.51** | 291.01 | 0.626 | 0.496 | 2835 | 3.36 | 91.4 | 357 |
| 23 v4.6 | 1920x1080 | — | 2 | 3 | 152.72 | 305.43 | 0.697 | 0.552 | 3691 | 4.37 | 94.3 | 355 |
| 23 v4.6 | 1920x1080 | — | 3 | 2 | 146.00 | 219.00 | 0.629 | 0.503 | 2835 | 2.98 | 88.6 | 359 |
| 23 v4.6 | 1920x1080 | — | 6 | 2 | 146.21 | 175.46 | 0.648 | 0.504 | 2835 | 2.68 | 94.6 | 361 |
| 23 v4.6 | **1920x1080 soak, 10000 frames, 68.4 s** | — | 2 | 2 | **146.27** | 292.53 | 0.694 | — | 1585 | 3.11 | 99.6 | 415 |
| 72 v4.26 | 1920x1080 | — | 2 | 1 | 61.74 | 123.47 | 0.538 | 0.404 | 2015 | 1.49 | 82.0 | 364 |
| 72 v4.26 | 1920x1080 | — | 2 | 2 | 88.69 | 177.38 | 0.596 | 0.477 | 3497 | 2.71 | 96.1 | 387 |
| 72 v4.26 | 1920x1080 | — | 3 | 2 | 89.00 | 133.50 | 0.604 | 0.483 | 3477 | 2.49 | 96.6 | 383 |
| 72 v4.26 | 1920x1080 | — | 6 | 2 | 88.91 | 106.69 | 0.610 | 0.512 | 3497 | 2.39 | 96.6 | 385 |
| 23 v4.6 | 1280x720 | — | 2 | 1 | 191.40 | 382.80 | 0.366 | 0.212 | 1067 | 1.75 | 74.3 | 290 |
| 23 v4.6 | 1280x720 | — | 2 | 2 | **316.14** | 632.27 | 0.376 | 0.242 | 1451 | 3.33 | 89.1 | 288 |
| 72 v4.26 | 1280x720 | — | 2 | 2 | 185.95 | 371.90 | 0.374 | 0.240 | 1829 | 2.75 | 93.4 | 346 |
| 23 v4.6 | 3840x2160 | scale 0.5 | 2 | 1 | 24.46 | 48.93 | 1.863 | 1.889 | 6545 | 2.44 | 61.4 | 261 |
| 23 v4.6 | 3840x2160 | scale 0.5 | 2 | 2 | **37.91** | 75.83 | 2.033 | 2.226 | 9497 | 6.22 | 86.0 | 303 |
| 72 v4.26 | 3840x2160 | full res | 2 | 1 | 15.40 | 30.80 | 1.717 | 1.577 | 7109 | 1.71 | 79.7 | 345 |
| 72 v4.26 | 3840x2160 | full res | 2 | 2 | 22.53 | 45.06 | 1.947 | 1.826 | 13017 | 3.05 | 96.0 | 392 |

Notes:
- **fp16 vs fp32** at v4.6 fhd, 2 streams: 145.5 against 69.5 (2.1×). At 720p: 316 against 147.
- **k does not change synth/s** (k=2/3/6 all about 146 for v4.6), as with ncnn.
- **VRAM Δ** for the matrix rows includes 3 warm re-inits in the same process. The soak (no
  re-init) peaked at Δ 1585 MiB. Budget the higher figure, because each mpv seek rebuilds the
  script.
- **uhd** rows are short (160 frames, 4–10 s). Treat them as ±10 %.
- **v4.6 at `scale=0.5`** writes `rife_v4.6.onnx_scale0.5.onnx` next to the model (in the user
  models dir).

### ncnn vs TensorRT, side by side (v4.6; spec §6 rule S ≤ 0.7 × CAP; headless)

> **Power cap (added 2026-12-16 after review):** every TensorRT number in this document was
> measured while `llm-guard` held the GPU, which raises the RTX 3090's power limit from 300 W to
> **420 W**. The fhd soak (146.27 synth/s) ran power-bound at 415 W / 99.6 % util. A host without
> the guard (generic OmniDeck users, or r2d2 with the guard missing) stays at its own limit (300 W
> on r2d2), so its effective TRT CAP is lower. The 0.7 headroom and the watchdog cover the gap; the
> CAP comment in the repo `interpolate-rife.vpy` says so (the host `.vpy` always runs under the
> guard). The ncnn rows also ran under the guard.

| Class | ncnn G=1 synth/s | TRT fp32 S=2 | TRT fp16 S=2 | TRT fp16 / ncnn | ncnn 0.7×CAP | TRT fp16 0.7×CAP | warm re-init ncnn / TRT fp16 | VRAM Δ ncnn / TRT fp16 |
|---|---|---|---|---|---|---|---|---|
| sd 1280×720 | 66.06 | 146.99 | **316.14** | 4.8× | 46.2 | 221 | 0.25 / 0.24 s | 658 / 1451 MiB |
| fhd 1920×1080 | 34.28 | 69.52 | **146.27** (soak) | 4.3× | 24.0 | 102 | 0.26 / 0.50 s | 766 / 1585–2835 MiB |
| uhd 3840×2160 | ~8 (G=1 est.; 11.1 G=2) | — | **37.91** (`scale=0.5`) | ~4.7× | 5.6 | 26.5 | 0.40 / 2.23 s | ~4000 (G=2) / 9497 MiB |

| Target | Needs S | ncnn | TRT fp16 | Engine that meets it |
|---|---|---|---|---|
| 1080p → 143.86 at 1080p288 | 120 | no (24) | no (102; raw 146) | **none** (TRT tops out at ×4 → 95.9) |
| 1080p → 287.7 at 1080p288 | 264 | no | no | **none** |
| 4K source at 4k144, ≥ 71.93 | 48 | no (5.6) | no (26.5) | **none** (TRT ×2 → 47.95 is borderline: 24 ≤ 26.5) |
| 4K source at 4k60, 59.94 | ≈ 60 | no | no | **none** |
| (for reference) 720p → 143.86 at 1080p288 | 120 | no | yes (221) | TRT |
| (for reference) 1080p → 95.9 at 1080p288 | 72 | no | yes (102) | TRT |

**Recommended TRT config:**
- **Model and settings:** v4.6, fp16, RGBH I/O, `num_streams=2`, CUDA graphs, static shapes.
- **Engines:** 1280×736 / 1920×1088 / 3840×2176 at `scale=0.5`, pre-built offline into
  `~/.cache/omnideck-trt/`.
- **VRAM need (peak + 1 GiB):** 3 GiB sd, 4 GiB fhd, 11 GiB uhd.
- **Seek cost (warm re-init):** 0.24 s sd, 0.50 s fhd, 2.2 s uhd.
- **Cold init:** 0.38 / 0.63 / 2.0 s.
- **Why not 3 streams:** only +5 % at fhd, for +0.85 GiB and +1 core.
- **Why not v4.26:** 39 % slower at fhd.

Disk after the run:
- `~/.cache/omnideck-trt`: 4.4 GB (fp32 + fp16 engines; the 4 fp32 engines, about 1.5 GB, can go).
- `~/.local/share/omnideck-trt`: 84 MB.
- `~/build/trt-models`: 832 MB of archives.
- `~/build/aur-review/tensorrt`: 5.7 GB. `src/` and the NVIDIA tarball were deleted, freeing
  9.85 GiB of files (df +8.35 GiB on compressed btrfs). The `pkg/` tree, the git mirrors and
  the built `.pkg.tar.zst` remain.

### Build findings (ticket 08)

1. **API4 fork build:** `Ichunjo/vs-mlrt` deleted its CMakeLists/config.h (it now builds through
   `Jaded-Encoding-Thaumaturgy/vs-wheels`). The local PKGBUILD uses vs-wheels'
   `vsmlrt/trt/CMakeLists.txt` at a pinned commit. Fork pinned at `71c4c86` (tag v17.1), the
   commit vs-wheels pins for its TRT 11.5.0.63 wheel. The build is clean against TRT 11.5 and R81,
   with only TRT deprecation warnings. `core.trt.Version()`: `version v17.1, tensorrt_version 110500,
   cuda_runtime_version 13050`; `DeviceProperties(0)` reports the RTX 3090.
2. **vsmlrt.py vs the fork:** the fork returns `Version()`/`DeviceProperties()` data as `str`,
   but upstream vsmlrt.py calls `.decode()` on it. Unpatched, `import vsmlrt` fails with
   `vsmlrt: cannot load any filters`, and engine names would fall back to `device0`. The fix is
   the local `vsmlrt-api4-str.patch` (adds an `_as_str()` helper; 5 call sites).
3. **onnxconverter-common source is gone:**
   - The AUR PKGBUILD's `github.com/microsoft/onnxconverter-common/archive/refs/tags/v1.16.0.tar.gz`
     returns 404; the repo is missing under both `microsoft/` and `onnx/`.
   - The local PKGBUILD installs the PyPI 1.16.0 wheel (sha256 `df39ee96…852f7`) offline with
     the already-installed pip.
   - It is **needed**: on TRT ≥ 11, vsmlrt converts the ONNX to fp16 before trtexec, trying
     onnxconverter-common first, then nvidia-modelopt.
   - Python 3.14 import is unverified until `python-onnx` is installed.
4. **TensorRT package:** the AUR PKGBUILD is unchanged.
   - Tarball and `TensorRT` tag sha256 pass; the submodules are pinned by gitlinks.
   - cmake configure clones abseil `20250512.1`, protobuf `v33.4` and nanobind `v2.12.0`
     (FetchContent, tag-pinned).
   - The C++/CUDA build ran via a build-only copy of `build()` with identical cmake args: 8m11s
     at `-j10`, niced.
   - Then `makepkg -R` with `pkgname=(tensorrt)` packaged only `tensorrt`. This skips
     `python-tensorrt` and `tensorrt-cross-builder-libs`, whose wheel steps need python-build /
     python-installer / python-ml-dtypes / python-onnx as makedeps. Nothing in this spike uses
     them.
   - Note: non-login ssh shells lack `/opt/cuda/bin` on PATH. Builds need
     `CUDA_PATH=/opt/cuda PATH=/opt/cuda/bin:$PATH NVCC_CCBIN=/usr/bin/g++`, as
     `/etc/profile.d/cuda.sh` sets.
5. **vsmlrt RIFE constraints:**
   - Frame dims must be a multiple of 32 (v4.6) or 64 (v4.26) for implementation 1, so the
     harness pads and crops: 1080 → 1088, 720 → 736/768, 2160 → 2176.
   - Without `akarin`, scene-change selection uses a Python `FrameEval` per synthesized frame,
     and fractional multipliers are unavailable (they need `akarin.PickFrames`).

## Findings for later tickets (not fixed here: no host edits in 01/02)

1. **`tv-toggles.lua` is loaded twice** by mpv with the shim config dir: once via
   `scripts-append=` in `mpv.conf`, and again via the `scripts/tv-toggles.lua` symlink
   (autoload). The log shows script names `tv_toggles` and `tv_toggles2`. Both register
   file-loaded, seek and playback-restart handlers and the F-key bindings, so every append
   happens twice and an F4 press only reaches the instance whose forced section wins. The
   shim cmdline in spec §1 has no `--load-scripts=no`, so cast playback most likely behaves
   the same. Ticket 04 should drop one of the two (and back up first).
2. **Paused filter changes loop.** Started with `--pause`, the vf append caused a refresh
   seek. The seek heal removed `@tvinterp`, playback-restart re-appended it, and this repeated
   without settling (about 20 vf commands in the first 0.25 s; `vf` read back empty when the
   wrapper gave up 20 s later). It was observed with both instances loaded.
   Ticket 04's heal logic should ignore refresh seeks while paused, or heal only on a real
   seek.
3. **VapourSynth R81 range props.** mpv sets the legacy `_ColorRange` (0 full, 1 limited). R81
   converts it to `_Range`, where `VSC_RANGE_LIMITED = 0` and `VSC_RANGE_FULL = 1` (inverted),
   and it emits a DeprecationWarning. The `range=` argument of `core.resize.*` uses zimg
   numbering (0 limited, 1 full). Ticket 03 must not copy `_ColorRange` numbers into `range=`
   unconverted. Pass `range=0` for limited, or let zimg read `_Range` from the frame.
4. R81 `std.Expr` has no `X`/`Y`/`N`/`%` tokens (it reports "failed to convert"). Only
   `mv resize std text` are loaded. Templates must not rely on akarin-style Expr.

## Host integration — tickets 03–06, 2026-12-16 08:10–08:44 EST

Installed on r2d2 (backups `<file>.bak-20261216`, perms kept): `tv-profiles/tv-interpolate.vpy`,
`tv-profiles/tv-toggles.lua`, `mpv.conf` (dropped the duplicate `scripts-append`), `input.conf`
(docs). Copies: [`host-snapshot/`](host-snapshot/) (originals in `host-snapshot/orig/`). Tools:
`packaging/interp-bench/vpy-check.py` (runs the .vpy headless the way mpv does) and `tv-drive.py`
(one standalone mpv per scenario, refuses to start if a cast is playing, kills only its own PID).
Raw data: [`data/ticket-03/`](data/ticket-03/), [`data/ticket-04/`](data/ticket-04/),
[`data/ticket-06/`](data/ticket-06/) (per-second CSV, nvidia-smi samples, summaries with
`vo_passes`, `runs.jsonl` with the toggles state per run, `session.log`).

### Ticket 03 — `.vpy` headless checks (vspipe-equivalent, `vpy-check.py`)

Inputs carry mpv's props (`_ColorSpace`, legacy `_ColorRange`, `_ChromaLocation`, a `_MP_IMAGE`
blob, durations). GPU rows ran in one guarded window (`bench-trt.sh`, 08:12:39–08:13:12, 0 Xid).

| user-data | input | engine / class | k → target | out format = in | every k-th frame = source | synth `_MP_IMAGE` / `_Matrix` kept | out fps headless |
|---|---|---|---|---|---|---|---|
| ai-1080p288 | 1920×1080 P8, cs 1 | trt fhd (1920×1088) | 4 → 95.904 | yes | yes (0, k, 2k) | yes / 1 | 195 |
| ai-1080p288 | 3840×2160 P10, cs 9 | trt fhd (downscaled to 1080p in YUV) | 4 → 95.904 | yes (1920×1080 P10) | yes | yes / 9 | 186 |
| ai-1080p288 | 1280×720 P8 | trt sd (1280×736) | 6 → 143.856 | yes | yes | yes / 1 | 381 |
| ai-1080p288-encnn | 1920×1080 P8 | ncnn fhd, G=1 | 2 → 47.952 | yes | yes | yes / 1 | 57 |
| ai-1080p288-encnn | 1280×720 P8 | ncnn sd | 2 → 47.952 (×3 needs 48 > 46.2) | yes | yes | yes / 1 | 116 |
| ai-1080p288, `OMNIDECK_TRT_ENGINE_DIR=<empty>` | 1920×1080 | ncnn, `reason=trt-engine-missing` | 2 → 47.952 | yes | yes | yes | 60 |
| ai-4k144 | 3840×2160 P10 | trt uhd (3840×2176, scale 0.5) | 2 → 47.952 | yes | yes | yes / 9 | 70 |
| ai-4k144 | 1920×1080 | trt fhd | 3 → 71.928 | yes | yes | yes | 215 |
| ai-4k60 | 3840×2160 | passthrough, `no-clean-target`, hint "use the TV's motion smoothing" | — | yes | — | — | — |
| ai-1080p144 | 1920×1080 | trt fhd | 3 → 71.928 | yes | yes | yes | 208 |
| ai-1080p288, `OMNIDECK_RIFE_FORCE_MISSING=1` | 1920×1080 | mvtools, `reason=plugin-missing` | → 143.856 | yes | — | — | 329 |

- `smooth`/`ultra` × {1080p288, 4k144, 4k60} × {1080p, 2160p}: output fps, format and the md5 of
  the first 24 frames equal the `.bak-20261216` script's (8/8 combinations, 24/24 frames each).
- `grep -c 'get_frame(' tv-interpolate.vpy` = 0.
- **R81 prop trap, second form:** `_ColorRange` is an alias of `_Range` on R81 frames, so
  `del props["_ColorRange"]` also deletes `_Range` (found in this run: synthesized frames lost
  `_Range`). The script sets `_Matrix/_Range/_ChromaLocation` and never deletes `_ColorRange`.

### Tickets 04/05 — headless mpv drills (`--vo=null`, shim config dir)

| Drill | Result |
|---|---|
| `tv-toggles` instances in the mpv log | 1 (`tv_toggles`), was 2 (`tv_toggles`, `tv_toggles2`) |
| `TV_TOGGLES_VRAM_FREE_MIB=1000` | smooth, reason `AI skipped: GPU busy (1.0 GiB free)` |
| `TV_TOGGLES_VRAM_FREE_MIB=3000` (< 4 GiB TRT fhd, ≥ 2 GiB ncnn) | `ai-…-encnn`, ncnn 47.95 |
| `OMNIDECK_RIFE_FORCE_MISSING=1` | vpy runs CPU smooth; Lua latches smooth, reason `AI unavailable (plugin-missing)` |
| `OMNIDECK_RIFE_FAULT_AFTER=300` (runtime filter error in the ai chain) | `Disabling filter tvinterp` → smooth (not off), reason `filter error: Filter error at frame 300` |
| Watchdog: ncnn forced ×6 (`tv-ai-force 144`) | 18 s: step to `-t142` (vpy picks ×2); 36 s: still 60 drops/s → smooth, reason `AI too slow (… 487 drops/8s)` (`data/ticket-04/`) |
| Keys F5 ×6, F9, F4 ×4, F1 | scalers and `glsl-shaders` cycle as listed; F4 off→smooth→ai→ultra→off; F1 clears vf and shaders; 0 Lua errors |
| **TRT + VS core re-creation** | **mpv segfaulted in `libnvinfer.so.11.5.0`** on the first seek / filter change after an `ai` TRT run (3 coredumps, 08:20–08:23). Backtrace: VapourSynth `dlopen` of `libvstrt.so` → `libnvinfer_plugin.so.11` initializer → crash. mpv creates a new VS core per script instance, the headless bench never did. **Fix:** the .vpy pins `libvstrt.so`, `libnvinfer_plugin.so.11`, `libnvinfer.so.11` with `RTLD_NODELETE` (ctypes). 0 segfaults after it (every later seek/pause/fault run). |

### Ticket 06 — E2E on the TV (1080p288, session in HDR), 08:28–08:44

Standalone mpv under D6 via `tv-drive.py --tv`, shim config dir; `pgrep`/IPC check before every
run and a watcher during it (never fired: no cast). llm-guard held as `bench` for the session
(08:28:20–08:41:42 and 08:42:18–08:43:36), released by trap; afterwards `holders(0)`, llama-swap
and comfyui active, cap 300 W. Kernel log since 08:00: **0 `NVRM: Xid` lines**. Window: 60 s at
1 Hz, 10 s after playback runs (spec §11). The mode switch from the default smooth happens just
before the window; "drops before" is `frame-drop-count` at the first sample.

| Run | Clip | interp | engine, k → T | est-vf-fps mean / min | Δdrops (60 s) | drops/s | drops before | Δvo-delayed | mpv cores | VRAM used peak / free min MiB | mpv VRAM MiB | GPU util % | GPU W | out params | target params |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| tv-A-smooth | A 1080p SDR | smooth | MVTools → 143.856 | 143.856 / 143.856 | 0 | 0.000 | 44 | 0 | **4.79** | 2030 / 22082 | 507 | 19.5 | 147 | yuv420p bt.1886 bt.709 | bt.1886 bt.709 |
| tv-A-ai-trt | A | ai | **TRT** fhd ×4 → 95.904 | 95.904 / 95.904 | **0** | 0.000 | 0 | 0 | **1.46** | 3583 / 20529 | 2056 | 65.1 | 312 | yuv420p bt.1886 bt.709 | bt.1886 bt.709 |
| tv-A-ai-ncnn | A | ai (`tv-ai-engine ncnn`) | **ncnn** fhd ×2 → 47.952 | 47.952 / 47.952 | **0** | 0.000 | 7 | 0 | 0.64 | 2573 / 21539 | 1024 | 46.8 | 248 | yuv420p bt.1886 bt.709 | bt.1886 bt.709 |
| tv-E-ai-trt | E 720p SDR | ai | TRT sd ×6 → 143.856 | 143.856 / 143.856 | 0 | 0.000 | 29 | 0 | 1.09 | 2863 / 21250 | 1326 | 58.9 | 298 | yuv420p bt.1886 bt.709 | bt.1886 bt.709 |
| tv-E-ai-trt-ravu | E | ai + F5 ravu | TRT sd ×6 → 143.856 | 143.856 / 143.856 | 0 | 0.000 | 0 | 0 | 1.13 | 2870 / 21242 | 1333 | 63.7 | 322 | yuv420p bt.1886 bt.709 | bt.1886 bt.709 |
| tv-E-ai-trt-fsr8 (first budget rule) | E | ai + F5 FSRCNNX 8 | TRT sd ×6 → 143.856, **watchdog → ×4 → 95.904** at ~28 s | 118.1 / 84.9 | 37 in 10 s before the step¹ | — | 12 | 0 | 1.00 | 3063 / 21050 | 1525 | 57.8 | 313 | yuv420p bt.1886 bt.709 | bt.1886 bt.709 |
| tv-E-ai-trt-fsr8-capped (final rule) | E | ai + F5 FSRCNNX 8 → **ravu** (OSD: "FSRCNNX 8 over GPU budget at 144 fps -> ravu") | TRT sd ×6 → 143.856 | 143.856 / 143.856 | 0 | 0.000 | 30 | 0 | 1.13 | 3040 / 21072 | 1503 | 63.3 | 318 | yuv420p bt.1886 bt.709 | bt.1886 bt.709 |
| tv-B-smooth | B 4K HDR10 → 1080p | smooth | MVTools → 143.856 | 143.856 / 143.856 | 0 | 0.000 | 0 | 0 | **6.14** | 2710 / 21403 | 1186 | 24.2 | 154 | **yuv420p10 pq bt.2020** | **pq bt.2020** |
| tv-B-ai-trt | B | ai | TRT fhd ×4 → 95.904 (downscaled to 1080p in YUV first) | 95.904 / 95.904 | **0** | 0.000 | 0 | 0 | **2.21** | 4448 / 19665 | 2921 | 69.9 | 327 | **yuv420p10 pq bt.2020** | **pq bt.2020** |

¹ The step re-inits the filter and `frame-drop-count` restarted, so the window delta reads −7.
The watchdog's own sample: 37 drops in 10 s at T 143.9 (threshold 1 % = 14.4).

VO fresh-pass totals at the end of the window (`vo_passes` in the summaries): A ai-trt 0.25 ms,
B ai-trt 0.38 ms, E ai-trt 0.45 ms, E + ravu 0.74 ms, E + FSRCNNX 8 1.47 ms (at 95.9 fps, after the
step). They match the ticket-05 preview (0.39 / 0.78 / 1.35 ms).

**Reading it.**
- TRT ×4 → 95.9 holds on the TV for 1080p SDR and for 4K HDR10 (downscaled), with 0 drops and
  1.5–2.2 cores instead of 4.8–6.1 for CPU smooth at 143.86. The GPU goes to 65–70 % at
  312–327 W (cap 420 W while the guard holds).
- 720p TRT ×6 → 143.86 holds (0 drops, 1.1 cores), and also with ravu. With FSRCNNX 8 on top
  it held for ~25 s, then a burst of drops tripped the watchdog. The shader budget now charges
  RIFE's share of its *usable* capacity (`synth_rate / (0.7 × CAP)`), so at sd ×6 FSRCNNX 8 is
  refused and ravu is used; at ×4 it is admitted (that is what ran clean after the step).
- ncnn ×2 → 47.95 at fhd held on the TV (0 drops), though it dropped heavily in the headless
  `--vo=null` mpv drill; fhd ncnn stays borderline as ticket 02 said, and the watchdog covers it.
- HDR10: `video-out-params` `yuv420p10 pq bt.2020` and `video-target-params` `pq bt.2020` with
  `ai` on. Andrew still has to eyeball a highlight scene (ticket 06 acceptance).

**Fault and seek tests on the TV.**
- Engine missing (`OMNIDECK_TRT_ENGINE_DIR=/tmp/omnideck-no-engines`): ncnn ×2 → 47.95, status
  `reason=trt-engine-missing`, OSD "Interpolation AI: NCNN v4.6 fhd 23.98 -> 47.95 (trt-engine-missing)"
  (screenshot checked, not committed). No engine was built (none in that dir afterwards).
- Seek (TRT fhd ×4): 5 relative seeks in 10.1 s. Seek → `playback-restart` 646 / 616 / 620 / 630 /
  619 ms; **0 vf changes** (no heal for `ai`); 7 VS inits in the log (1 smooth + 1 ai + 5 seeks,
  so one re-init per seek); 12 s later `vf` = `ai-1080p288`, est-vf-fps 95.904, 1 drop in total.
- Pause (TRT): two F4 changes while paused → 4 refresh seeks (ignored), 4 vf changes (the two
  rebuilds), **0 vf changes in the last 3 s**, playback advances after unpause. The ticket-01 loop
  is gone. Smooth: same result; smooth seeks heal once each (2 vf changes per seek).
- Not run (need a mode change, so Andrew on the couch): 4k144 (1080p source ×3 → 71.93 with VO
  upscale; 4K source ×2 → 47.95 borderline) and 4k60 (passthrough + OSD hint). Headless
  `vpy-check` rows above cover their target selection.

## Review fixes — 2026-12-16 09:45–10:04 EST (ticket 07 fixup, host 04b)

Fixes for [`review/index.md`](review/index.md) findings 1–12/15:
[`tickets/07-repo-gpu-profile/fixup-review/index.md`](tickets/07-repo-gpu-profile/fixup-review/index.md).

### Ticket 07 acceptance — the repo's `interpolate-rife.vpy` on r2d2 (`vpy-check.py`)

Rendered like `media_profiles::render()` (placeholders `{{TIER_INFO}}`, `{{DISPLAY_FPS_HINT}}` =
287.927) and run headless in one guarded window (`llm-guard acquire bench`, 10:03:05–10:03:35,
cap 420 W, 0 Xid). Log: [`data/ticket-07/vpy-check-repo.log`](data/ticket-07/vpy-check-repo.log),
script: [`data/ticket-07/accept.sh`](data/ticket-07/accept.sh). Display 287.927 Hz unless noted.

| user-data / env | input | engine / class | k → target | out = in format | k-th frames = source | out fps headless |
|---|---|---|---|---|---|---|
| `ai-d1920x1080` | 1920×1080 P8 | trt fhd (1920×1088) | 4 → 95.904 | yes | yes | 196 |
| `ai-d1920x1080` | 3840×2160 P10 | trt fhd (downscaled in YUV) | 4 → 95.904 | yes (1920×1080 P10, `_Matrix` 9) | yes | 190 |
| `ai-d1920x1080` | 1280×720 P8 | trt sd (1280×736) | 6 → 143.856 | yes | yes | 383 |
| `""` (mpv without `user-data`) | 1920×1080 | trt fhd | 4 → 95.904 | yes | yes | 196 |
| `ai-d1920x1080-encnn` | 1920×1080 | ncnn fhd, G=1 | 2 → 47.952 | yes | yes | 62 |
| `OMNIDECK_TRT_ENGINE_DIR=<empty>` | 1920×1080 | ncnn, `reason=trt-engine-missing` | 2 → 47.952 | yes | yes | 63 |
| `OMNIDECK_RIFE_FORCE_MISSING=1` | 1920×1080 | mvtools, `plugin-missing` | → 287.927 | yes | — | 359 |
| display 60 Hz | 1920×1080 | mvtools, `no-clean-target` + hint | → 60 | yes | — | 277 |
| `ai-d2560x1440`, display 60 Hz | 3840×2160 P10 | passthrough, `no-clean-target` | — | **yes, 3840×2160 untouched** (finding 12: no CPU downscale on passthrough) | — | 367 |
| `ai-d3840x2160`, display 143.963 | 3840×2160 P10 | trt uhd (3840×2176, scale 0.5) | 2 → 47.952 | yes | yes | 67 |

The status file is now per process (`omnideck-interp-status-<pid>.json`); `vpy-check.py` reads either
name. Each row's status `pid` equals the checker's pid.

### Host drills (ticket 04b) — headless mpv, shim config dir, `toggles-drill.py`

`packaging/interp-bench/toggles-drill.py` (one standalone `--vo=null --ao=null` mpv per drill, the
tv-drive.py busy check and watcher, kills only its own PID). Data:
[`data/ticket-04b/`](data/ticket-04b/) (`drill-*.json`, plus the `tv_toggles`/vf lines of each mpv log).

| Drill | Result |
|---|---|
| `f4cycle`, `OMNIDECK_RIFE_FORCE_MISSING=1`, F4 ×8 from smooth | selected `ai → ultra → off → smooth → ai → ultra → off → smooth`; both ai presses ran `smooth-1080p288` (reason `AI unavailable (plugin-missing)`). Before the fix this looped smooth ↔ ai. |
| `fallback`, forced missing: select ai, then 3 × `seek +30` | before: selected ai, running smooth, vf `smooth-1080p288`; after each seek vf `smooth-1080p288`; **0 ai statuses after the fallback** (the last status is `quality=smooth`, mvtools). |
| `seeks`, smooth: two `seek +10` 1 s apart | **2 heals** (remove + append twice); paused `seek -20`: 0 vf changes while paused, **1 heal on unpause**; 0 vf events in the 4 s after. |
| `seeks` baseline: same drill, pre-fix script (`.bak-20261216b`, loaded alone) | 1 heal for the two seeks, 0 heals on unpause: the review's finding 3 on the real player. |

All drills: 1 `tv_toggles` instance, 0 Lua errors, mpv exit 0, the watcher never fired; llm-guard
`holders(0)` and the LLM pair active afterwards. A first attempt started at 120 s into 120 s clips
(EOF): the drill default is now 5 s.

## Review fixes round 2 — 2026-12-16 10:19–10:24 EST (re-review N1–N7)

Fixes for the re-review (`review/index.md` → "Re-review (round 2)"):
[`tickets/07-repo-gpu-profile/fixup-review/index.md`](tickets/07-repo-gpu-profile/fixup-review/index.md) → "Round 2".

### Repo toggles on a real player (N2b) — headless mpv on r2d2, rendered profile dir

The profiles were rendered on xena with `XDG_CONFIG_HOME=~/build/interp-bench-07c cargo run --release
-- mpvprofiles` and copied to the same path on r2d2. That is a scratch dir, not the shim's. The
render tier came out as display unknown / 6 threads / virtio GPU, so the baked display hint is 0,
and every drill passes `OMNIDECK_DISPLAY_FPS=287.927` (the TV mode). `toggles-drill.py --flavor
repo` runs `--no-config --include=<dir>/mpv.conf` and drives `user-data/omnideck-toggles`. Data:
[`data/ticket-07/round2/`](data/ticket-07/round2/) (`drill-*-repo.json`, plus the toggles/vf
lines of each mpv log).

| Drill | Result |
|---|---|
| `f4cycle`, `OMNIDECK_RIFE_FORCE_MISSING=1`, F4 ×8 from off | selected `smooth → ai → ultra → off → smooth → ai → ultra → off`. Both ai presses ran `interpolate-basic` (reason `AI unavailable (plugin-missing)`), so F4 moved on from the selection. |
| `fallback`, forced missing: select ai, then 3 × `seek +30` | before: selected ai, running smooth, chain `interpolate-basic`; `interpolate-basic` after each seek. **0 ai statuses after the fallback**. The last status is the vpy's mvtools status, and its `pid` is mpv's (4045307 = the per-pid file agrees between Lua and `.vpy`). |
| `seeks`, smooth: two `seek +10` 1 s apart; paused `seek -20`; 4 s idle | 2 heals; 0 vf commands while paused; 1 heal on unpause; 0 vf commands idle. Heals are counted from the mpv log between `DRILL-MARK` lines: the remove + append land ~15 ms apart, and mpv coalesces them into one `vf` property change. |
| `ai` (**GPU, TRT**), `--script-opts=omnideck-llm_guard=~/.local/bin/llm-guard`: ai, then `seek +30`, re-read the status | before and after the seek: `trt fhd k=4 → 95.904`, chain `interpolate-rife:ai`. `status_time` 1797434622.86 → 1797434626.97 (**rewritten after the seek, re-polled**), status pid = mpv pid. `estimated-vf-fps` 95.904, 3 drops. Subprocess log: `timeout -k 1 15 llm-guard acquire omnideck-mpv` at file load, `timeout -k 1 2 nvidia-smi`, `timeout -k 1 5 journalctl … NVRM: Xid` every 4 s, `llm-guard release omnideck-mpv` at exit. |

All repo drills: 1 `omnideck_toggles` instance, 0 Lua errors, mpv exit 0, the watcher never fired,
and the per-pid status file was removed at exit (`status_file_left: false`).

**GPU window.** The ai run was inside `llm-guard acquire bench`, 10:23:42–10:23:56, with a
`trap` release ([`ai-drill.sh`](data/ticket-07/round2/ai-drill.sh),
[`ai-drill.log`](data/ticket-07/round2/ai-drill.log)): 420 W cap, 1422 MiB used before. After
release ([`guard-after-release.txt`](data/ticket-07/round2/guard-after-release.txt)): `holders(0)`,
`restorable=no`, `systemctl is-active llama-swap comfyui` → `active` / `active`, 1681 MiB, 300 W cap,
0 `NVRM: Xid` lines since the start. No mpv was running before or after.

### Host round 2 (N6: finding 9 + Xid timeout on `tv-toggles.lua`) — re-run drills

Data: [`data/ticket-04b/round2/`](data/ticket-04b/round2/).

| Drill | Result |
|---|---|
| `f4cycle`, forced missing, from smooth | `ai → ultra → off → smooth → ai → ultra → off → smooth`; both ai presses ran `smooth-1080p288`. Pass. |
| `seeks` | 2 heals / 0 paused vf / 1 heal on unpause / 0 idle. Pass. |
| `seeks` baseline (`.bak-20261216b`, pre-round-1, loaded alone) | 1 / 0 / 0 / 0, fail as expected (finding 3). With log-based counting the result is the same as round 1's. |

### Gate (xena)

- Lua harness, current script: 69/69 under luajit, lua5.4 and lua5.5. The round-1 script under
  the round-2 harness: 61 passed, 8 failed (N1 ×4, N5 ×2, N7 ×2).
- `cargo clippy --release --all-targets -- -D warnings`: rc 0.
- `OMNIDECK_REQUIRE_SCRIPT_TESTS=1 cargo test --release`: 172 passed, 0 failed, 1 ignored;
  `toggles_behaviour_harness` and `rife_target_policy` ran (not skipped).

## Offline pre-render — 2026-12-16 11:40–14:20 EST

`packaging/interp-bench/prerender.sh`, RIFE v4.26 heavy (`vsmlrt` 4262), TensorRT fp16, 2 streams,
k=6 → 143.856, hevc_nvenc p7 CQ 16 10 bit, 120 s test clips, llm-guard held (420 W cap).

| Clip | Flow scale | Render speed (output fps) | 120 s clip | 2 h film (est.) | Size per 120 s | Bitrate |
|---|---|---|---|---|---|---|
| A 1080p SDR | 1.0 | 57.4 | 5.1 min | ~5 h | 493 MB | ~33 Mb/s |
| B 4K HDR10 | 1.0 (required: v4.26 has no 0.5 rewrite in vsmlrt) | 14.1 | 20.8 min | ~20 h | 1.05 GB | ~70 Mb/s |

Headless 4K speed (short sample, k=6): v4.6 at scale 0.5 26.8 output fps, v4.26 17.3, v4.26 heavy
10.7 (the full render ran faster, 14.1).

Decode and playback of the results (interp off, shim config, TV at 1080p288, 60 s window):

| File | Raw NVDEC (ffmpeg) | mpv nvdec-copy untimed | TV: est-vf-fps | drops / delayed | mpv cores | GPU util | out params |
|---|---|---|---|---|---|---|---|
| A 1080p ×6 | 1560 fps | — | 143.857 | 0 / 0 | 0.31 | 23 % | p010 bt.1886 bt.709 |
| B 4K HDR ×6 | 491 fps | 490 fps | 143.856 | 0 / 0 | 1.02 | 44 % | p010 pq bt.2020 |

Findings:
- `mv.Analyse` requests frames 0–1 at creation; under mpv that returns black dummies (12 black
  frames at k=6). Live playback was thought to hide it (hr-seek
  discards them), but arrow keys are keyframe seeks: `ai` showed them after every one, fixed
  2026-12-22 with blank stand-ins for frames 0-1 in `scene_tagged`; the pre-render uses a PlaneStats
  luma-difference cut detector instead.
- Creating a resize node inside the `FrameEval` callback deadlocked VapourSynth R81 at 3840×2160
  HDR10 (every model, k=2 and 6, 1 or 2 streams). Fixed by creating every converter up front, in
  `prerender.vpy` and in the repo's `interpolate-rife.vpy` (re-checked on r2d2: TRT fhd ×4 from a
  4K source, uhd ×2 at 4k144, fhd ×4: all pass). The host `tv-interpolate.vpy` has the same
  pattern, unchanged.
- MKV millisecond timestamps make `container_fps` read 166.667; playback timing is correct
  (mean frame interval 6.95 ms) and the toggles correctly pass the file through (`no-gain`).
- Not tested: the 4K file at the 4k144 mode (needs a mode switch).
