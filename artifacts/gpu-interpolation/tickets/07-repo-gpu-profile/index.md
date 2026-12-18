---
title: "07 — Repo: interpolate-rife.vpy template, toggles ai mode + error handler, tests, CLI probe"
kind: ticket
status: in-progress
created: 2026-12-15
updated: 2026-12-16
thread: t3-headless:feat-gpu-interpolation-f21223535160dc5d (Claude planning lane)
---

## Goal
OmniDeck's generated mpv profile set (media direct-play) gets the same GPU path as the r2d2
host, with runtime capability detection and fallback. The change stays small, is pinned by unit
tests and is CI-green.

## Depends on
02 (CAP constants, model, `gpu_thread`). 03/04 proven on the host: port the logic, do not
re-invent it.

## Governing spec
§8, plus §5/§6/§9/§10 for behaviour.

## In scope (worktree branch `feat/gpu-interpolation`)
1. **`src-tauri/profiles/interpolate-rife.vpy` (new):**
   - Header `# omnideck-generated v1 — GPU motion interpolation (RIFE ncnn/Vulkan) …`,
     `# Delete this first line…`, `# {{TIER_INFO}}`. The existing render test requires tier
     info in every template.
   - Display-rate resolution identical to `interpolate-basic.vpy` (env `OMNIDECK_DISPLAY_FPS` >
     `display_fps` > `float("{{DISPLAY_FPS_HINT}}")`).
   - Port the ticket-03 `ai` branch (class, CAP, target policy with nominal cap = `hz if hz <= 144
     else hz/2`, SC detection, colour handling, synthesized-only conversion, status JSON).
     Fallback is the basic BlockFPS path inline.
   - `OMNIDECK_RIFE_CAPACITY` and `OMNIDECK_RIFE_FORCE_MISSING` env hooks.
2. **`src-tauri/profiles/omnideck-toggles.lua`:**
   - `INTERP` gains `{ name = "ai", file = VPY .. "/interpolate-rife.vpy" }`. Order per D3.
     Default: off → smooth → ai → ultra → off until D3.
   - Port the host error handler (`mp.enable_messages('error')` + `log-message` on prefixes
     `vapoursynth`/`vf`/`lavfi`, ai → smooth once, else everything off).
   - VRAM preflight only when `nvidia-smi` exists (`mp.utils.subprocess` with
     `playback_only=false`). No llm-guard (host-specific).
   - Watchdog per §6.
   - F9 reads `$XDG_RUNTIME_DIR/omnideck-interp-status.json`.
   - `script-message omnideck-interp <mode>`.
   - Keep the existing seek self-heal semantics unless ticket 04 measured a reason to skip it
     for `ai`; mirror that decision.
3. **`src-tauri/profiles/input.conf`:** update the F4/F5/F9 reference text.
4. **`src-tauri/src/media_profiles.rs`:**
   - Add `("interpolate-rife.vpy", include_str!("../profiles/interpolate-rife.vpy"))` to
     `TEMPLATES`.
   - Update the module doc comment (policy v2: GPU RIFE when the plugin is present).
   - Add `pub fn rife_available() -> bool`: cached exactly like `vapoursynth_available`
     (definitive results cached, transient spawn failures not cached, 5 s
     `crate::proc::output_with_timeout`). It runs `python3 -c "import vapoursynth as vs;
     print(hasattr(vs.core, 'rife'))"`.
   - **Only `report()`** calls `rife_available()` and prints `  rife (GPU) plugin: yes|no`.
     `auto_include` / the play path must not call it (no added latency on play).
5. **`src-tauri/src/cli.rs`:** the `probe` section prints the same rife line under
   "mpv VapourSynth".
