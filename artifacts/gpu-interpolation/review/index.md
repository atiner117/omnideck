---
title: "Review: GPU frame interpolation (ticket 07 repo change, r2d2 host deployment, data, harness)"
kind: review
status: done
created: 2026-12-16
updated: 2026-12-16
thread: t3-headless:feat-gpu-interpolation-f21223535160dc5d (Claude review lane, first pass)
---

# Review: GPU frame interpolation

Scope: the uncommitted worktree diff on `feat/gpu-interpolation` (base `232d403`):
`src-tauri/profiles/{input.conf,omnideck-toggles.lua,interpolate-rife.vpy}`,
`src-tauri/src/{media_profiles.rs,cli.rs}`; the host copies in `host-snapshot/` against
`host-snapshot/orig/`; `measurements.md` and the index.md addenda against `data/`; and
`packaging/interp-bench/` (obvious bugs only). Nothing on r2d2 was touched.

**What I ran (local, read-only):**
- `cargo test --release media_profiles`: 8/8 pass, including the 3 new tests.
- `cargo clippy --release --all-targets -- -D warnings`: clean.
- `luac -p` (Lua 5.5) and `luajit -bl` on the toggles script: both parse. `ast.parse` on the
  rendered `.vpy`: parses.
- **A mock-`mp` Lua harness** (scratch, `/tmp/omni-review/`, not committed). It loads the
  rendered `omnideck-toggles.lua` and drives keys, events, timers and the status file. It
  reproduced findings 1, 2 and 3 below.
- The `.vpy` `clean_ks`/`pick_k` functions, run in plain Python for common display rates
  (finding 13).

mpv is not installed on this host (xena), so nothing here ran under real mpv.

## Findings (most severe first)

### 1. BLOCKER: after `ai` degrades, F4 can never reach `ultra` or `off` again
`src-tauri/profiles/omnideck-toggles.lua:327` (`report_status`, mvtools branch),
`:381` (preflight skip), `:415` (`ai_fault`), `:435` (`step_down`), `:507` (`cycle_interp`).

Every degrade path sets `interp = SMOOTH` (index 2). The next F4 runs `interp % 4 + 1` = 3 =
`ai`, which degrades to SMOOTH again. The cycle becomes smooth → ai(→smooth) → ai(→smooth) → …
Only F1 gets out, and F1 also resets stretch, denoise and upscale.

- **Who hits it:** every host without the optional RIFE/TRT plugins, which is most OmniDeck
  users. They lose `ultra`, a regression against `main`, where F4 cycled off → smooth →
  ultra → off. It also hits every 24p film on a 60, 75 or 165 Hz panel (`no-clean-target` →
  mvtools; see finding 13), and every "GPU busy" preflight.
- **Reproduced:** with the mock, six F4 presses with a `mvtools` status gave
  basic → rife → rife → rife → rife → rife. The OSD alternated
  "AI (GPU RIFE; checking...)" / "AI interp unavailable (no-clean-target) -> smooth (CPU)".
- **Same bug on the host:** `host-snapshot/tv-toggles.lua:241, 268, 297, 318` with the F4 bind
  at `:436`. There it needs a degrade, for example GPU busy because llama-swap was started
  manually.
- **Tests:** `toggles_offer_ai_and_degrade` cannot catch this; it only greps strings.
- **Fix:** keep the user's selected mode separate from the effective one. For example, keep
  `interp = AI` and add `ai_degraded = true`, so that `cycle_interp` advances from the
  selection (AI → ultra). Or let `cycle_interp` step past `AI` when the current SMOOTH came
  from a fallback.

### 2. SHOULD-FIX (high): the "latched smooth" fallback is not enforced, and the RIFE script stays in the chain
`omnideck-toggles.lua:325-329`, `:352-364` (status is only polled after an append),
`:603-607` (`file-loaded` only rebuilds in `ai`).

On an mvtools status the Lua sets `interp = SMOOTH` and releases llm-guard. It never replaces
the filter: `@omniinterp` is still `interpolate-rife.vpy` (confirmed in the mock). mpv
re-creates that script on every seek and carries the chain into the next file. Each
re-creation re-runs the whole GPU ladder.

- **Failure scenario:** on a 60 Hz panel, a 23.976 film gives `no-clean-target`, then mvtools,
  and the Lua latches smooth. The next playlist item is 29.97p, which has a clean ×2. The
  still-loaded `interpolate-rife.vpy` now starts TRT/ncnn, but the Lua believes it is in
  smooth:
  - `ai_gpu_active()` is false, so there is no watchdog and no Xid poll;
  - the llm-guard was released, so llama-swap can restart and take VRAM under a running
    RIFE;
  - F9 shows "CPU".
