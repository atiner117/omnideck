#!/usr/bin/env bash
# OmniDeck interp-bench — sample a running mpv over its JSON IPC socket for a fixed window.
#
# Measurement protocol of artifacts/gpu-interpolation (spec §11): wait for playback to run
# (time-pos advancing), skip SKIP seconds, then sample once per second for <seconds>.
# In parallel: nvidia-smi (-lms 1000) and the mpv PID's utime+stime from /proc (no sysstat).
#
# Writes into $OUT_DIR (default: current dir):
#   <label>.csv       one row per second (IPC properties + per-second CPU cores + latest GPU line)
#   <label>.gpu.csv   raw nvidia-smi samples
#   <label>.summary   key=value summary (deltas, means, peaks, params, vo-passes JSON)
#
# Never reads mpv's `path` property: for Jellyfin streams it carries an API key.
# Use `media-title` to identify the file.
#
# Usage: measure-mpv.sh <ipc-socket|auto> <label> [seconds=60]
#   auto   = newest mpv process whose cmdline has --input-ipc-server (the shim passes
#            /tmp/mpv<random> on the command line, which overrides mpv.conf).
# Env: OUT_DIR=.  SKIP=10 (seconds after playback runs)  WAIT_TIMEOUT=120
# If mpv is idle (idle-active=true) it samples immediately (dry run; values may be null).
# Exit: 0 ok · 2 usage · 3 no socket/mpv · 4 playback never started
# Needs: bash, socat, jq, nvidia-smi (optional; GPU columns are empty without it).
set -uo pipefail

