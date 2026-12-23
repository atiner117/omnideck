# interp-bench — measuring TV interpolation on r2d2

Two small tools for the GPU interpolation work (`artifacts/gpu-interpolation/`). `measure-mpv.sh`
samples a running mpv over its JSON IPC socket for a fixed window (spec §11): it waits until
playback runs, skips 10 s, then records one row per second of `estimated-vf-fps`, drop counters,
output/target colour params, hwdec and the filter chain. Alongside that it records GPU memory,
utilisation and power from `nvidia-smi`, and the mpv process's CPU cores from `/proc`. It needs
only bash, socat, jq and nvidia-smi, and it never reads mpv's `path` property, which carries a
Jellyfin API key for shim streams. `rife-bench.py` is a headless VapourSynth benchmark of RIFE
(ncnn/Vulkan). It runs the planned host chain (YUV with mpv-style props → RGBS → `rife.RIFE` →
synthesized frames only → YUV) on generated content and reports synthesized frames per second,
cold init and warm re-init time (what each mpv seek pays), peak VRAM and CPU cores. It needs no
display and no mpv. Results go to `artifacts/gpu-interpolation/measurements.md`.

## Ticket 01 — harness, clips, CPU baseline

```bash
# copy the tools to r2d2 (scratch dir, nothing installed)
ssh r2d2 'mkdir -p ~/build/interp-bench/results'
scp -p packaging/interp-bench/{measure-mpv.sh,rife-bench.py} r2d2:build/interp-bench/

# dry run against any idle mpv (samples immediately; values are null while idle)
ssh r2d2 'cd ~/build/interp-bench && OUT_DIR=results ./measure-mpv.sh auto dryrun 5'

# test clips: 120 s stream copies cut on the media server, streamed to r2d2 (not mounted there)
ssh <media-server> "ffmpeg -nostdin -v error -ss 00:25:00 -i '<1080p SDR H.264 film>' \
  -t 120 -map 0:v:0 -map 0:a:0 -c copy -f matroska -" | ssh r2d2 'cat > ~/Videos/interp-test/A-1080p-sdr-h264.mkv'
# same for B (2160p HDR10), C (2160p HDR10 scope), D (2160p SDR 10-bit);
# E is A re-encoded: add  -vf scale=1280:720 -c:v libx264 -crf 16 -preset slow -c:a copy

# check the clips (B and C must be smpte2084/bt2020)
ssh r2d2 'cd ~/Videos/interp-test && for f in *.mkv; do ffprobe -v error -select_streams v:0 \
  -show_entries stream=width,height,pix_fmt,r_frame_rate,color_transfer,color_primaries:stream_side_data=side_data_type \
  -of compact "$f"; done'
```

Baseline run on the TV (only when the shim is not playing; approval D6). The standalone mpv
uses the shim's flags, environment and config dir, so `tv-toggles.lua` applies its default
(`smooth`) and `llm-guard.lua` pauses llama-swap exactly as a cast would. Kill only the mpv
you started.

```bash
SOCK=$XDG_RUNTIME_DIR/interp-bench.sock
env DISPLAY=:0 WAYLAND_DISPLAY=gamescope-0 GAMESCOPE_WAYLAND_DISPLAY=gamescope-0 ENABLE_GAMESCOPE_WSI=1 \
  mpv --player-operation-mode=cplayer --config-dir=$HOME/.config/jellyfin-mpv-shim \
      --input-ipc-server=$SOCK --fullscreen --start=0 --length=88 \
      ~/Videos/interp-test/A-1080p-sdr-h264.mkv &
# for `ultra`: once vf shows @tvinterp, press F4 once over IPC and check the vf user-data
#   echo '{"command":["keypress","F4"]}' | socat - UNIX-CONNECT:$SOCK
OUT_DIR=results ./measure-mpv.sh "$SOCK" base-A-smooth-1080p288 60
```

Do not start the standalone mpv paused. With `--pause`, the filter changes caused refresh
seeks, and `tv-toggles.lua`'s seek heal removed and re-appended `@tvinterp` in an endless loop.
This was observed with the shim config dir, which loads `tv-toggles.lua` twice (see
measurements.md).