- **Same within one file:** a transient `trt-init-failed`/`ncnn-init-failed` that cleared
  re-engages the GPU on the next seek.
- **Stale status:** in `ai` the Lua never re-reads the status after a seek, so `cur.status`
  can describe an engine that is no longer running. The watchdog then uses the wrong `T`.
- **Fix:**
  - On the mvtools/passthrough fallback, call `rebuild_vf` so the real
    `interpolate-basic.vpy` is installed. Or pass a CPU-only token that the `.vpy` honours.
  - In `ai`, re-poll the status file on every `playback-restart`.

### 3. SHOULD-FIX: the seek-heal suppression window swallows real user seeks (regression for smooth/ultra)
`omnideck-toggles.lua:134` (`mark_self`, 1.5 s), `:138` (`remove`), `:338` (append), `:578`.

Every vf change, including the heal's own re-append and the `remove` inside the seek handler,
opens a 1.5 s window in which **all** seeks are ignored.

- **Failure scenario:** skip forward twice about 1 s apart, which is normal when tapping
  right on a pad. Seek 1 heals at about +0.5 s. Seek 2 lands inside the window and is never
  healed. That is the original "audio drifts after skipping on ultra" couch bug, now back for
  rapid skips.
- **Reproduced:** in the mock, seek #2 issued 1.0 s after the heal produced 0 vf operations.
- **Host:** `tv-toggles.lua:84, 464` has the same window. It also drops paused seeks entirely
  (`or mp.get_property_bool('pause')`), so "pause, scrub, resume" in smooth/ultra never heals
  on the host. The repo version defers those to unpause, which is better.
- **Fix:** only refresh seeks need suppressing. Mark one expected refresh seek per vf command
  (a flag consumed by the next `seek` within about 0.3 s), or ignore a seek only when
  `time-pos` did not move. Do not blanket-ignore for 1.5 s.

### 4. SHOULD-FIX: blocking subprocesses with no timeout on the script thread that also does fault recovery
`omnideck-toggles.lua:194` (`nvidia-smi` via `run`, called from `preflight` and from F9 at
`:560`) and `:200` (`llm-guard acquire`).

`mp.command_native` subprocess blocks this script until the child exits, and it has no
timeout. The same thread runs the `log-message` → `ai_fault` handler, the watchdog and the key
bindings.

- **Failure scenario:** after an NVIDIA Xid (79 especially) `nvidia-smi` can hang for tens of
  seconds or more. That is exactly when the user presses F9 to see what happened. The fault
  handler then cannot run until it returns.
- `llm-guard acquire` waits on a flock and a `systemctl stop` with the same exposure.
- **Fix:** wrap these calls in `timeout 2` (coreutils). For F9, use `command_native_async`
  with a cached last value.

### 5. SHOULD-FIX: llm-guard is discovered by name on `PATH` in a public, generic template
`omnideck-toggles.lua:115-120`, used at `:197-208`.

Spec §8 and the ticket say "no llm-guard (host-specific)". The walkthrough records that the
coordinator brief superseded this, but §8 is not marked superseded.

- **Why it matters:** OmniDeck is a public GPL app. Any executable named `llm-guard` on a
  user's `PATH` (or in `~/.local/bin`) gets run synchronously with `acquire omnideck-mpv`
  whenever they select `ai`. On r2d2 that stops llama-swap and comfyui via `sudo -n
  systemctl stop`, which an OmniDeck user may not expect from a playback key.
- **Fix:** make it opt-in only: honour `OMNIDECK_LLM_GUARD` (or a config key), and do no
  `PATH`/`~/.local/bin` discovery. Mark spec §8 superseded inline.

### 6. SHOULD-FIX: the tests pin text, not behaviour, and the repo template was never executed
`src-tauri/src/media_profiles.rs:415-469`; ticket 07 "Acceptance".

**What the tests do:** both new tests are substring checks on source text. Examples:
`lua.contains("interp == AI then return end")`, and
`rife.contains(r#"engines = [forced] if forced in ("trt", "ncnn") else ["trt", "ncnn"]"#)`.
They break on any reformatting, and they pass with findings 1–3 present.