6. **Tests (in `media_profiles.rs` `mod tests`):**
   - `rife_template_falls_back_and_keeps_yuv`:
     - `hasattr(core, "rife")` present; contains `mv.BlockFPS` (fallback); contains
       `_ColorSpace` and `_Matrix`; contains `uhd=`; contains `omnideck-interp-status.json`.
     - Does **not** contain `get_frame(`.
     - Does **not** contain `transfer=` or `transfer_in` (no PQ linearization).
     - Renders `float("165.000")` with `tier_165()`.
   - `toggles_offer_ai_and_degrade`: rendered Lua contains `interpolate-rife.vpy`, `"ai"`,
     `log-message`, `omnideck-interp`, and the VRAM preflight's `nvidia-smi`.
   - The existing `render_bakes_dir_tier_and_rate_and_keeps_header` loop covers the new
     template automatically (header, no `{{`, tier info, no `/home/`). Make sure it passes.
7. **No ts-rs change:** do not add fields to `MediaServerConfig` and do not touch
   `src/lib/bindings/`.

## Out of scope
Host files. Packaging changes (no new hard dependency: the RIFE plugin is optional at runtime;
mention it as an optdepend in a follow-up only if Andrew wants `packaging/PKGBUILD` touched).
TRT. Config knobs.

## Acceptance (all must pass locally before marking the draft PR ready for review)
```bash
bun run check && bun run build && bun run test
cd src-tauri && cargo clippy --release --all-targets -- -D warnings && cargo test --release
TS_RS_EXPORT_DIR="$PWD/../src/lib/bindings" cargo test --release export_bindings
cd .. && git diff --exit-code src/lib/bindings
bun run check:e2e
cargo run --manifest-path src-tauri/Cargo.toml -- mpvprofiles   # prints the rife line; renders interpolate-rife.vpy
```
- On r2d2, after deploying only the rendered profile dir: run
  `cargo run -- mpvprofiles` from a build on r2d2. Do not replace the installed OmniDeck
  binary. `~/.config/omnideck/mpv-profiles/interpolate-rife.vpy` passes the ticket-03 vspipe
  harness checks (format preserved, originals bit-identical, status JSON).
- Draft PR per the repo CLAUDE.md (push via the gh credential helper, `gh pr create --draft`),
  with the verify output in the body. No AI co-author trailers.

## Rollback
Revert the commit(s). Generated files carry the header, so the next `ensure_profiles` run
rewrites them. A user-owned (header-removed) file is never touched.

## Status 2026-12-16 (implementation lane)

Implemented in the worktree, uncommitted (the coordinator handles git and the draft PR). The
brief from the coordinator superseded parts of this ticket: TRT is in scope (ladder TRT → ncnn →
CPU smooth → passthrough), llm-guard is used when installed (optional, guarded), the seek debounce
and paused-seek fix are in, and F5 picks up user-installed shaders. Status stays `in-progress`
until the PR is open and Andrew has done the couch items.

## Review fixes 2026-12-16
The independent review held the change (F4 trap, fallback kept RIFE live). Fixed in
[`fixup-review/index.md`](fixup-review/index.md). Text above that changed with it: llm-guard is
**opt-in only** (`OMNIDECK_LLM_GUARD` / `script-opts=omnideck-llm_guard=<path>`), never found on
PATH; the plugin lines print under `doctor` → "mpv VapourSynth" (not `probe`); the substring tests
were replaced by behaviour tests; the status file is per mpv pid.

## Walkthrough

**Change areas.**
1. `src-tauri/profiles/interpolate-rife.vpy` (new): the host `tv-interpolate.vpy` ai branch made
   generic. Display rate comes from `OMNIDECK_DISPLAY_FPS` > `display_fps` > the baked hint,
   like `interpolate-basic.vpy`. user-data carries only optional hints (`d<W>x<H>`, `e<engine>`,
   `t<hz>`, `f<hz>`); the script works with none. CAP/need tables are the RTX 3090 numbers,
   labelled as such.
