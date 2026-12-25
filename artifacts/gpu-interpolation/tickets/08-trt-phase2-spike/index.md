---
title: "08 — Optional phase 2: TensorRT RIFE via the API4 vs-mlrt fork"
kind: ticket
status: done
created: 2026-12-15
updated: 2026-12-16
thread: t3-headless:feat-gpu-interpolation-f21223535160dc5d (Claude planning lane)
---

## Goal
Find out whether TensorRT lifts 1080p to T=144 (120 synth/s) or 4K to ×2 when ncnn can't. Do
it without ever building an engine during playback.

## Preconditions
- Ticket 02 shows ncnn misses a target Andrew cares about.
- **D1 phase-2 approved** (ticket 00 phase-2 table).
- Otherwise this ticket stays `superseded`/unstarted.

## In scope
1. Install the AUR `tensorrt` 11.5.0.63 (only after approval).
2. Build the fork with a local PKGBUILD in `r2d2:~/src/vs-mlrt-api4/`:
   - `Ichunjo/vs-mlrt` at a pinned commit, vstrt only, against the system TensorRT and
     VapourSynth R81 headers.
   - Symlink `$(vapoursynth get-plugin-dir)/vsmlrt-cuda/trtexec → /usr/bin/trtexec`.
   - Install upstream `scripts/vsmlrt.py` (master; it already handles TRT 11).
   - `provides=vapoursynth-plugin-mlrt`.
3. RIFE ONNX models for the chosen versions, plus `python-onnxconverter-common` for fp16
   (verify the import on Python 3.14 first).
   If it fails, try `Backend.TRT(fp16=False)` and record the speed.
4. **Offline engine build.** `packaging/interp-bench/trt-build.py` builds engines for fixed
   shapes: 1920×1088 and 3840×2176 (padded), `static_shape=True`, `use_cuda_graph=True`,
   `num_streams` 2. It does so by running vsmlrt's `RIFE()` once in a vspipe harness.
   Engines land in vsmlrt's cache path. Record the build time per shape.
5. Re-run the ticket-02 benchmark with `backend=TRT`. This adds rows: synth/s, VRAM and init
   (engine deserialize) time.
6. If TRT wins by more than 1.5× at a target Andrew wants: add an `engine` branch to the `.vpy`.
   - Use TRT only if the expected engine file exists for the padded shape. Otherwise use ncnn.
     **Never call trtexec from inside mpv.**
   - Input RGBH (halves PCIe traffic, spec §2.4).

## Out of scope
Upstream vs-mlrt API3 packages. Torch-based vs-rife. Shipping TRT in the repo template. The
repo stays on ncnn unless a separate spec decides otherwise.

## Acceptance
- `python3 -c 'import vapoursynth as vs; print(vs.core.trt.Version())'` loads (API4) on R81.
- `measurements.md` "TRT" rows next to the ncnn rows. Engine build time per shape recorded.
- In mpv (D6 window): opening a file whose engine is missing falls back to ncnn within normal
  init time. The status JSON shows `reason=trt-engine-missing`.

## Rollback
`sudo pacman -Rns tensorrt python-tensorrt` (plus the local fork package and
`python-onnxconverter-common`), delete the engine cache dir, and restore the `.vpy` from its
backup.

## Progress 2026-12-16 (implementation lane) — stopped at the root boundary

D1 phase 2 was approved on 2026-12-16 (quoted in `measurements.md`). Results and findings:
[`measurements.md` → "TensorRT (vstrt API4 fork)"](../../measurements.md).

**Deviations from "In scope" above:**
- Item 2: the build dir is `r2d2:~/build/vstrt-api4/`, not `~/src/vs-mlrt-api4/`, which holds a
  review clone of the fork. The fork has no CMakeLists any more, so the PKGBUILD takes the
  pinned one from vs-wheels.
  - Pins: fork `71c4c86` (v17.1, the vs-wheels TRT 11.5 submodule pin), vs-wheels `0f0078f`,
    upstream vsmlrt.py `3addbbd`.
  - vsmlrt.py needs a local str/bytes patch.
  - Package name: `vapoursynth-plugin-mlrt-trt-api4`.