**Why that matters here:** the repo `.vpy` and Lua deliberately diverge from the host code that
was measured:
- in the `.vpy`: float-hz `clean_ks` with 1 % tolerance, the `d<W>x<H>` token,
  `globals().get("user_data")`, and `no-clean-target` → CPU smooth;
- in the Lua: the paused-heal deferral, the user-data retry, and the shader path lookup.

There is no `data/ticket-07/`. The ticket's own acceptance step (render the profile dir on
r2d2 and run `vpy-check.py` on `interpolate-rife.vpy` for TRT, ncnn and mvtools) has not been
done.

**Fix:**
- Run the acceptance step.
- Add a pure-Python test of `clean_ks`/`pick_k`. They are extractable and need no VapourSynth.
- Add a Lua harness test: a mock `mp` like the one used here, plus `luac -p`.

### 7. SHOULD-FIX (PLAUSIBLE): the preflight on `file-loaded` sizes the wrong class
`omnideck-toggles.lua:176-178`, `:603-605`.

`classes()` falls back to 1920×1080 when `video-params/w` is unset. mpv sets `video-params` only
after the first decoded frame, which comes after `file-loaded`.

- **Failure scenario:** in `ai`, the next file is a 4K source on a 4K display. The preflight
  checks the fhd TRT need (4 GiB) instead of uhd (11 GiB). It also uses the wrong `rung`
  key.
- **Mitigation already present:** the `.vpy` catches init failures, and a runtime OOM goes
  through `ai_fault`. The result is wasted init plus a wrong OSD reason, not a hang.
- **Fix:** size from `track-list` `demux-w/h` (available at `file-loaded`), or run the
  preflight on the first `playback-restart`.

### 8. NIT (PLAUSIBLE): the user-data retry probably trips the error handler
`omnideck-toggles.lua:342-345`. On an mpv without `vf_vapoursynth` `user-data`, the failed
first append logs an option error. If its prefix is `vf`, the asynchronous `log-message`
handler sees an error while `interp == AI` and calls `ai_fault`, which demotes `ai` to smooth.
Fix: set `ignore_vf_errors_until` around the retry.

### 9. NIT (PLAUSIBLE): the GPU-fault substrings are broad at warn level
`omnideck-toggles.lua:613-615`. `"CUDA"`, `"cuda"` and `"TensorRT"` in any warn-level
`vapoursynth`-prefixed line trigger `ai_fault`. vstrt forwards TensorRT logger warnings to the
VS log (for example the CUDA lazy-loading hint, or an engine/device mismatch notice). The host
runs did not trip it, but a TRT or CUDA update could. Fix: match on error level, or use
specific fault strings.

### 10. NIT: the CLI probe
- **Crash cached as "no":** `media_profiles.rs:153-156` caches any non-zero exit as a
  definitive "no plugins", including death by signal. A segfault during plugin autoload is the
  TRT crash class this work hit. Fix: cache only `status.code() == Some(_)`.
- **TRT "yes" without engines:** "trt (vsmlrt) plugin: yes" says nothing about pre-built
  engines, and without them the `.vpy` always falls back to ncnn. Report the engine count in
  `TRT_ENGINE_DIR`.
- **Placement (not a bug):** the ticket asked for `probe`; the lines are in `doctor`
  (`cli.rs:264-267`), which is where "mpv VapourSynth" lives. Fine; update the ticket text.

### 11. NIT: engine directory mismatch between the template and the build tool
`interpolate-rife.vpy:103-106` honours `XDG_CACHE_HOME`. `packaging/interp-bench/rife-bench.py:40-41`
(and so `trt-build.py`) hard-code `~/.cache/omnideck-trt`. On a host with `XDG_CACHE_HOME` set,
built engines are never found, and `ai` silently runs ncnn with `trt-engine-missing`.

### 12. NIT: passthrough is not identity when `d` is set
`interpolate-rife.vpy:412-419` downscales (Spline36, CPU) before `ai()` decides. A ≥ 59 fps 4K
source on a 1080p display in `ai` gets a CPU resize on every frame while reporting
"passthrough". mpv's GPU dscale would do this for free. Fix: decide passthrough before the
downscale.

### 13. INFO: on the repo's reference panels, `ai` is effectively never GPU
These are the `.vpy` `clean_ks`/`pick_k` results, run in plain Python:

| Source / panel | Result |
|---|---|
| 23.976 at 60 / 59.94 / 75 / **165** Hz | no clean k, so CPU smooth |
| 30 at 144 Hz | no clean k |
| 23.976 at 120 Hz | k = 5 on TRT; ncnn has no feasible target |
| 23.976 at 144 Hz | TRT k = 3, ncnn k = 2 |
| 23.976 at 287.9 Hz | TRT k = 4, ncnn k = 2 |

