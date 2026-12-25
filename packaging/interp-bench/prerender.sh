#!/usr/bin/env bash
# OmniDeck interp-bench: pre-render a file with RIFE (TensorRT) at k x its frame rate, offline.
#
#   prerender.sh <input> <output.mkv> [k=6] [model=4262]
#
# Pipeline: mpv decodes (nvdec-copy) -> prerender.vpy (RIFE on TensorRT, scene-change aware)
# -> mpv's encoder (hevc_nvenc, 10 bit, constant quality) -> ffmpeg remux with the source's audio
# and subtitles stream-copied. HDR10 colour tags and mastering metadata ride on the frames.
#
# Holds the GPU through llm-guard (stops llama-swap/ComfyUI) for the whole run, released by a
# trap. Refuses to start while another mpv is playing. Engines are pre-built outside mpv first.
# Env: CQ=16 (nvenc constant quality; lower = bigger/better)  SCALE (flow scale override)
#      STREAMS=2  GUARD=~/.local/bin/llm-guard  LENGTH (seconds, for tests)
set -euo pipefail
in=$1 out=$2 k=${3:-6} model=${4:-4262}
here=$(cd "$(dirname "$0")" && pwd)
guard=${GUARD:-$HOME/.local/bin/llm-guard}
cq=${CQ:-16}
tmp="${out%.mkv}.video.mkv"
log="${out%.mkv}.log"

running=$(pgrep -cx mpv || true)
if (( running )); then
    idles=0
    for s in /tmp/mpv*; do
        [[ -S $s ]] || continue
        idle=$(printf '{"command":["get_property","idle-active"]}\n' | timeout 2 socat - "$s" 2>/dev/null | jq -r .data 2>/dev/null || true)
        [[ $idle == false ]] && { echo "an mpv is playing; not starting" >&2; exit 3; }
        [[ $idle == true ]] && idles=$((idles + 1))
    done
    # An mpv we cannot ask (OmniDeck starts its player without a socket) counts as playing.
    (( running > idles )) && { echo "an mpv without a reachable socket is running; not starting" >&2; exit 3; }
fi

held=0 step=
cleanup() { if (( held )); then held=0; "$guard" release prerender >/dev/null 2>&1 || true; fi; }
# bash runs a trap only once the foreground command ends, which for a render is longer than systemd
# waits before SIGKILL. So the long steps run in the background and are waited for, which a signal
# interrupts at once.
await() { step=$!; wait "$step"; step=; }
stop() {
    trap '' INT TERM
    if [[ -n $step ]]; then { pkill -TERM -P "$step"; kill "$step"; wait "$step"; } 2>/dev/null || true; fi
    exit 143
}
trap cleanup EXIT
trap stop INT TERM
if [[ -x $guard ]]; then "$guard" acquire prerender && held=1; fi

export PRERENDER_K=$k PRERENDER_MODEL=$model PRERENDER_STREAMS=${STREAMS:-2}
[[ -n ${SCALE:-} ]] && export PRERENDER_SCALE=$SCALE
# mpv finds VapourSynth through this. Arch sets it in /etc/profile.d, which systemd-run does not read.
if [[ -z ${VSSCRIPT_PATH:-} ]] && vsscript=$(vapoursynth get-vsscript 2>/dev/null); then
    export VSSCRIPT_PATH=$vsscript
fi

# Source geometry for the engine pre-build (same padding rule as prerender.vpy).
IFS=x read -r w h < <(ffprobe -v error -select_streams v:0 -show_entries stream=width,height -of csv=p=0:s=x "$in")
echo "== $(date -Is) build engine: model $model ${w}x${h} k=$k" | tee "$log"
(python3 - "$w" "$h" 2>&1 <<'PY' | tee -a "$log"
import os, shutil, sys, time
import vapoursynth as vs, vsmlrt
core = vs.core
if not hasattr(core, "mv"):
    sys.exit("prerender.vpy needs MVTools for scene cuts: install vapoursynth-plugin-mvtools")
w, h = int(sys.argv[1]), int(sys.argv[2])
scale = float(os.environ.get("PRERENDER_SCALE") or (0.5 if w > 2560 else 1.0))
mult = int(64 / scale)
pw, ph = w + (-w % mult), h + (-h % mult)
cache = os.environ.get("XDG_CACHE_HOME") or os.path.expanduser("~/.cache")
data = os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share")
engines = os.environ.get("OMNIDECK_TRT_ENGINE_DIR") or os.path.join(cache, "omnideck-trt")
os.makedirs(engines, exist_ok=True)
vsmlrt.models_path = os.path.join(data, "omnideck-trt", "models")
if shutil.which("trtexec"):
    vsmlrt.trtexec_path = shutil.which("trtexec")
clip = core.std.BlankClip(format=vs.RGBH, width=pw, height=ph, length=4, color=[0.25, 0.5, 0.75])
backend = vsmlrt.Backend.TRT(fp16=True, num_streams=int(os.environ["PRERENDER_STREAMS"]),
                             output_format=1, use_cuda_graph=True, static_shape=True,
                             engine_folder=engines, device_id=0)
t = time.monotonic()
node = vsmlrt.RIFE(clip, multi=2, scale=scale,
                   model=vsmlrt.RIFEModel(int(os.environ["PRERENDER_MODEL"])), backend=backend)
node.get_frame(1)
print(f"engine ready {pw}x{ph} scale {scale} in {time.monotonic() - t:.1f} s")
PY
) & await