## Ticket 02 — headless RIFE benchmark

Needs `vapoursynth-plugin-rife-ncnn-vulkan` (ticket 00). Run it only while nothing plays.
Hold the GPU with llm-guard for the whole run and always release it:

```bash
cd ~/build/interp-bench
~/.local/bin/llm-guard acquire bench && trap '~/.local/bin/llm-guard release bench' EXIT
systemctl is-active llama-swap            # must print inactive
python3 rife-bench.py --model 72 --size 1920x1080 --factor 2 --gpu-thread 2      # one row (JSON)
python3 rife-bench.py --matrix std --jsonl results/rife.jsonl > results/rife.md  # one subprocess per row
~/.local/bin/llm-guard status             # expect holders(0) after the trap runs
```

Matrices:

| Name | Rows |
|---|---|
| `min` | The four rows the ticket requires: models 65 and 72 at fhd, and at uhd with `uhd=True`, all at `gpu_thread=2`. |
| `std` | Adds models 23 and 70, 720p, 3840×1608, uhd without `uhd`, `gpu_thread` 1/3, and k = 3/6. |
| `followup` | v4.26 coverage plus re-runs of the rows that faulted in `std`. |
| `rel` | 16 short v4.26 fhd runs, alternating gpu_thread 1/2, for fault rate (use `--synth 96 --reinit 0`). |
| `full` | The whole cross product. |

Options:
- `--stop-file F` skips the remaining rows once F exists. The wrapper's watcher creates it when
  an mpv appears.
- `--fake` swaps RIFE for a CPU stand-in, to test the plumbing on a machine without the plugin.

How rows run and are checked:
- Each matrix row runs in a fresh process, so its init time is a cold start and its VRAM peak is
  its own.
- **Validity:** every row records `xid_lines`: kernel `NVRM: Xid` lines for its pid, read from
  `journalctl -k`, re-read after the child exits.
- Matrix rows also record `vk_errors`: lines matching `vk… failed` in the child's stderr.
- A row is `valid` only if both are zero. On r2d2 (driver 620.85), `gpu_thread` ≥ 2 hits Xid 13
  and then `VK_ERROR_DEVICE_LOST` about once every 40 s. After that the plugin returns frames
  quickly and wrongly, with no VapourSynth error, so **never trust a row with `valid: false`**
  (see measurements.md).

## Ticket 08 — TensorRT spike (vs-mlrt vstrt, API4 fork)

Packages (root installs are done by the coordinator; the lane only builds):

| Dir | What | Why local |
|---|---|---|
| AUR `tensorrt` 11.5.0.63-1 (unchanged, `r2d2:~/build/aur-review/tensorrt`) | TensorRT runtime, OSS parsers/plugins, `trtexec`, Python bindings | — |
| [`vstrt-api4/PKGBUILD`](vstrt-api4/PKGBUILD) | `vapoursynth-plugin-mlrt-trt-api4` 17.1: `libvstrt.so`, `vsmlrt-cuda/trtexec` symlink, upstream `vsmlrt.py` | No AUR package builds the API4 fork. The PKGBUILD header records every pin and why. |
| [`onnxconverter-common/PKGBUILD`](onnxconverter-common/PKGBUILD) | `python-onnxconverter-common` 1.16.0 from the PyPI wheel | The AUR source (github.com/microsoft/onnxconverter-common) returns 404. vsmlrt needs it for fp16 engines on TRT 11. |

The RIFE ONNX models are not packaged. They go to a user dir that the harness passes to vsmlrt
(`vsmlrt.models_path` override):

```bash
# r2d2, user-owned; sha256 of both archives checked against the GitHub release digest / AUR PKGBUILD
M=~/.local/share/omnideck-trt/models
7z x -o"$M/.." models.v15.16.7z models/rife/rife_v4.6.onnx    # v4.6 only ships in the 812 MiB pack
7z x -o"$M"    rife_v4.26.7z                                   # rife/ and rife_v2/ v4.26
```