This is consistent with the policy. However, the tier the tests use (`tier_165`, the
14700K/3070 at 1440p@165) never gets GPU RIFE, which makes finding 1 hit by default there.
Say so in the input.conf reference text.

### 14. NIT: 10-bit/HDR edge cases (PLAUSIBLE, couch item)
The colour path is sound:
- originals are the untouched `src`;
- synthesized frames go back to `src.format.id` with a per-frame matrix, range and chroma
  location;
- there is no transfer conversion, and `_MP_IMAGE` is copied;
- the host data shows `yuv420p10 pq bt.2020` in both the out and target params.

Residual risks:
- Unknown matrices silently become 709/601: ICtCp (14, Dolby Vision profile 5) and YCgCo.
- If the RIFE backends clamp to [0, 1], limited-range super-whites in synthesized frames only
  could shimmer against the originals.

This is covered by the open "HDR highlight eyeball" couch item; no code change requested.

### 15. NIT: shared status file on r2d2
The host script and the OmniDeck template both write `$XDG_RUNTIME_DIR/omnideck-interp-status.json`.
The pid filter prevents mis-reads. With two players at once, one can miss its status for the
8 s poll; its `cur.status` stays nil, so its watchdog and Xid poll are off. Use a per-pid file
name.

### 16. NIT: host `.vpy` `-f` accepts integers only
`host-snapshot/tv-interpolate.vpy:54` (`[tf]\d+`). `tv-ai-force 95.9` sends `-f95.9`, which
raises `ValueError`, which fails the filter, which triggers `ai_fault`. This only affects
drills.

## Host deployment (priority 2)
- **Double load: fixed.** `mpv.conf` dropped `scripts-append=…/tv-toggles.lua`. The script
  header documents loading through the `scripts/` symlink. The ticket-04 drill shows one
  instance (`tv_toggles`) where there used to be two. The live `scripts/` symlink is not in
  the snapshot, so I could not verify it.
- **Paused re-add loop: fixed.** The seek handler returns while paused or inside the
  self-change window (`tv-toggles.lua:464`), and every vf change calls `mark_self`. The TV
  test shows 4 refresh seeks ignored and 0 vf changes in the last 3 s. The side effects of
  that fix are findings 3 (window and paused seeks never heal) and 1 (the F4 trap, also on
  the host).
- **smooth/ultra unchanged:** the md5 of the first 24 frames equals the `.bak` script's for
  8/8 combinations (measurements, ticket 03), and the restructured `mvtools()` path matches
  the original logic line for line.
- **Snapshot provenance:** `host-snapshot/orig/mpv.conf` has the same mtime (08:57:25) as the
  current `mpv.conf`. The other `orig/` files are from 08:09. So that "original" was
  re-copied after the change and is not a pre-change snapshot. Its content is consistent with
  the claimed one-line change, but re-take it from `mpv.conf.bak-20261216` if exact history
  matters.

## Data consistency (priority 3)
I spot-checked against `data/`; everything below matches:
- **CAP constants:** ncnn sd 66.06 / fhd 34.28 (`rife-g1-23-*.json`); TRT sd 316.14 and uhd
  37.91 (`rife-trt.jsonl`); TRT fhd 146.27 (`trt-soak.json`).
- **VRAM needs:** the Δs are 658, 766, 1451, 2835 and 9497 MiB. Adding 1 GiB and rounding up
  gives exactly `NEED_MIB_SPEC`.
- **Ticket-06 table:** every row (drops, est-vf-fps, cores, VRAM peak/free, mpv VRAM, util,
  W, out/target params) matches the `.summary` files.
- **Ticket-01 baseline:** 4.87 / 3.23 / 6.04 cores and 0.034 drops/s match.
- **Seek re-init:** 0.264 s fhd (ncnn) matches.

Two clarity nits:
- The TRT CAP (soak at 99.6 % util and 415 W) was measured under the **420 W** cap that
  llm-guard sets. With no guard (generic hosts, or the guard missing), r2d2 sits at 300 W, so
  the effective CAP is lower. The 0.7 headroom and the watchdog cover this; the constants'
  comment should say it.
- index.md §0 (TL;DR: "ncnn primary, TRT not in phase 1"), §8 ("no llm-guard") and §10 are
  superseded only by later addenda. Mark them superseded in place, per the artifacts
  convention.

