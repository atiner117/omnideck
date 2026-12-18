#!/usr/bin/env bash
# ticket-07 round 2: real ai (GPU) run of the REPO toggles script + rife .vpy, in a guard window.
set -u
cd ~/build/interp-bench-07c
P=$HOME/build/interp-bench-07c/omnideck/mpv-profiles
G=$HOME/.local/bin/llm-guard
if pgrep -x mpv >/dev/null; then echo "mpv running: abort"; exit 3; fi
start=$(date +%s)
echo "=== start $(date -Iseconds)"
"$G" acquire bench
after() {
  sleep 2   # the script's detached `release omnideck-mpv` at mpv exit
  "$G" release omnideck-mpv >/dev/null 2>&1   # idempotent safety net
  "$G" release bench
  sleep 3
  { echo "=== after release $(date -Iseconds)"; "$G" status; echo "--- systemctl is-active llama-swap comfyui"
    systemctl is-active llama-swap comfyui; nvidia-smi --query-gpu=memory.used,power.limit --format=csv,noheader
    echo "xid_lines_since_start=$(journalctl -k -q --no-pager --since @$start -g 'NVRM: Xid' 2>/dev/null | wc -l)"
  } > results/guard-after-release.txt 2>&1
  echo "=== released $(date -Iseconds)"
}
trap after EXIT
nvidia-smi --query-gpu=memory.used,memory.free,power.limit --format=csv,noheader
python3 toggles-drill.py ai --flavor repo --profile-dir "$P" --env OMNIDECK_DISPLAY_FPS=287.927 \
  --mpv-arg=--script-opts=omnideck-llm_guard=$G --out results > results/drill-ai-repo.json
echo "drill rc=$?"
grep -E "omnideck_toggles\] Starting subprocess|llm-guard" results/drill-ai-repo.mpv.log | sed "s#$HOME#~#g" | cut -c1-200