usage() { sed -n '2,22p' "$0" | sed 's/^# \{0,1\}//'; exit 2; }
[[ $# -ge 2 && $# -le 3 ]] || usage
SOCK_ARG=$1 LABEL=$2 SECONDS_WANTED=${3:-60}
[[ $SECONDS_WANTED =~ ^[0-9]+$ && $SECONDS_WANTED -ge 1 ]] || usage
[[ $LABEL =~ ^[A-Za-z0-9._-]+$ ]] || { echo "label must match [A-Za-z0-9._-]+" >&2; exit 2; }
OUT_DIR=${OUT_DIR:-.} SKIP=${SKIP:-10} WAIT_TIMEOUT=${WAIT_TIMEOUT:-120}
for dep in socat jq; do
    command -v "$dep" >/dev/null || { echo "missing dependency: $dep" >&2; exit 3; }
done
mkdir -p "$OUT_DIR"
CSV="$OUT_DIR/$LABEL.csv" GPU="$OUT_DIR/$LABEL.gpu.csv" SUM="$OUT_DIR/$LABEL.summary"
CLK=$(getconf CLK_TCK)

# --- socket discovery -------------------------------------------------------------------
ipc_of_pid() { # prints the --input-ipc-server value of a pid, if any
    local prev="" a
    while IFS= read -r -d '' a; do
        case $a in
            --input-ipc-server=*) printf '%s\n' "${a#*=}"; return 0 ;;
        esac
        [[ $prev == --input-ipc-server ]] && { printf '%s\n' "$a"; return 0; }
        prev=$a
    done < "/proc/$1/cmdline" 2>/dev/null
    return 1
}
start_time() { local s; s=$(<"/proc/$1/stat") || return 1; s=${s##*) }; set -- $s; echo "${20}"; }

if [[ $SOCK_ARG == auto ]]; then
    SOCK="" best=-1
    for p in $(pgrep -x mpv); do
        s=$(ipc_of_pid "$p") || continue
        st=$(start_time "$p") || continue
        (( st > best )) && { best=$st; SOCK=$s; }
    done
    [[ -n $SOCK ]] || { echo "auto: no mpv with --input-ipc-server found" >&2; exit 3; }
else
    SOCK=$SOCK_ARG
fi
[[ -S $SOCK ]] || { echo "not a socket: $SOCK" >&2; exit 3; }

# --- IPC --------------------------------------------------------------------------------
# query <prop>... -> one JSON object {prop: value|null}. One socat connection per call;
# events mpv broadcasts on the same connection are dropped (no request_id).
query() {
    jq -nc --args '$ARGS.positional | to_entries[] | {command: ["get_property", .value], request_id: .key}' "$@" \
        | socat -t 0.3 - "UNIX-CONNECT:$SOCK" 2>/dev/null \
        | jq -cs --args '
            [.[] | select(type == "object" and has("request_id"))] as $r
            | reduce ($ARGS.positional | to_entries[]) as $e ({};
                . + {($e.value): (first($r[] | select(.request_id == $e.key)
                                   | {v: (if .error == "success" then .data else null end)})
                                  // {v: null} | .v)})' "$@"
}

PROPS=(time-pos idle-active pause estimated-vf-fps frame-drop-count vo-delayed-frame-count
       mistimed-frame-count avsync display-fps container-fps
       video-params/w video-params/h video-params/pixelformat
       video-out-params/pixelformat video-out-params/gamma video-out-params/primaries
       video-target-params/gamma video-target-params/primaries hwdec-current vf)

MPV_PID=$(query pid | jq -r '.pid // empty')
[[ $MPV_PID =~ ^[0-9]+$ && -d /proc/$MPV_PID ]] || { echo "mpv at $SOCK did not answer (pid)" >&2; exit 3; }
cpu_ticks() { local s; s=$(<"/proc/$MPV_PID/stat") || { echo ""; return; }; s=${s##*) }; set -- $s; echo $(( ${12} + ${13} )); }

# --- wait for playback ------------------------------------------------------------------
idle=$(query idle-active | jq -r '."idle-active"')
if [[ $idle == true ]]; then
    echo "mpv $MPV_PID is idle: dry run, sampling immediately" >&2
    SKIP=0
else
    echo "waiting for playback on mpv $MPV_PID (time-pos advancing, timeout ${WAIT_TIMEOUT}s)" >&2
    deadline=$(( SECONDS + WAIT_TIMEOUT )) last=""
    while :; do
        now=$(query time-pos pause | jq -r 'if .pause == false and .["time-pos"] != null then .["time-pos"] else "" end')
        if [[ -n $now && -n $last ]] && awk -v a="$now" -v b="$last" 'BEGIN { exit !(a > b + 0.2) }'; then break; fi
        last=$now
        (( SECONDS < deadline )) || { echo "playback did not start within ${WAIT_TIMEOUT}s" >&2; exit 4; }
        sleep 0.5
    done
fi
(( SKIP > 0 )) && { echo "playing; skipping ${SKIP}s" >&2; sleep "$SKIP"; }

# --- sample -----------------------------------------------------------------------------
NVPID=""
GPU_FIELDS=memory.used,memory.free,utilization.gpu,power.draw
if command -v nvidia-smi >/dev/null; then
    nvidia-smi --query-gpu=timestamp,$GPU_FIELDS --format=csv,noheader,nounits -lms 1000 > "$GPU" 2>/dev/null &
    NVPID=$!
else
    : > "$GPU"
fi
trap '[[ -n $NVPID ]] && kill "$NVPID" 2>/dev/null' EXIT

COLS=(epoch elapsed "${PROPS[@]}" cpu_cores gpu_mem_used gpu_mem_free gpu_util gpu_power)
(IFS=,; echo "${COLS[*]}" | tr '/-' '__') > "$CSV"
t0=$(date +%s.%N) ticks0=$(cpu_ticks) prev_ticks=$ticks0 prev_t=$t0 media_title="" first=""
for (( i = 1; i <= SECONDS_WANTED; i++ )); do
    # 1 Hz, aligned to t0 so the IPC round-trip does not stretch the window
    sleep "$(awk -v t0="$t0" -v i="$i" -v n="$(date +%s.%N)" 'BEGIN { d = t0 + i - n; print (d > 0 ? d : 0) }')"
    now=$(date +%s.%N) ticks=$(cpu_ticks)
    [[ -n $ticks ]] || { echo "mpv $MPV_PID exited during the window (sample $i)" >&2; break; }
    cores=$(awk -v a="$ticks" -v b="$prev_ticks" -v t="$now" -v u="$prev_t" -v c="$CLK" 'BEGIN { printf "%.3f", (a - b) / c / (t - u) }')
    prev_ticks=$ticks prev_t=$now
    gline=$(tail -n 1 "$GPU" 2>/dev/null | cut -d, -f2- | tr -d ' ')
    json=$(query "${PROPS[@]}")
    [[ -n $first ]] || first=$json
    last_json=$json
    jq -r --arg e "$now" --arg el "$(awk -v a="$now" -v b="$t0" 'BEGIN { printf "%.2f", a - b }')" \
          --arg cores "$cores" --arg g "$gline" --args '
        . as $o
        | [$e, $el]
          + [$ARGS.positional[] | $o[.] | if type == "array" or type == "object" then (map(.label // .name) | join("+"))
                                          elif . == null then "" else tostring end]
          + [$cores] + (($g | split(",")) + ["", "", "", ""])[0:4]
        | @csv' "${PROPS[@]}" <<< "$json" >> "$CSV"
done
t1=$(date +%s.%N) ticks1=$(cpu_ticks)
[[ -n $ticks1 ]] || ticks1=$prev_ticks
[[ -n $NVPID ]] && { kill "$NVPID" 2>/dev/null; wait "$NVPID" 2>/dev/null; NVPID=""; }

# --- summary ----------------------------------------------------------------------------
final=$(query media-title vo-passes vf)
apps=""
command -v nvidia-smi >/dev/null && apps=$(nvidia-smi --query-compute-apps=pid,used_memory --format=csv,noheader,nounits 2>/dev/null | tr -d ' ' | paste -sd ';')
rows=$(( $(wc -l < "$CSV") - 1 ))
{
    echo "label=$LABEL"
    echo "date=$(date -Is)"
    echo "host=$(hostname)"
    echo "mpv_pid=$MPV_PID"
    echo "socket=$SOCK"
    echo "samples=$rows"
    echo "window_s=$(awk -v a="$t1" -v b="$t0" 'BEGIN { printf "%.1f", a - b }')"
    echo "media_title=$(jq -r '."media-title" // ""' <<< "$final")"
    if (( rows > 0 )); then
        jq -r '"vf=" + ((.vf // []) | map((.label // "") + ":" + .name + (if .params then ":" + (.params | to_entries | map(.key + "=" + (.value|tostring)) | join(":")) else "" end)) | join(","))' <<< "$final"
        jq -r --argjson f "$first" '
            def d(k): if (.[k] != null and $f[k] != null) then (.[k] - $f[k]) else null end;
            "d_frame_drops=\(d("frame-drop-count"))",
            "d_vo_delayed=\(d("vo-delayed-frame-count"))",
            "d_mistimed=\(d("mistimed-frame-count"))",
            "src=\(."video-params/w")x\(."video-params/h") \(."video-params/pixelformat")",
            "out_params=\(."video-out-params/pixelformat") \(."video-out-params/gamma") \(."video-out-params/primaries")",
            "target_params=\(."video-target-params/gamma") \(."video-target-params/primaries")",
            "hwdec_current=\(."hwdec-current")",
            "display_fps=\(."display-fps")",
            "container_fps=\(."container-fps")"' <<< "$last_json"
        # first->last sample delta / elapsed between them
        awk -F, 'NR == 1 { for (i = 1; i <= NF; i++) c[$i] = i; next }
            { gsub(/"/, "") }
            NR == 2 { e0 = $c["elapsed"]; d0 = $c["frame_drop_count"] }
            { e1 = $c["elapsed"]; d1 = $c["frame_drop_count"]
              v = $c["estimated_vf_fps"]; if (v != "") { s += v; n++; if (min == "" || v + 0 < min) min = v + 0 }
              k = $c["cpu_cores"]; if (k != "") { ks += k; kn++ } }
            END {
              printf "drops_per_s=%s\n", (e1 > e0 && d0 != "" && d1 != "") ? sprintf("%.3f", (d1 - d0) / (e1 - e0)) : "null"
              printf "est_vf_fps_mean=%s\n", n ? sprintf("%.3f", s / n) : "null"
              printf "est_vf_fps_min=%s\n", n ? sprintf("%.3f", min) : "null"
              printf "cpu_cores_mean_samples=%s\n", kn ? sprintf("%.3f", ks / kn) : "null"
            }' "$CSV"
        if [[ -n $ticks0 ]]; then
            awk -v a="$ticks1" -v b="$ticks0" -v t="$t1" -v u="$t0" -v c="$CLK" 'BEGIN { printf "cpu_cores_mean=%.3f\n", (a - b) / c / (t - u) }'
        fi
    fi
    awk -F, '{ for (i = 2; i <= 5; i++) gsub(/ /, "", $i)
               if ($2 != "") { n++; if ($2 + 0 > mu) mu = $2 + 0; if (mf == "" || $3 + 0 < mf) mf = $3 + 0; u += $4; p += $5 } }
        END { if (n) printf "gpu_samples=%d\nvram_used_peak_mib=%d\nvram_free_min_mib=%d\ngpu_util_mean=%.1f\ngpu_power_mean_w=%.1f\n", n, mu, mf, u / n, p / n
              else print "gpu_samples=0" }' "$GPU"
    echo "gpu_compute_apps=$apps"
    echo "vo_passes=$(jq -c '."vo-passes"' <<< "$final")"
} > "$SUM"
cat "$SUM" | grep -v '^vo_passes='
echo "wrote $CSV $GPU $SUM" >&2