## Harness (priority 4)
No blocking bugs. Notes:
- finding 11 (the engine directory);
- `measure-mpv.sh` `d_frame_drops` goes negative when the filter re-inits mid-window. It is
  footnoted in measurements; clamping it or reporting a reset would be clearer;
- `vstrt-api4/PKGBUILD` uses `SKIP` only for the pinned git commit, which is acceptable.

## Quality bars and repo rules
- **ts-rs:** no `#[ts(export)]` type changed, so no bindings change is needed.
- **No new crates:** `cargo deny`/`cargo audit` are not needed.
- **Gamepad/input thread:** untouched. `interp_plugins()` is reached only from `report()` and
  `doctor` (checked by grep; not from `auto_include` or the play path).
- **Reduced motion:** not applicable; there is no UI animation change.
- **Security:** no secrets anywhere. The status JSON carries pid and options only, and the
  harness avoids mpv's `path`. Finding 5 is the only security-adjacent item.

## Verdict
**HOLD: the F4 cycle trap (finding 1) is a regression for every user without the optional GPU
plugins, and the degraded "smooth" keeps the RIFE script live (finding 2).** Changes required:
fix 1–3, then run the ticket-07 acceptance on r2d2. 4–7 should land in this PR or be ticketed
explicitly.

## Re-review (round 2) — 2026-12-16

Claude review lane (Opus 5.5), second pass after the fix round in
`tickets/07-repo-gpu-profile/fixup-review/index.md`. I checked every finding against the code and
did not rely on the fix notes. Scope: the working-tree diff plus the untracked `src-tauri/` files,
`host-snapshot/` against `host-snapshot/orig/`, and `data/ticket-07/` and `data/ticket-04b/`
against `measurements.md`. Nothing was edited and nothing on r2d2 was touched.

**What I ran (local, read-only):**
- `cargo clippy --release --all-targets -- -D warnings`: clean.
- `cargo test --release`: 172 passed, 0 failed, 1 ignored. `toggles_behaviour_harness` and
  `rife_target_policy` both ran; neither was skipped.
- `tests/lua/toggles_harness.lua` against the rendered script under LuaJIT 2.1, Lua 5.4.9 and
  Lua 5.5.1: 53/53 on each.
- **Mutation check of the harness** (scratch copies in `/tmp/rr2`). I reverted one fix at a time
  and counted the failing checks:

  | Reverted fix | Failing checks |
  |---|---|
  | F4 cycles from `eff` | 9 |
  | `fall_back` without `rebuild_vf` | 10 |
  | refresh test always false | 17 |
  | blanket 1.5 s window | 2 |
  | 50 s position tolerance | 2 |
  | no re-poll on `playback-restart` | 2 |
  | no per-file retry | 4 |
  | no heal on unpause | 1 |
  | no option-error window | 2 |
  | `PATH` lookup for llm-guard | 1 |
  | no `demux-w/h` | 2 |
  | **no "strictly newer" status gate** | **0** |
  | **no pid filter in `read_status`** | **0** |
  | **no status-file removal on shutdown** | **0** |

- Scratch harness scenarios for the suspected regressions (X1–X5, below).

mpv is still not installed on xena.

### Per-finding verdicts