- Item 3: `python-onnxconverter-common` is packaged from the PyPI wheel. The AUR source repo
  returns 404.
- Item 1: only the `tensorrt` split package is built and installed. `python-tensorrt` is not,
  because nothing here uses it and its wheel steps would need four more makedeps. The rollback
  line drops `python-tensorrt`.
- Item 4: `trt-build.py` drives vsmlrt directly from Python instead of through vspipe. It uses
  the same chain and backend settings as the bench.
- Item 5: the TRT rows come from `rife-bench.py --engine trt`, which adds `--matrix trt`,
  `--max-faults` and invalid-on-engine-build.

**Done:**
- PKGBUILDs reviewed: tensorrt (no install script, checksums pass), mlrt-trt-runtime-git,
  onnxconverter-common, ext-models-rife.
- Three packages built, not installed.
- RIFE v4.6 / v4.26 ONNX in `~/.local/share/omnideck-trt/models/`.
- The fork loads on R81 (`core.trt.Version()` → v17.1, TRT 110500).
- Pre-install fp32 benchmark: v4.6 fhd at 2 streams gives 69.5 synth/s (2.0× ncnn G=1), 720p
  gives 147, with 0 Xid in a 60 s soak.

**Finished after the install (07:47–07:56):**
- The coordinator installed the three packages plus `python-onnx`; snapper took snapshots
  400/401.
- Site-packages vsmlrt imports. Autoload works, and so does the fp16 converter on Python 3.14.
- One more harness fix: RGBH input needs `Backend.TRT(output_format=1)`.
- 6 fp16 engines were built offline.
- `--matrix trt` (16 rows) and a 68 s soak ran in one guarded window, with 0 Xid lines and 0
  CUDA errors.
- **Result:** v4.6 fp16, 2 streams, gives 146 synth/s at fhd (4.3× ncnn), 316 at sd, and 37.9
  at uhd with `scale=0.5`.
- Recommended config and the ncnn-vs-TRT target table: `measurements.md` and the spec's
  ticket-08 addendum.
- `src/` and the tarball were deleted (9.85 GiB).

**Acceptance status:**
- `vs.core.trt.Version()` loads via autoload on R81. **Met.**
- TRT rows sit next to the ncnn rows, with engine build time per shape. **Met.**
- mpv fallback with `reason=trt-engine-missing`. **Not done.** Item 6 (the `.vpy` engine
  branch) is deferred to a separate host-integration ticket, per the coordinator on
  2026-12-16.

### Walkthrough
- **Review order:**
  1. `packaging/interp-bench/vstrt-api4/PKGBUILD` (header lists every pin and why).
  2. `vsmlrt-api4-str.patch`.
  3. `onnxconverter-common/PKGBUILD`.
  4. The `--engine trt` paths in `rife-bench.py` (`trt_setup`, `trt_rife`, `trt_padding`,
     validity).
  5. `trt-build.py`.
- **Gotchas:**
  - vsmlrt runs trtexec with a fresh env (no HOME, no LD_LIBRARY_PATH). This only matters
    before install.
  - `models_path` / `trtexec_path` are module globals, so the harness overrides them after
    import.
  - Engine names include the TRT version and GPU name. Engines built pre-install stay valid
    after the install.
- **Verify:**
  - `python3 -m py_compile packaging/interp-bench/{rife-bench,trt-build}.py`
  - `rife-bench.py --fake` still works.
  - `namcap`-style checks: `tar -tf` on each package. None ships an install script.

## Follow-up 2026-12-16 — item 6 landed with ticket 03

The `.vpy` engine branch was built in ticket 03. The last acceptance item is **met**: on the TV
with an empty engine dir, mpv fell back to ncnn with `reason=trt-engine-missing` in normal init
time, and no engine was built (measurements.md → "Ticket 06"). It also found that TRT in mpv
segfaults on VS core re-creation unless the TRT libraries are pinned (spec host-integration
addendum, finding 1).