2. `src-tauri/profiles/omnideck-toggles.lua`: F4 `off → smooth → ai → ultra → off` (starts off);
   VRAM preflight (nvidia-smi), llm-guard and the Xid journal poll are each looked up on PATH and
   skipped when absent; `log-message` handler (ai → CPU smooth once with an OSD reason, other
   modes → native video on error level only); watchdog (drops > 1 % over 10 s → lower target →
   smooth); seek heal debounced, skipped for ai, ignores self-caused refresh seeks, defers paused
   seeks to unpause; F5 shader entries that exist in `<profile dir>/shaders/` or `~~/shaders/`;
   F9 shows engine, target, est fps, drops/10 s, VRAM, last fallback.
3. `src-tauri/src/media_profiles.rs`: template registered; `interp_plugins()` (cached, 5 s,
   report/CLI only) + `report()` lines; three new tests. `cli.rs` `probe` prints the same lines.
4. `input.conf` reference text.

**Review order (riskiest first).** The Lua error handler and seek heal (a loop there breaks
playback for every mode) → `append_interp_entry`'s user-data fallback → the `.vpy` target policy
(`clean_ks`/`pick_k`) → TRT lookup and library pin → the Rust probe.

**Deviations from the host version, and why.**
- Display size: the host knows its TV modes (`1080p288`); the generic set does not, so the Lua
  passes the live `display-width/height` as `d<W>x<H>` and the `.vpy` downscales to it. With no
  VO size yet (first file, `--vo=null`) there is no downscale: a 4K source is then interpolated
  at uhd (TRT uhd ×2 or CPU passthrough).
- Clean-divisor rule is kept, but on a non-integer display rate (`165`, `75`) or a 60 Hz panel
  with 24p there is no judder-free k: the host passes through at ≤ 60 Hz (TV MEMC); the generic
  template falls back to CPU smooth (fhd and below) with reason `no-clean-target` and a hint.
  qhd/uhd still pass through.
- The CPU fallback is `interpolate-basic.vpy`'s BlockFPS to the full display rate (the repo's
  smooth), not the host's hz/2 cap.
- `pin_trt_libraries()` also reads `/proc/self/maps` so it pins whichever `libnvinfer*` major the
  plugin pulled in (the host hard-codes `.so.11`; kept as the fallback).
- Engine/model dirs honour `XDG_CACHE_HOME`/`XDG_DATA_HOME` (defaults match the host:
  `~/.cache/omnideck-trt`, `~/.local/share/omnideck-trt/models`).
- Lua: `user-data` is retried without the option on an mpv that rejects it; the status JSON is
  read from `$XDG_RUNTIME_DIR` or `/run/user/<uid>`; our shader is replaced in `glsl-shaders`
  without dropping a user's own; `scale` is only re-set when a shader entry is active.
- Display-mode keys (F7/F8/F10/F11) and the r2d2 mode file stay host-only.
- The ticket's `rife_available()` became `interp_plugins()` (rife and trt in one probe).

**Gotchas.**
- mpv prints "Frame requested during init! This is unsupported" twice per ai init (also seen for
  the host path); the template has no `get_frame(`; it comes from the plugin chain. Harmless.
- `vo=null` mpv with a silent file plays faster than real time; drills need a long clip.
- The Xid poll needs the user in a group that can read the kernel journal; without it the poll
  finds nothing (no error).

**How to verify.** The repo `CLAUDE.md` Verify list, plus on r2d2 (scratch dirs only):
`packaging/interp-bench/vpy-check.py <rendered>/interpolate-rife.vpy ai-d1920x1080 --size 1920x1080`
(TRT), the same with `OMNIDECK_TRT_ENGINE_DIR=<empty dir>` (ncnn), and with `rife,trt` hidden
from `vs.core` (mvtools). Couch items (not automatable): the feel of `ai` vs `smooth`, HDR
highlights with `ai`, F5 shaders at 4K output, and a non-NVIDIA host (no nvidia-smi: the
preflight is skipped and the `.vpy` decides).