| # | Repo template | Host `tv-toggles.lua` | Evidence |
|---|---|---|---|
| 1 F4 trap | **fixed**: `interp` is the selection, `eff` the running mode, and `cycle_interp` (`:586-588`) steps from `interp` | **fixed** (`:500`) | Harness scenarios 1, 6, 7, 8 and 9; mutation gives 9 failures; real-mpv host drill `drill-f4cycle.json` |
| 2 RIFE stays in the chain / stale status | **fixed**: every fallback goes through `fall_back` → `rebuild_vf` (`:377-384`); status is re-read after each restart in ai (`:680-683`), with a "strictly newer" gate (`:421`) | **fixed** (`:246-255`, `:538-541`) | Harness scenarios 3 and 4; mutation gives 10 failures; `drill-fallback.json` (0 ai statuses after the fallback) |
| 3 seek window swallows seeks | **fixed**: a seek is ignored only if it lands within 0.5 s of the marked position and within 1.5 s (`:160-165`); paused seeks heal on unpause (`:697-701`) | **fixed**; paused seeks no longer dropped (`:551-555`) | Harness scenarios 10 and 11; `drill-seeks.json` (2 heals) against `drill-seeks-baseline.json` (1 heal, 0 on unpause) |
| 4 blocking subprocesses | **fixed**: `timeout -k 1 2` / `-k 1 15` (`:174-180`); F9 is async (`:650-664`). Preflight still blocks for up to about 3 s, or about 16 s with the guard, by design. | **fixed** (`:151-156`, `:441-454`) | Harness scenario 14; drill logs show `timeout` on every call |
| 5 llm-guard on `PATH` | **fixed**: opt-in only through the env var or script-opts, and it must be a file (`:134-142`) | kept, intended | Harness scenario 14; mutation gives 1 failure |
| 6 tests pin text | **partially fixed** | — | A behaviour harness, a python3 target-policy test and the ticket-07 `.vpy` acceptance now exist. Gaps: (a) the harness **SKIPS in CI**, because ubuntu-latest has no Lua; (b) the **repo Lua has never run under a real mpv**, because `toggles-drill.py` drives only `user-data/tv-toggles` / `tv-interp`, i.e. the host script. See N2. |
| 7 size class at file-loaded | **fixed**: the selected track's `demux-w/h` comes first (`:217-226`) | not changed (accepted) | Harness scenario 13; mutation gives 2 failures |
| 8 user-data retry fault | **fixed** (`:439-443`, `:735`) | n/a | Harness scenario 12 |
| 9 broad GPU strings | **fixed** (`:720-722`) | **not fixed** (`tv-toggles.lua:565-566` still matches `CUDA`, `cuda`, `TensorRT` and `Xid`) | — |
| 10 CLI probe | **fixed**: a signal exit is not cached, and the line reports the engine count (`media_profiles.rs` `probe_answer`, `interp_plugins_lines`) | — | Unit tests |
| 11 engine dir | **fixed** (`rife-bench.py:40-45`, which `trt-build.py` uses too) | — | — |
| 12 passthrough not identity | **fixed**: `ai()` returns `orig` (`interpolate-rife.vpy:337-345, 398-404`) | — | `vpy-check-repo.log` row `ai-d2560x1440`: 3840×2160 untouched |
| 13 info | **fixed** (input.conf, Lua header `:34`) | — | — |
| 14 HDR edges | not changed (couch item) | — | — |
| 15 shared status file | **fixed** (per-pid name on both sides, removed on shutdown) | host keeps the shared name and is the only writer | Stale-file note in N4 |
| 16 host `-f` integer | — | not changed (drills only) | — |

**Spec hygiene from round 1:**
- §0, §8 and §10 of `index.md` now carry inline "Superseded" notes.
- `host-snapshot/orig/mpv.conf` was re-taken. Its mtime is now Dec 15 20:09, and its diff against
  the current file is exactly the one `scripts-append` line, so the provenance nit is resolved.

### New findings (most severe first)

#### N1. SHOULD-FIX: CPU fallback ignores source size, so 4K sources get full-resolution CPU MVTools
**Where:**
- `omnideck-toggles.lua:467-472` (preflight skip → `INTERP[SMOOTH].file`)
- `:498-503` (`ai_fault`) and `:516` (`step_down`), which both reach `fall_back(SMOOTH, …)` →
  `append_interp` → `interpolate-basic.vpy`

**Why it is wrong:** `interpolate-basic.vpy` has no size guard and no display-bound downscale. The
RIFE script's own ladder is "CPU smooth for 1088p and below, on the display-bounded clip;
passthrough above" (`interpolate-rife.vpy:395-404`, `:418-427`). The Lua fallbacks bypass that
policy.

**Failure scenario:** a 4K HDR film on a 4K or 1440p panel with ai selected. Any of these sends it
to CPU smooth:
- the preflight finds the GPU busy;
- TRT uhd faults;
- the watchdog trips at k=2.

MVTools BlockFPS then runs at 3840×2160 on the CPU, up to the display rate. In smooth there is no
watchdog, so the result is sustained drops for the rest of the file. With the per-file retry it
repeats on every 4K episode.

**Verified:** scratch harness X1 (4K source, 1000 MiB free) and X2 (4K, `CUDA error` in the log)
both end with `active=smooth chain=interpolate-basic`.

**Scope:** round 1 already had this on the preflight-skip path. The fallback-chain swap extends it
to the fault and watchdog paths.

**Fix:** in `fall_back` and the preflight skip, choose `OFF` when the display-bounded class is
`qhd`/`uhd`. That mirrors the `.vpy`, so `classes()` already has the answer. Better still, also
pass the `d<W>x<H>` token to `basic.vpy` so CPU smooth runs on the bounded clip, as it does inside
the RIFE script.

