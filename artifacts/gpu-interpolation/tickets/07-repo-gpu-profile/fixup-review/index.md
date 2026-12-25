---
title: "07 fixup — review findings (repo template + r2d2 host 04b)"
kind: ticket
status: done
created: 2026-12-16
updated: 2026-12-16 (round 2)
thread: t3-headless:feat-gpu-interpolation-f21223535160dc5d (Claude implementation lane, review fixes)
---

## Goal
Clear the HOLD in [`../../../review/index.md`](../../../review/index.md): findings 1–3 (blocker +
should-fix) on both deliverables, 4–7 in this change, and the cheap nits. Round 2 (below): the
re-review's N1 and N2, plus the cheap nits N3, N5, N6 and N7.

## Scope
Repo: `src-tauri/profiles/{omnideck-toggles.lua,interpolate-rife.vpy,input.conf}`,
`src-tauri/src/media_profiles.rs`, new `src-tauri/tests/lua/toggles_harness.lua`,
`packaging/interp-bench/{vpy-check.py,rife-bench.py}`, new `packaging/interp-bench/toggles-drill.py`.
Host (r2d2): `~/.config/jellyfin-mpv-shim/tv-profiles/tv-toggles.lua` only (backups
`tv-toggles.lua.bak-20261216b`, `tv-interpolate.vpy.bak-20261216b`; the `.bak-20261216` pre-project
originals are kept). `cli.rs` needed no change (the lines come from `interp_plugins_lines()`).

## Per finding