echo "== $(date -Is) render -> $tmp (cq $cq)" | tee -a "$log"
t0=$(date +%s)
(mpv --no-config --really-quiet --msg-level=vapoursynth=info,encode=info \
    --hwdec=nvdec-copy --no-audio --no-sub ${LENGTH:+--length=$LENGTH} \
    --vf="vapoursynth=file=$here/prerender.vpy:buffered-frames=12:concurrent-frames=8" \
    --o="$tmp" --of=matroska --ovc=hevc_nvenc \
    --ovcopts="preset=p7,tune=hq,rc=vbr,cq=$cq,b=0,multipass=fullres,spatial-aq=1,temporal-aq=1,rc-lookahead=32" \
    "$in" 2>&1 | tee -a "$log") & await
t1=$(date +%s)
frames=$(ffprobe -v error -select_streams v:0 -count_packets -show_entries stream=nb_read_packets -of csv=p=0 "$tmp")
echo "render: $frames frames in $((t1 - t0)) s = $(awk -v f="$frames" -v s=$((t1 - t0)) 'BEGIN{printf "%.1f", f/(s>0?s:1)}') fps out" | tee -a "$log"

echo "== $(date -Is) remux audio/subs" | tee -a "$log"
# mpv's encoder keeps the matrix but drops transfer/primaries, so an HDR10 render would play as
# SDR. Copy the source's VUI colour tags onto the HEVC stream (bitstream filter, no re-encode).
# Mastering-display/CLL SEI is not carried over (players fall back to 1000-nit defaults).
eval "$(ffprobe -v error -select_streams v:0 -show_entries \
    stream=color_primaries,color_transfer,color_space -of default=nw=1 "$in" </dev/null |
    sed -nE 's/^color_primaries=([a-z0-9-]+)$/prim=\1/p; s/^color_transfer=([a-z0-9-]+)$/trc=\1/p; s/^color_space=([a-z0-9-]+)$/mtx=\1/p')"
declare -A P=([bt709]=1 [bt2020]=9 [smpte170m]=6 [bt470bg]=5) \
           T=([bt709]=1 [smpte2084]=16 [arib-std-b67]=18 [smpte170m]=6) \
           M=([bt709]=1 [bt2020nc]=9 [smpte170m]=6 [bt470bg]=5)
bsf=()
tags=""
[[ -n ${P[$prim]:-} ]] && tags+=":colour_primaries=${P[$prim]}"
[[ -n ${T[$trc]:-} ]] && tags+=":transfer_characteristics=${T[$trc]}"
[[ -n ${M[$mtx]:-} ]] && tags+=":matrix_coefficients=${M[$mtx]}"
[[ -n $tags ]] && bsf=(-bsf:v "hevc_metadata=${tags#:}")
(exec ffmpeg -nostdin -v error -y -i "$tmp" ${LENGTH:+-t $LENGTH} -i "$in" -map 0:v:0 -map '1:a?' -map '1:s?' \
    -c copy "${bsf[@]}" "$out") & await
rm -f "$tmp"
ffprobe -v error -select_streams v:0 -show_entries stream=codec_name,profile,width,height,pix_fmt,avg_frame_rate,r_frame_rate,color_range,color_space,color_transfer,color_primaries:stream_side_data -of default=nw=1 "$out" | tee -a "$log"
ffprobe -v error -select_streams v:0 -read_intervals '%+#1' -show_frames -show_entries frame=side_data_list -of default=nw=1 "$out" | grep -iE 'side_data_type|max_luminance|min_luminance|max_content|max_average' | tee -a "$log" || true
ls -l "$out" | tee -a "$log"