#### N2. SHOULD-FIX: no real-player run of the repo Lua, and its harness is skipped in CI
**Where:** `media_profiles.rs:454-497` (`interpreter()` → `SKIPPED`), `.github/workflows/ci.yml:20-30`
(no Lua on the apt line), and `packaging/interp-bench/toggles-drill.py` (drives only
`tv-toggles`).

**What is missing:** every real-mpv drill in `data/ticket-04b/` exercised the *host* script. These
repo-only paths have only ever run against the mock:
- the per-pid `STATUS_FILE` agreement between `mp.get_property_number("pid")` and the `.vpy`'s
  `os.getpid()`;
- `script-opts` parsing;
- the `vf append` return value on a rejected `user-data`;
- `track-list` `demux-w/h`;
- the `/proc/self/status` uid fallback.

**Why it matters:** CLAUDE.md makes CI the definition of done. In CI the harness prints `SKIPPED`
and passes, so a regression of findings 1–3 would merge green.

**Fix:**
- Add `lua5.4` (or `luajit`) to the CI apt line and set `OMNIDECK_REQUIRE_SCRIPT_TESTS=1` there.
- Parametrise `toggles-drill.py` for the repo names (`user-data/omnideck-toggles`,
  `omnideck-interp`) and run `f4cycle`/`fallback`/`seeks` once on r2d2 against the rendered
  profile dir.

#### N3. NIT: harness blind spots
The mutation check above found three guards that no scenario covers:
- the "strictly newer" status gate (`:421`);
- the `st.pid ~= mypid` filter (`:192`);
- the shutdown `os.remove` (`:713`).

Removing any of them still passes 53/53. These guards keep a stale or foreign status file from
being applied.

**Fix:** add one scenario per guard. For example:
- a pre-existing status with an old `time` and the same `options`;
- a status with another pid;
- `fire("shutdown")` and assert the file is removed. This needs `os.remove` mocked.

#### N4. NIT: per-pid status files survive crashes; embedded libmpv shares a pid
`omnideck-toggles.lua:711-714` removes the file only on a clean `shutdown`. An mpv that dies
(the TRT segfault class this work hit) leaves `omnideck-interp-status-<pid>.json` in
`$XDG_RUNTIME_DIR`.

This is harmless in practice:
- the directory is a tmpfs, cleared at logout;
- on pid reuse, the `t >= epoch - 1` check rejects the old file.

Separately, with libmpv embedded (jellyfin-mpv-shim embeds it), several mpv handles in one process
share a pid. One handle's shutdown then deletes the file of a concurrent one.

**Fix (optional):** at script start, sweep status files whose pid is not alive. For the libmpv
case, add the mpv client name to the file name.

#### N5. NIT: opt-in llm-guard churns per file when every file falls back
Two pieces combine:
- the per-file retry (`:706-710`) always runs the preflight;
- `guard_acquire` (`:249-254`) runs before the `.vpy` can say "no clean target".

**Failure scenario:** ai selected, 24p on a 60 Hz panel. Every file runs `acquire`, which blocks the
script thread for up to about 16 s at `file-loaded` and stops the guarded services. The status then
reports mvtools, `fall_back` runs `release`, and the services restart.

**Verified:** scratch X3 gives 4 acquires and 4 releases over 4 files.

Also, `guard_held` is set even when `acquire` exits non-zero or times out, because only a nil
result is checked (`:252`).

This affects opt-in users only.

**Fix:** mirror `clean_ks` in the Lua and skip the guard when no clean multiple exists, or keep the
guard while ai stays selected. Treat `r.status ~= 0` as not held.

#### N6. NIT: host-side leftovers
- `host-snapshot/input.conf:7` still says a fault "drops to smooth until F4 is pressed again".
  Now the next file retries ai and F4 moves on to ultra.
- Finding 9 is not ported (`tv-toggles.lua:565-566`). With the new chain swap, a false positive
  now costs the rest of the file on CPU smooth, the same consequence as before.
- The snapshot has no copy of the round-1 host script (`.bak-20261216b`). From the artifacts alone,
  the round-1 → round-2 host change can be reviewed only as `orig/` → current. Snapshot it next to
  `orig/` if that history matters.