Engines are built **offline**, never inside mpv, into `~/.cache/omnideck-trt/`. vsmlrt's RIFE
needs the frame to be a multiple of 32 (v4.6) or 64 (v4.26), so `trt-build.py` and
`rife-bench.py --engine trt` pad 1080 → 1088 and 2160 → 2176 and crop back after RIFE. An engine
depends on model, padded shape, fp16 and I/O format; `num_streams` and CUDA graphs are runtime
settings, so one engine serves every stream count.

```bash
cd ~/build/interp-bench
# guard + trap + mpv watcher + per-command Xid check (scratch wrapper, same rules as ticket 02)
./bench-trt.sh \
  'python3 trt-build.py --model 23 72 --size 1920x1080 1280x720 --jsonl results/trt-build.jsonl' \
  'python3 trt-build.py --model 23 --size 3840x2160 --uhd 1 --jsonl results/trt-build.jsonl' \
  'python3 trt-build.py --model 72 --size 3840x2160 --jsonl results/trt-build.jsonl' \
  'python3 rife-bench.py --engine trt --matrix trt --synth 480 --reinit 3 --jsonl results/rife-trt.jsonl --stop-file results/STOP > results/rife-trt.md'
```

Before the packages are installed, the same commands work from the build trees with
`--plugin <build>/libvstrt.so --vsmlrt <src>/vsmlrt-py/vsmlrt.py` (the patched copy) and
`LD_LIBRARY_PATH=<TensorRT-11.5.0.63/lib>`, plus `--trtexec` pointing at a two-line wrapper that
sets `LD_LIBRARY_PATH` itself with an absolute path: vsmlrt starts trtexec with a fresh
environment (no `HOME`, no `LD_LIBRARY_PATH`). This is fp32 only, because fp16 needs `python-onnx`
and `python-onnxconverter-common`.

In TRT mode, `--gpu-thread` is vstrt `num_streams`, `--uhd 1` is `scale=0.5` (v4.6 only), and
the default input is RGBH (`--rgbh 0` for RGBS). With RGBH the backend also sets
`output_format=1`, because vsmlrt rejects mixed fp16/fp32 I/O. A row is also invalid when `*.engine` files
appeared during it, because then it timed an engine build. Matrix runs stop after
`--max-faults` (default 2) rows with Xid or device errors; CUDA error text in the child's stderr
counts as a device error.

## Tickets 03–06 — host integration checks

`vpy-check.py` runs the host `tv-interpolate.vpy` headless the way mpv's vf_vapoursynth does
(injects `video_in` with mpv-style props, `container_fps`, `display_fps`, `user_data`) and checks
output format and fps, that every k-th frame equals the source, the props on synthesized frames,
and the status JSON. `--compare <old.vpy>` checks smooth/ultra output byte for byte.

```bash
V=~/.config/jellyfin-mpv-shim/tv-profiles/tv-interpolate.vpy
python3 vpy-check.py $V smooth-1080p288 --size 3840x2160 --compare $V.bak-20261216
OMNIDECK_RIFE_FORCE_MISSING=1 python3 vpy-check.py $V ai-1080p288          # no GPU needed
./bench-trt.sh "python3 vpy-check.py $V ai-1080p288 --size 1920x1080"      # GPU: guarded window
```

`tv-drive.py` runs one standalone mpv with the shim config dir through a scenario (`status`,
`measure` → `measure-mpv.sh`, `seek`, `pause`), using tv-toggles' script messages
(`tv-interp`, `tv-scale`, `tv-ai-engine`, `tv-ai-force`). It refuses to start when another mpv is
playing, a watcher kills its mpv if a cast starts, and it never reads `path`. Headless by default
(`--vo=null`); `--tv` puts it on the TV (approval D6) and `--shot` saves OSD screenshots.

```bash
python3 tv-drive.py --clip A-1080p-sdr-h264.mkv --label h-A-ai --interp ai --scenario seek
python3 tv-drive.py --tv --clip B-2160p-hdr10.mkv --label tv-B-ai --interp ai --scenario measure --secs 60 --length 85
python3 tv-drive.py --clip A-1080p-sdr-h264.mkv --label drill --interp ai --env TV_TOGGLES_VRAM_FREE_MIB=1000
```