| # | Repo | Host |
|---|---|---|
| 1 F4 trap | fixed: `interp` = selected, `eff` = running; F4 cycles from `interp` | fixed the same way (`eff`) |
| 2 fallback keeps RIFE / stale status | fixed: every fallback goes through `fall_back()` → `rebuild_vf` with the CPU `interpolate-basic.vpy` (mvtools status, preflight skip, fault, watchdog) or no entry (passthrough); status re-polled after each `playback-restart` in ai, only strictly newer statuses count; next file retries ai | fixed: `fall_back()` swaps to `smooth-<mode>` or removes the entry; re-poll after seeks; `file-loaded` resets `eff = interp` (retry per file) |
| 3 seek suppression | fixed: ignore a seek only if it lands within 0.5 s of the position at our last vf change, within 1.5 s; paused seeks heal on unpause (already deferred) | fixed the same; paused seeks now heal on unpause (were dropped) |
| 4 blocking calls | fixed: `timeout -k 1 2 nvidia-smi`, `timeout -k 1 15 <guard> acquire`; skipped when `timeout` is missing; F9 async with cached VRAM | fixed: same timeouts; the status OSD (shown after every key) is async with cached VRAM |
| 5 llm-guard discovery | fixed: opt-in only (`OMNIDECK_LLM_GUARD` or `script-opts=omnideck-llm_guard=<path>`), must be a file; no PATH/`~/.local/bin` lookup | kept (intended on Andrew's host) |
| 6 substring tests | fixed: `toggles_behaviour_harness` (Lua harness, 14 scenarios / 53 checks), `rife_target_policy` (python3 runs the real `clean_ks`/`pick_k` with the file's CAP/HEADROOM), probe/engine-count unit tests; a few load-bearing pins kept (`rife_template_keeps_measured_guards`) | drills on the real player (below) |
| 7 size class at file-loaded | fixed: selected video track's `demux-w/h` from `track-list` first, then `video-params`, then 1920×1080 | not changed (host sizes from the TV mode; same `video-params` source, lower risk: the host .vpy re-decides) |
| 8 user-data retry fault | fixed: non-`vapoursynth` errors ignored for 1 s after a rejected append | n/a (host mpv has `user-data`) |
| 9 broad GPU strings | fixed: fault strings only (`CUDA error`, `CUDA_ERROR`, `cudaError`, `illegal memory access`, `NVRM: Xid`, …), no bare `CUDA`/`TensorRT` | **not changed** (out of the host brief; same risk, cheap to port) |
| 10 CLI probe | fixed: only a normal exit is cached (signal death = not cached); TRT line shows the pre-built engine count and dir | — |
| 11 engine dir | fixed: `rife-bench.py` (and so `trt-build.py`) honour `OMNIDECK_TRT_ENGINE_DIR` > `XDG_CACHE_HOME` and `XDG_DATA_HOME` | — |
| 12 passthrough not identity | fixed: passthrough returns the untouched (pre-downscale) clip | — |
| 13 info | input.conf and the Lua header say 24p on 60/75/165 Hz runs CPU smooth | — |
| 15 shared status file | fixed: `omnideck-interp-status-<mpv pid>.json`, removed on shutdown; `vpy-check.py` reads either name | host keeps the shared name (now the only writer) |
| 14, 16 | not changed (couch item; drill-only `-f` integer parse on the host) | — |

## Acceptance (run, all pass)
- `cargo clippy --release --all-targets -- -D warnings`: clean. `cargo test --release`: 172 passed,
  0 failed, 1 ignored (pre-existing). No `#[ts(export)]` type changed (no bindings run needed).
- Lua harness under luajit, lua5.4 and lua5.5: 53/53. Against the pre-fix script: 29 failures
  (the harness catches findings 1–5, 7, 8).
- r2d2 `vpy-check.py` on the rendered repo `.vpy`: measurements.md → "Ticket 07 acceptance";
  [`data/ticket-07/`](../../../data/ticket-07/).
- r2d2 headless drills (`toggles-drill.py`): F4 cycle with `OMNIDECK_RIFE_FORCE_MISSING=1`,
  no RIFE after a fallback + seeks, two quick seeks both healed, paused seek healed on unpause;
  baseline on the pre-fix script fails the seek drill. [`data/ticket-04b/`](../../../data/ticket-04b/).

## Walkthrough

**Review order (riskiest first).**
1. `omnideck-toggles.lua` `fall_back` / `apply_status` / `start_status_poll`: the only places the
   running mode changes away from ai. A wrong branch here either loops or leaves RIFE in the chain.
2. The seek handlers and `is_refresh_seek`: a too-loose test would bring back the paused loop of
   ticket 01; too strict and seeks go unhealed. The harness has both scenarios.
3. `append_interp_entry`'s user-data retry and the `ignore_option_errors_until` window.
4. Host `tv-toggles.lua`: same structure, mapped onto the host's `smooth-<mode>` user-data.

**Decisions not obvious from the diff.**
- **ai retry per file.** A fallback is final for the current file (no flapping mid-film), but a
  selected ai is retried on `file-loaded`: VRAM may have freed, the next file may be 720p or 30p.
  If every file falls back, the cost is one preflight + one script init per file.
- **Passthrough removes the entry** instead of leaving an identity RIFE script in the chain: the
  script would re-run its whole ladder on every seek for nothing, and could engage the GPU on a
  transient change. F9 shows `ai -> off (fallback)` and the reason.
- **Refresh-seek test by position**, not by counting: mpv may coalesce or split the refresh
  seeks of a multi-command rebuild, but they all target the pre-change position. A real seek of
  < 0.5 s inside the 1.5 s window is the one thing still ignored (harmless).
- **Fallback rebuilds the whole chain** (`rebuild_vf`), including denoise, rather than swapping
  only the interp slot: one extra denoise re-init, but a fault inside the denoise filter is also
  recovered.
- **`publish()`** now has `interp` (selected) and `active` (running); test tooling should read
  `active` for what runs.

**Gotchas.**
- CI now installs `lua5.4` and sets `OMNIDECK_REQUIRE_SCRIPT_TESTS=1` for `cargo test` (round 2),
  so a missing interpreter fails the job instead of printing `SKIPPED`. Locally, without Lua, the
  harness still skips unless you set the variable.
- The new host script takes effect for the next mpv the shim creates; the running shim process
  was not restarted (it was idle).
- The test clips are 120 s long: drills start at 5 s.

**Verify.** `cd src-tauri && cargo test --release media_profiles -- --nocapture` (shows the
harness output), then on r2d2 `python3 toggles-drill.py {f4cycle,fallback,seeks}` from
`packaging/interp-bench/` (copied to a scratch dir) and `bash data/ticket-07/accept.sh` (GPU:
only when nothing plays; it holds `llm-guard acquire bench` and releases on exit).

## Round 2 (re-review N1–N7)

| # | Status | Repo | Host |
|---|---|---|---|
| N1 CPU fallback ignores size | **fixed** | `cpu_fallback()`: a source above 1920×1088 (selected track's `demux-w/h`) falls back to `OFF` (no entry) instead of `interpolate-basic.vpy`, on every path: the preflight skip, `ai_fault`, watchdog `step_down` and the mvtools status. F9 reads `ai -> off (… 3840x2160 source: native video)`. A downscale token was not an option: `interpolate-basic.vpy` honours none, so CPU smooth always runs at full source size. The cut is by **source**, not by the display-bounded class, so a 4K source on a 1080p panel also goes to off (the RIFE ladder would run CPU smooth on the bounded clip there). | **no gap**: `smooth-<mode>` in `tv-interpolate.vpy` downscales to the mode bound first and halves 4K targets above 60, the same path as the default smooth. Not changed. |
| N2a Lua in CI | **fixed** | `.github/workflows/ci.yml`: `lua5.4` on the existing apt line of the build job; `OMNIDECK_REQUIRE_SCRIPT_TESTS: "1"` as `env` on the "Rust tests" step. `lua5.3` added to the interpreter list. | — |
| N2b real-mpv run of the repo Lua | **done** | `toggles-drill.py --flavor repo` drives `user-data/omnideck-toggles` from a rendered profile dir (`~/build/interp-bench-07c/`, not the shim's). On r2d2: f4cycle (FORCE_MISSING), fallback + seeks, seeks, and one real ai (TRT) run with a re-poll after a seek inside a guard window. All pass. [`data/ticket-07/round2/`](../../../data/ticket-07/round2/) | — |
| N3 harness blind spots | **fixed** | 3 scenarios: a stale status with the same options and an older `time` (the slow init is modelled by `init_delay`) must not apply; a status with a foreign pid is ignored; `shutdown` removes the file (`os.remove` mocked). Each guard's mutant now fails one check. | — |
| N4 crash leftovers / libmpv pid | **not fixed** (optional) | see Left for Andrew | — |
| N5 guard churn | **fixed** | `gpu_target_possible()` mirrors `clean_ks` (container-fps × k within the display cap, dividing the display rate to 1 %), and the preflight only acquires when a judder-free target exists. A non-zero or timed-out `acquire` is not held, and a detached `release` cleans up a partial acquire. 24p @ 60 Hz over 4 files: 0 acquires, 0 releases (was 4/4). | — |
| N6 host leftovers | **done** | — | `input.conf` F4 comment refreshed (backup `input.conf.bak-20261216c`). Finding 9 ported: `GPU_FAULT` has only fault strings (backup `tv-toggles.lua.bak-20261216c` = the round-1 script). Snapshots: [`host-snapshot/round1/`](../../../host-snapshot/round1/) holds the round-1 script (from `.bak-20261216c`, md5 ba96f492…). The brief said `.bak-20261216b`, but that file is the **pre**-round-1 deployment (md5 4a979b0d…), so it is in [`host-snapshot/round0/`](../../../host-snapshot/round0/). The top-level `tv-toggles.lua` and `input.conf` are the live round-2 files. |
| N7 unbounded helpers | **fixed** | `poll_xid` runs `timeout -k 1 5 journalctl …` and is skipped without `timeout`. The F9 VRAM refresh needs both `nvidia-smi` and `timeout`. | Xid poll wrapped the same way (nvidia-smi was already bounded in round 1). |

**Round-2 acceptance (run, all pass).**
- Lua harness: 69/69 under luajit, lua5.4 and lua5.5. Against the round-1 script: 8 failures
  (N1 ×4, N5 ×2, N7 ×2). Mutants: no strictly-newer gate → 1 fail; no pid filter → 1; no
  shutdown removal → 1; no N1 size check → 4; no N5 target check → 1.
- `cargo clippy --release --all-targets -- -D warnings` clean, and
  `OMNIDECK_REQUIRE_SCRIPT_TESTS=1 cargo test --release` passed. Output is in measurements.md →
  "Review fixes round 2".
- r2d2 drills: measurements.md → "Review fixes round 2". The guard was released after the GPU run,
  and `systemctl is-active llama-swap comfyui` showed active/active
  ([`guard-after-release.txt`](../../../data/ticket-07/round2/guard-after-release.txt)).

**Round-2 decisions.**
- **Off, not a smaller CPU smooth, above 1080p.** Teaching `interpolate-basic.vpy` a `d<W>x<H>`
  token would change the selected-smooth behaviour too, which is outside this fix. Off is the
  only safe fallback the existing CPU script allows. Selecting smooth with F4 on a 4K source
  still runs it at full size; that is the user's explicit choice and is unchanged.
- **Guard only with a judder-free target.** This follows the `.vpy`'s own `clean_ks`: the same
  divisor test, cap and 1 % tolerance, with the display rate in the same order (env > display-fps >
  baked hint > 60). If the Lua and the `.vpy` disagree, the cost is one unneeded guard cycle, or
  one RIFE run without the guard as on round 1. It never changes which engine runs.

## Left for Andrew
- Couch: the feel of the fallback OSD sequence (`ai -> smooth`) on a real cast, and that F9's VRAM
  line appears after the async refresh (≤ 2 s).
- N4 (optional in the re-review, not done): sweep dead-pid status files at script start, and add
  the mpv client name to the file name for embedded libmpv.
- The first CI run with the new `lua5.4` line: the workflow YAML was not validated locally (no
  YAML parser here); the edit is two lines in an existing step.
