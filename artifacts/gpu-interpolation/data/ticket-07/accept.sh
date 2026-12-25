#!/usr/bin/env bash
# ticket-07 acceptance: the repo's rendered interpolate-rife.vpy through vpy-check.py (TRT, ncnn, mvtools, passthrough)
set -u
cd ~/build/interp-bench-07b
if pgrep -x mpv >/dev/null; then echo "mpv running: abort"; exit 3; fi
start=$(date +%s)
echo "=== start $(date -Iseconds)"
~/.local/bin/llm-guard acquire bench
trap '~/.local/bin/llm-guard release bench; echo "=== released $(date -Iseconds)"' EXIT
nvidia-smi --query-gpu=memory.used,memory.free,power.limit --format=csv,noheader
mkdir -p empty-engines
V=interpolate-rife.vpy
SUM='import json,sys; d=json.load(sys.stdin); s=d.get("status") or {}; print(json.dumps({k:d.get(k) for k in ("user_data","in","out","out_fps","same_format","script_init_s","kth_frames_identical","synth_differs","synth_props","out_fps_achieved")})); print("STATUS", json.dumps({k:s.get(k) for k in ("pid","options","engine","cls","k","target","synth_rate","reason","hint","shape","scale","gpu_thread","src","init_s")}))'
run() {
  echo "--- $(date -Iseconds) $*"
  env "$@" 2>&1 | grep -v "^\[" | python3 -c "$SUM"
  echo "rc=${PIPESTATUS[0]} xid_lines_since_start=$(journalctl -k -q --no-pager --since @$start -g 'NVRM: Xid' 2>/dev/null | wc -l)"
}
run python3 vpy-check.py $V ai-d1920x1080 --size 1920x1080
run python3 vpy-check.py $V ai-d1920x1080 --size 3840x2160
run python3 vpy-check.py $V ai-d1920x1080 --size 1280x720
run python3 vpy-check.py $V "" --size 1920x1080
run python3 vpy-check.py $V ai-d1920x1080-encnn --size 1920x1080 --frames 240
run OMNIDECK_TRT_ENGINE_DIR=$PWD/empty-engines python3 vpy-check.py $V ai-d1920x1080 --size 1920x1080 --frames 240
run OMNIDECK_RIFE_FORCE_MISSING=1 python3 vpy-check.py $V ai-d1920x1080 --size 1920x1080 --frames 240
run python3 vpy-check.py $V ai-d1920x1080 --size 1920x1080 --display-fps 60 --frames 240
run python3 vpy-check.py $V ai-d2560x1440 --size 3840x2160 --display-fps 60 --frames 120
run python3 vpy-check.py $V ai-d3840x2160 --size 3840x2160 --display-fps 143.963 --frames 120
echo "=== end $(date -Iseconds)"