`toggles-drill.py` (headless only) checks a toggles script's mode and seek logic on the real player
with the same busy check and watcher: `f4cycle` (F4 ×8 with the GPU path forced missing: selected vs
running mode), `fallback` (no RIFE re-init after a fallback + seeks), `seeks` (two quick seeks both
healed; a paused seek heals on unpause), and `ai` (repo only, GPU: a real RIFE run, then a seek, and
the status must be rewritten by the same mpv pid with the same engine/target). `seeks` counts heals
from the mpv log between `DRILL-MARK <name>` lines (mpv coalesces a remove+append into one `vf`
property change, so watching the property undercounts). CPU only, except `ai`.

`--flavor host` (default) drives the shim's `tv-toggles.lua` from its config dir; `--script <file>`
loads only that toggles script, for a baseline against an older copy. `--flavor repo` drives the
repo's `omnideck-toggles.lua` from a rendered profile dir (`--no-config`, includes its `mpv.conf`).
Render it into a scratch dir, never the shim's config dir:

```bash
python3 toggles-drill.py f4cycle --out results/
python3 toggles-drill.py seeks --script /tmp/old-tv-toggles.lua --out results/

XDG_CONFIG_HOME=~/build/interp-bench-07c cargo run --release -- mpvprofiles   # from src-tauri/
P=~/build/interp-bench-07c/omnideck/mpv-profiles
python3 toggles-drill.py f4cycle --flavor repo --profile-dir "$P" \
  --env OMNIDECK_RIFE_FORCE_MISSING=1 --env OMNIDECK_DISPLAY_FPS=287.927 --out results/
# ai touches the GPU: hold the guard yourself (see artifacts/.../data/ticket-07/round2/ai-drill.sh)
python3 toggles-drill.py ai --flavor repo --profile-dir "$P" --env OMNIDECK_DISPLAY_FPS=287.927 \
  --mpv-arg=--script-opts=omnideck-llm_guard=$HOME/.local/bin/llm-guard --out results/
```

Pass `OMNIDECK_DISPLAY_FPS` when the profiles were rendered on a machine without the TV's mode
(the display-fps hint is then 0 and a headless mpv reports no display-fps).

The repo's own toggles script has a mock-`mp` harness instead (`src-tauri/tests/lua/`, run by
`cargo test`).

## Offline pre-render (`prerender.sh` + `prerender.vpy`)

Interpolates a whole file ahead of time, so there is no real-time budget: RIFE v4.26 heavy at ×6
(23.976 → 143.86, an exact 2× repeat at 1080p288 and native at 4k144) with no drops.

```bash
# on r2d2, detached, GPU guard held for the whole run (KillMode=mixed so a stop still releases it)
systemd-run --user --collect -p KillMode=mixed \
  ~/build/prerender/prerender.sh <in.mkv> <out.mkv> [k=6] [model=4262]
# 4K: SCALE=1.0 is required for v4.7+ models (vsmlrt only rewrites scale 0.5 for older ones)
```

- mpv decodes and feeds frames to the script (`--o` encode mode), so no VapourSynth source plugin is
  needed. hevc_nvenc p7, CQ 16, 10 bit; audio and subtitles are stream-copied from the source.
- The source's colour tags are re-applied with `hevc_metadata` (mpv's encoder drops transfer and
  primaries). HDR10 mastering/CLL SEI and Dolby Vision are not carried.
- Scene cuts come from MVTools (`vapoursynth-plugin-mvtools`), with the live path's thresholds. An
  earlier luma-difference metric missed 30 of 43 cuts on three 4K films. `mv.Analyse` pulls frames
  while mpv is still initialising and gets black dummies, so the analysis clip starts with two blank
  frames that are dropped again. Very fast motion can still be taken for a cut (a held frame).
- Engines are built on first use (trtexec, under a minute) into `~/.cache/omnideck-trt/`.