#### N7. NIT: unbounded async helpers
`show_status` (`:655`) runs `nvidia-smi` without `timeout` when coreutils `timeout` is absent.
`poll_xid` (`:525-527`) runs `journalctl` unbounded every 4 s. Both are async, so nothing blocks,
but a wedged driver accumulates hung children. Wrap both in `timeout` when it is available.

The interpreter list at `media_profiles.rs:484` omits `lua5.3` (trivial).

### Regressions checked and not found
- **Selected vs running / F4:** traced every `set_eff` site:
  - `set_interp` (`:574-584`), `reset_all`, `fall_back`, the preflight skip, `file-loaded` and the
    non-ai filter-error branch.
  - The error branch also resets `interp` to off, which is intended: a non-ai filter failure
    restores native video.

  No path leaves `interp` on a fallback mode. F9 and `publish()` show both modes.
- **Fallback chain swap / per-file retry:**
  - `fall_back` cancels pending heals and the status poll (the poll self-kills on `eff ~= AI`), and
    opens a 1 s error-ignore window.
  - Passthrough removes the entry.
  - The next `file-loaded` re-enters ai, with `steps_this_file` reset.
- **Position-based suppression:**
  - mpv's refresh seek targets the current time, so the position test holds. The mock's refresh
    seek lands on the same position, and the host drill confirms it on a real player: 2 heals for
    2 seeks, 0 vf events idle.
  - A paused refresh seek can no longer loop: at worst it sets `heal_on_unpause`, which costs one
    extra heal on unpause.
  - A preflight that blocks the script thread does not break the test either: `append_interp_entry`
    re-marks after the block, so the queued refresh seeks still match.
  - The one thing still ignored is a real seek of < 0.5 s within 1.5 s of a vf change (scratch X5).
    That is harmless.
- **Status re-poll:** the `.vpy` writes the status at script init, which precedes
  `playback-restart`. So the "skip if a poll is running" branch (`:681`) still sees the newest
  status on rapid seeks.
- **Mock fidelity:** the harness is good enough for what it claims, as the mutation results show.
  What it does not model:
  - asynchronous event delivery;
  - real init latency (playback-restart is always +0.2 s);
  - subprocess failures or timeouts;
  - JSON and the file name: `io.open`/`parse_json` are stubbed, so `.vpy`-side naming is covered
    only by code reading and by `vpy-check` finding the per-pid file;
  - GPU paths beyond status strings: watchdog step-down at k > 2, the Xid poll and F5 admission are
    unexercised.

  Its passes are meaningful for findings 1–3, 5, 7 and 8, and say nothing about real-mpv timing
  (hence N2).

### Data (round 2)
- **`data/ticket-07/vpy-check-repo.log`:** all ten rows of the "Ticket 07 acceptance" table match:
  - engine and class;
  - k → target;
  - in and out format, including 3840×2160 P10 → 1920×1080 P10 with `_Matrix` 9;
  - `kth_frames_identical`;
  - headless fps 196 / 190 / 383 / 196 / 62 / 63 / 359 / 277 / 367 / 67;
  - reasons and hint.

  The run also shows 0 Xid lines and the guard window 10:03:05–10:03:35 at 420 W.
- **"Each row's status `pid` equals the checker's pid":** not printed in the log, but implied.
  `vpy-check.py:108-115` uses a fresh tempdir, and the repo `.vpy` writes only the per-pid name, so
  a status could only be found under the checker's own pid.
- **`data/ticket-04b/`:** f4cycle, fallback, seeks and seeks-baseline JSON and logs match the drill
  table:
  - selected ai → ultra → off → smooth ×2;
  - 3 smooth heals after the fallback, with the last status `quality=smooth`;
  - 2 quick heals and 1 heal on unpause, against a baseline of 1 and 0.
- **Not in the data:** the "llm-guard `holders(0)`, LLM pair active afterwards" claim has no backing
  file. Every drill is CPU-only (GPU forced missing), so the round-2 ai re-poll and the watchdog
  paths have not run on the real player since ticket 06.

### Verdict (round 2)
**Ship as a draft PR. PASS with nits for the draft; changes required before it leaves draft.**
Findings 1–3 (the round-1 HOLD) are fixed in both the repo template and the host script. They are
verified by the harness, by mutation and by the real-player host drills. No blocker remains.
Before marking ready:
- fix N1 (4K → CPU MVTools fallback);
- close N2 (Lua in CI with `OMNIDECK_REQUIRE_SCRIPT_TESTS=1`, plus one real-mpv drill of the repo
  Lua).

N3–N7 can be ticketed.
