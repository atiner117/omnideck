#!/usr/bin/env python3
"""OmniDeck interp-bench: headless RIFE (ncnn/Vulkan) throughput benchmark for VapourSynth R81.

Measures what tickets 03/04/07 of artifacts/gpu-interpolation need: synthesized frames per
second, init time (cold and warm re-init, which every mpv seek pays), peak VRAM and CPU cores,
for one (model, size, uhd, factor, gpu_thread) configuration, or for a built-in matrix.

The chain mirrors the planned host .vpy (spec §5): YUV420P8/P10 source with mpv-style props
(_ColorSpace, _ColorRange) -> per-frame _Matrix from _ColorSpace (ModifyFrame) -> RGBS
(no transfer/primaries conversion) -> rife.RIFE -> synthesized frames only -> source YUV.
Content is a moving pattern generated with std.Expr (X, Y, N) so no frame is a cache hit;
RIFE cost does not depend on content.

No display and no mpv. Run it while nothing plays and llm-guard holds the GPU (see README).

  python3 rife-bench.py --model 72 --size 1920x1080 --factor 2 --gpu-thread 2
  python3 rife-bench.py --matrix min --jsonl results/rife.jsonl   # one subprocess per row
  python3 rife-bench.py --fake ...                                 # plumbing test, no plugin

--engine trt (ticket 08) swaps rife.RIFE for vsmlrt.RIFE on the vs-mlrt vstrt API4 fork.
--gpu-thread then means vstrt num_streams, the frame is padded to the model's multiple (32 for
v4.6, 64 for v4.26; 1080 -> 1088, 2160 -> 2176) and cropped back after RIFE, and --uhd means
scale=0.5 (v4.6 only). Engines must be pre-built with trt-build.py: a row that finds new
*.engine files in --engine-dir after init is marked invalid (it timed an engine build).
"""
import argparse
import json
import math
import os
import re
import subprocess
import sys
import threading
import time
import warnings

MODELS = {23: "v4.6", 65: "v4.22-lite", 70: "v4.25-lite", 72: "v4.26"}
# ncnn model index -> (vsmlrt.RIFEModel value, required frame multiple at scale 1.0)
TRT_MODELS = {23: (46, 32), 72: (426, 64)}
# Same resolution as interpolate-rife.vpy (OMNIDECK_TRT_ENGINE_DIR > $XDG_CACHE_HOME > ~/.cache), so
# engines built here are the ones the player looks for.
DEFAULT_ENGINE_DIR = os.environ.get("OMNIDECK_TRT_ENGINE_DIR") or os.path.join(
    os.environ.get("XDG_CACHE_HOME") or os.path.expanduser("~/.cache"), "omnideck-trt")
DEFAULT_MODELS_DIR = os.path.join(
    os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share"), "omnideck-trt", "models")

# (model, WxH, uhd, factor, gpu_thread); sizes per ticket 02.
FHD, HD, UHD, SCOPE = "1920x1080", "1280x720", "3840x2160", "3840x1608"


def matrix(name):
    rows = []
    if name in ("min", "std", "full"):
        # minimum required by the ticket: fhd + uhd for 65 and 72 at G=2
        for m in (65, 72):
            rows += [(m, FHD, 0, 2, 2), (m, UHD, 1, 2, 2)]
    if name in ("std", "full"):
        for m in (23, 70):
            rows += [(m, FHD, 0, 2, 2), (m, UHD, 1, 2, 2)]
        for m in (23, 65, 70, 72):
            rows += [(m, HD, 0, 2, 2), (m, SCOPE, 1, 2, 2)]
        for m in (65, 72):
            rows += [(m, UHD, 0, 2, 2)]
            rows += [(m, FHD, 0, 2, g) for g in (1, 3)]
            rows += [(m, UHD, 1, 2, g) for g in (1, 3)]
            rows += [(m, FHD, 0, k, 2) for k in (3, 6)]
    if name == "followup":
        # re-runs after Xid 13 hit the std pass, plus k and gpu_thread coverage for v4.26
        rows += [(72, FHD, 0, 2, 2), (70, HD, 0, 2, 2), (72, HD, 0, 2, 2), (65, FHD, 0, 2, 3),
                 (72, FHD, 0, 2, 1), (72, FHD, 0, 2, 3), (72, FHD, 0, 3, 2), (72, FHD, 0, 6, 2)]
    if name == "rel":
        # reliability: the same short v4.26 fhd run, alternating gpu_thread 1/2 (no dedupe)
        return [(72, FHD, 0, 2, 1 + i % 2) for i in range(16)]
    if name == "trt":
        # ticket 08: the targets ncnn missed. G = vstrt num_streams. fhd first (the 1080p→72+
        # question), then 720p, then uhd (v4.6 scale 0.5 and v4.26 full res).
        rows += [(23, FHD, 0, 2, 1), (23, FHD, 0, 2, 2), (23, FHD, 0, 2, 3),
                 (72, FHD, 0, 2, 1), (72, FHD, 0, 2, 2),
                 (23, FHD, 0, 3, 2), (23, FHD, 0, 6, 2), (72, FHD, 0, 3, 2), (72, FHD, 0, 6, 2),
                 (23, HD, 0, 2, 1), (23, HD, 0, 2, 2), (72, HD, 0, 2, 2),
                 (23, UHD, 1, 2, 1), (23, UHD, 1, 2, 2), (72, UHD, 0, 2, 1), (72, UHD, 0, 2, 2)]
    if name == "full":
        for m in MODELS:
            for size, u in ((HD, 0), (FHD, 0), (UHD, 0), (UHD, 1), (SCOPE, 1)):
                for k in (2, 3, 6):
                    for g in (1, 2, 3):
                        rows.append((m, size, u, k, g))
    seen, out = set(), []
    for r in rows:
        if r not in seen:
            seen.add(r)
            out.append(r)
    return out


class GpuSampler(threading.Thread):
    """nvidia-smi -lms <period> in the background; tracks peak used / min free / util / power."""

    def __init__(self, period_ms=200):
        super().__init__(daemon=True)
        self.samples = []
        self.proc = None
        self.period_ms = period_ms

    def run(self):
        try:
            self.proc = subprocess.Popen(
                ["nvidia-smi", "--query-gpu=memory.used,memory.free,utilization.gpu,power.draw",
                 "--format=csv,noheader,nounits", f"-lms={self.period_ms}"],
                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        except FileNotFoundError:
            return
        for line in self.proc.stdout:
            try:
                used, free, util, power = (float(x) for x in line.strip().split(","))
            except ValueError:
                continue
            self.samples.append((time.monotonic(), used, free, util, power))

    def stop(self):
        if self.proc:
            self.proc.terminate()
            try:
                self.proc.wait(2)
            except subprocess.TimeoutExpired:
                self.proc.kill()

    def window(self, t0, t1):
        return [s for s in self.samples if t0 <= s[0] <= t1]


def gpu_used_now():
    try:
        out = subprocess.run(["nvidia-smi", "--query-gpu=memory.used", "--format=csv,noheader,nounits"],
                             capture_output=True, text=True, timeout=10).stdout
        return float(out.split()[0])
    except (FileNotFoundError, subprocess.TimeoutExpired, IndexError, ValueError):
        return None


def xid_count(pid, since_epoch):
    """NVIDIA Xid lines the kernel logged for this pid since since_epoch (journalctl -k)."""
    try:
        out = subprocess.run(["journalctl", "-k", "--no-pager", "-o", "cat", "--since", f"@{int(since_epoch) - 1}"],
                             capture_output=True, text=True, timeout=20).stdout
    except (FileNotFoundError, subprocess.TimeoutExpired):
        return None
    return sum(1 for line in out.splitlines() if "Xid" in line and f"pid={pid}," in line)


def cpu_seconds():
    with open("/proc/self/stat") as f:
        fields = f.read().rsplit(")", 1)[1].split()
    return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")


def build(core, vs, a, rife_kwargs, src_len):
    w, h = a.width, a.height
    depth = a.depth
    fmt = vs.YUV420P10 if depth == 10 else vs.YUV420P8
    peak = (1 << depth) - 1
    # Structured content that pans 2 px/frame and carries a unique frame number, so every
    # frame differs. R81 std.Expr has no X/Y/N tokens, so the pattern is text rendered on a
    # quarter-size canvas, upscaled, and cropped at a per-frame offset (FrameEval).
    pan = 64
    sw, sh = (w + pan) // 8 * 2, h // 8 * 2
    scale = (peak + 1) // 256
    canvas = core.std.BlankClip(format=fmt, width=sw, height=sh, length=1,
                                color=[40 * scale, 120 * scale, 140 * scale])
    cols, rows = max(1, sw // 8), max(1, sh // 16)
    text = "\n".join("".join(chr(33 + (r * 31 + c * 7) % 90) for c in range(cols)) for r in range(rows))
    pattern = core.resize.Bicubic(core.text.Text(canvas, text), width=w + pan, height=h)
    pattern = core.std.Loop(pattern, times=src_len)
    crops = [core.std.CropAbs(pattern, width=w, height=h, left=2 * i, top=0) for i in range(pan // 2)]
    src = core.std.FrameEval(crops[0], lambda n: crops[n % len(crops)])
    src = core.text.FrameNum(src, alignment=5, scale=max(2, h // 120))
    src = core.std.AssumeFPS(src, fpsnum=24000, fpsden=1001)
    colorspace = 9 if (w > 1920 or depth == 10) else 1   # mpv sets AVCOL_SPC numbering
    # mpv sets the legacy _ColorRange (0 full, 1 limited); R81 maps it to _Range
    # (VSC_RANGE_LIMITED = 0, FULL = 1) and warns. Emulate mpv exactly.
    with warnings.catch_warnings():
        warnings.simplefilter("ignore", DeprecationWarning)
        src = core.std.SetFrameProps(src, _ColorSpace=colorspace, _ColorRange=1)

    def set_matrix(n, f):
        fout = f.copy()
        cs = int(f.props.get("_ColorSpace", 2))
        fout.props["_Matrix"] = cs if cs in (1, 5, 6, 9) else (1 if f.width >= 1280 else 6)
        return fout

    src = core.std.ModifyFrame(src, clips=src, selector=set_matrix)
    trt = a.engine == "trt" and not a.fake
    rgb = core.resize.Bicubic(src, format=vs.RGBH if (trt and a.rgbh) else vs.RGBS)
    k = a.factor
    if a.fake:
        # plumbing stand-in: k copies per source frame, same frame count/rate as RIFE
        out = core.std.Interleave([rgb] * k)
        out = core.std.AssumeFPS(out, fpsnum=24000 * k, fpsden=1001)
    elif trt:
        out = trt_rife(core, a, rgb, rife_kwargs)
    else:
        out = core.rife.RIFE(rgb, **rife_kwargs)
    # keep synthesized frames only (offset 0 of each k-cycle is a source frame copy)
    synth = core.std.SelectEvery(out, cycle=k, offsets=list(range(1, k)))
    # resize's range argument uses zimg numbering (0 limited, 1 full)
    yuv = core.resize.Bicubic(synth, format=fmt, matrix=colorspace, range=0)
    return yuv


def trt_padding(a):
    """(pad_w, pad_h) that make the frame a multiple of the model's requirement."""
    mult = TRT_MODELS[a.model][1]
    if a.uhd:
        mult *= 2                       # 32 / scale with scale 0.5
    return (-a.width) % mult, (-a.height) % mult


def trt_rife(core, a, rgb, kw):
    """vsmlrt.RIFE on the padded frame, cropped back to the source size."""
    vsmlrt = kw["vsmlrt"]
    pad_w, pad_h = trt_padding(a)
    if pad_w or pad_h:
        rgb = core.std.AddBorders(rgb, right=pad_w, bottom=pad_h)
    out = vsmlrt.RIFE(rgb, multi=a.factor, scale=0.5 if a.uhd else 1.0,
                      model=kw["model"], backend=kw["backend"])
    if pad_w or pad_h:
        out = core.std.Crop(out, right=pad_w, bottom=pad_h)
    return out


def trt_setup(core, a):
    """Load vstrt (optionally from a path), import vsmlrt and point it at user dirs."""
    if a.plugin and not hasattr(core, "trt"):
        core.std.LoadPlugin(a.plugin)
    if not hasattr(core, "trt"):
        raise RuntimeError("vstrt not loaded (hasattr(core,'trt') is False)")
    if "vsmlrt" in sys.modules:
        vsmlrt = sys.modules["vsmlrt"]
    elif a.vsmlrt:
        import importlib.util
        spec = importlib.util.spec_from_file_location("vsmlrt", a.vsmlrt)
        vsmlrt = importlib.util.module_from_spec(spec)
        sys.modules["vsmlrt"] = vsmlrt
        spec.loader.exec_module(vsmlrt)
    else:
        import vsmlrt
    vsmlrt.models_path = a.models_dir           # module global, read at call time
    if a.trtexec:
        vsmlrt.trtexec_path = a.trtexec
    os.makedirs(a.engine_dir, exist_ok=True)
    # vsmlrt derives the input format from the clip; RGBH needs fp16 output too (convert_model
    # rejects mixed I/O) and the output clip comes back as RGBH.
    backend = vsmlrt.Backend.TRT(fp16=bool(a.fp16), num_streams=a.gpu_thread,
                                 output_format=1 if a.rgbh else 0,
                                 use_cuda_graph=True, static_shape=True,
                                 engine_folder=a.engine_dir,
                                 device_id=a.gpu_id or 0)
    return dict(vsmlrt=vsmlrt, model=TRT_MODELS[a.model][0], backend=backend)


def engine_files(d):
    try:
        return {f for f in os.listdir(d) if f.endswith(".engine")}
    except FileNotFoundError:
        return set()


def run_one(a):
    t_start, t_epoch = time.monotonic(), time.time()
    import vapoursynth as vs
    core = vs.core
    t_import = time.monotonic() - t_start
    k = a.factor
    src_len = math.ceil(a.synth / (k - 1)) + 2
    if a.engine == "trt" and not a.fake:
        if a.model not in TRT_MODELS:
            print(json.dumps({"error": f"--engine trt supports models {sorted(TRT_MODELS)}"}))
            return 2
        try:
            rife_kwargs = trt_setup(core, a)
        except Exception as e:  # noqa: BLE001 - report any setup failure as a row error
            print(json.dumps({"error": f"trt setup: {e}"}))
            return 3
    else:
        if not a.fake and not hasattr(core, "rife"):
            print(json.dumps({"error": "rife plugin not loaded (hasattr(core,'rife') is False)"}))
            return 3
        rife_kwargs = dict(model=a.model, factor_num=k, factor_den=1, gpu_thread=a.gpu_thread,
                           uhd=bool(a.uhd), sc=False)
        if a.gpu_id is not None:
            rife_kwargs["gpu_id"] = a.gpu_id
    engines_before = engine_files(a.engine_dir) if a.engine == "trt" else set()

    base_used = gpu_used_now()            # baseline VRAM before any Vulkan/ncnn init
    gpu = GpuSampler(200)
    gpu.start()
    time.sleep(0.5)

    # cold: first RIFE node in a fresh process (plugin Vulkan init + model load + pipelines)
    t0 = time.monotonic()
    node = build(core, vs, a, rife_kwargs, src_len)
    node.get_frame(0)
    t_first = time.monotonic()
    init_cold = t_first - t0

    # steady state: all synthesized frames with mpv's request depth
    c0, w0 = cpu_seconds(), time.monotonic()
    n = 0
    for _ in node.frames(prefetch=a.requests, backlog=a.requests * 2):
        n += 1
        if n >= a.synth:
            break
    w1 = time.monotonic()
    c1 = cpu_seconds()
    wall = w1 - w0
    synth_fps = n / wall if wall > 0 else 0.0
    win = gpu.window(w0, w1)
    del node

    # warm re-init: new node + first frame, as each mpv seek recreates the VS script
    reinit = []
    for i in range(a.reinit):
        t = time.monotonic()
        nd = build(core, vs, a, rife_kwargs, src_len)
        nd.get_frame(1)
        reinit.append(round(time.monotonic() - t, 3))
        del nd
    t_end = time.monotonic()
    gpu.stop()
    allwin = gpu.window(t0, t_end)

    peak_used = max((s[1] for s in allwin), default=None)
    built = sorted(engine_files(a.engine_dir) - engines_before) if a.engine == "trt" else []
    res = {
        "date": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "engine": "fake" if a.fake else ("vstrt" if a.engine == "trt" else "rife-ncnn-vulkan"),
        "model": a.model, "model_name": MODELS.get(a.model, "?"),
        "size": f"{a.width}x{a.height}", "depth": a.depth, "uhd": int(a.uhd),
        "factor": k, "gpu_thread": a.gpu_thread, "requests": a.requests,
        "threads": core.num_threads,
        "synth_frames": n, "wall_s": round(wall, 3),
        "synth_fps": round(synth_fps, 2),
        # originals are copies, so the output rate this capacity sustains is synth * k/(k-1)
        "output_fps_equiv": round(synth_fps * k / (k - 1), 2),
        "init_cold_s": round(init_cold, 3), "import_s": round(t_import, 3),
        "reinit_s": reinit,
        "reinit_mean_s": round(sum(reinit) / len(reinit), 3) if reinit else None,
        "cpu_cores": round((c1 - c0) / wall, 2) if wall > 0 else None,
        "vram_base_mib": base_used, "vram_peak_mib": peak_used,
        "vram_delta_mib": (peak_used - base_used) if None not in (peak_used, base_used) else None,
        "vram_free_min_mib": min((s[2] for s in allwin), default=None),
        "gpu_util_mean": round(sum(s[3] for s in win) / len(win), 1) if win else None,
        "gpu_power_mean_w": round(sum(s[4] for s in win) / len(win), 1) if win else None,
    }
    if a.engine == "trt" and not a.fake:
        res.update(fp16=int(a.fp16), input="RGBH" if a.rgbh else "RGBS",
                   num_streams=a.gpu_thread, padded=list(trt_padding(a)),
                   engines_built_during_run=built)
    res["pid"] = os.getpid()
    res["xid_lines"] = xid_count(os.getpid(), t_epoch)
    print(json.dumps(res), flush=True)
    return 0


def run_matrix(a):
    rows = matrix(a.matrix)
    print(f"# {len(rows)} runs ({a.matrix}); one subprocess each", file=sys.stderr)
    out = open(a.jsonl, "a") if a.jsonl else None
    results = []
    faulted = 0
    for i, (m, size, u, k, g) in enumerate(rows, 1):
        stop = None
        if a.stop_file and os.path.exists(a.stop_file):
            stop = f"stop file {a.stop_file} present"
        elif a.max_faults and faulted >= a.max_faults:
            stop = f"{faulted} rows hit Xid/device errors (--max-faults {a.max_faults})"
        if stop:
            print(f"# {stop}: stopping before run {i}", file=sys.stderr)
            results.append({"model": m, "size": size, "uhd": u, "factor": k, "gpu_thread": g,
                            "error": f"skipped ({stop})"})
            continue
        w, h = size.split("x")
        cmd = [sys.executable, os.path.abspath(__file__), "--model", str(m), "--size", size,
               "--uhd", str(u), "--factor", str(k), "--gpu-thread", str(g),
               "--synth", str(a.synth if int(w) <= 1920 else max(120, a.synth // 3)),
               "--requests", str(a.requests), "--reinit", str(a.reinit), "--engine", a.engine]
        if a.engine == "trt":
            cmd += ["--fp16", str(a.fp16), "--rgbh", str(a.rgbh), "--engine-dir", a.engine_dir,
                    "--models-dir", a.models_dir]
            for opt, val in (("--plugin", a.plugin), ("--vsmlrt", a.vsmlrt), ("--trtexec", a.trtexec)):
                if val:
                    cmd += [opt, val]
        if a.fake:
            cmd.append("--fake")
        print(f"[{i}/{len(rows)}] {' '.join(cmd[2:])}", file=sys.stderr, flush=True)
        t_epoch = time.time()
        p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        try:
            stdout, stderr = p.communicate(timeout=a.timeout)
            line = (stdout.strip().splitlines() or ["{}"])[-1]
            rec = json.loads(line) if line.startswith("{") else {"error": line}
            if p.returncode != 0 and "error" not in rec:
                rec["error"] = (stderr.strip().splitlines() or [f"rc={p.returncode}"])[-1]
        except subprocess.TimeoutExpired:
            p.kill()
            stdout, stderr = p.communicate()
            rec = {"error": f"timeout {a.timeout}s"}
        # Vulkan failures (e.g. -4 = VK_ERROR_DEVICE_LOST) go to the child's stderr; Xid lines
        # are re-read after exit so teardown faults count too. Either one invalidates the row.
        # vstrt reports CUDA failures (e.g. after an Xid) as cuda*Error / "CUDA error" text.
        rec["vk_errors"] = sum(1 for ln in stderr.splitlines()
                               if re.search(r"\bvk\w+ failed|cuda\w*Error|CUDA error|illegal (memory|address)", ln))
        rec["xid_lines"] = xid_count(p.pid, t_epoch)
        rec["valid"] = ("error" not in rec and rec["vk_errors"] == 0 and not rec["xid_lines"]
                        and not rec.get("engines_built_during_run"))
        if rec["vk_errors"] or rec["xid_lines"]:
            faulted += 1
        rec.setdefault("model", m)
        rec.setdefault("size", size)
        rec.setdefault("uhd", u)
        rec.setdefault("factor", k)
        rec.setdefault("gpu_thread", g)
        rec["cmd"] = " ".join(["python3", "rife-bench.py"] + cmd[2:])
        results.append(rec)
        if out:
            out.write(json.dumps(rec) + "\n")
            out.flush()
        print(json.dumps(rec), file=sys.stderr, flush=True)
    print(markdown(results))
    return 0 if all(r.get("valid") for r in results) else 1


def markdown(results):
    head = ("| model | size | uhd | k | G | synth/s | out fps equiv | init cold s | re-init mean s "
            "| peak VRAM MiB (Δ) | CPU cores | GPU util % |")
    lines = [head, "|" + "---|" * 12]
    for r in results:
        if "error" in r:
            lines.append(f"| {r['model']} | {r['size']} | {r['uhd']} | {r['factor']} | "
                         f"{r['gpu_thread']} | error: {r['error']} |||||||")
            continue
        lines.append(
            f"| {r['model']} ({r['model_name']}) | {r['size']} | {r['uhd']} | {r['factor']} | "
            f"{r['gpu_thread']} | {r['synth_fps']} | {r['output_fps_equiv']} | {r['init_cold_s']} | "
            f"{r['reinit_mean_s']} | {r['vram_peak_mib']} ({r['vram_delta_mib']}) | {r['cpu_cores']} | "
            f"{r['gpu_util_mean']} |" + ("" if r.get("valid", True) else
                                         f" **INVALID** (vk/cuda errors {r.get('vk_errors')}, Xid lines "
                                         f"{r.get('xid_lines')}, engines built {r.get('engines_built_during_run')})"))
    return "\n".join(lines)


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--model", type=int, default=72, help="RIFE model index (23 v4.6, 65 v4.22-lite, "
                   "70 v4.25-lite, 72 v4.26)")
    p.add_argument("--size", default=FHD, help="WxH of the frame RIFE sees")
    p.add_argument("--depth", type=int, choices=(8, 10), default=None,
                   help="source bit depth (default: 10 above 1920 wide, else 8)")
    p.add_argument("--uhd", type=int, choices=(0, 1), default=0)
    p.add_argument("--factor", type=int, default=2, help="integer multiplier k (>= 2)")
    p.add_argument("--gpu-thread", type=int, default=2)
    p.add_argument("--gpu-id", type=int, default=None)
    p.add_argument("--synth", type=int, default=480, help="synthesized frames to time")
    p.add_argument("--requests", type=int, default=16, help="concurrent frame requests (mpv uses 16)")
    p.add_argument("--reinit", type=int, default=5, help="warm re-init repetitions")
    p.add_argument("--fake", action="store_true", help="CPU stand-in for RIFE (plumbing test)")
    p.add_argument("--matrix", choices=("min", "std", "full", "followup", "rel", "trt"),
                   help="run a built-in matrix")
    p.add_argument("--jsonl", help="append matrix results to this file")
    p.add_argument("--stop-file", help="matrix mode: skip remaining runs once this file exists")
    p.add_argument("--max-faults", type=int, default=2,
                   help="matrix mode: stop after this many rows hit Xid/device errors (0 = never)")
    p.add_argument("--timeout", type=int, default=300, help="per-run timeout in matrix mode (s)")
    t = p.add_argument_group("TensorRT (--engine trt, ticket 08)")
    t.add_argument("--engine", choices=("ncnn", "trt"), default="ncnn")
    t.add_argument("--fp16", type=int, choices=(0, 1), default=1)
    t.add_argument("--rgbh", type=int, choices=(0, 1), default=1, help="feed RGBH (1) or RGBS (0)")
    t.add_argument("--engine-dir", default=DEFAULT_ENGINE_DIR)
    t.add_argument("--models-dir", default=DEFAULT_MODELS_DIR,
                   help="dir holding rife/rife_v4.x.onnx (overrides vsmlrt.models_path)")
    t.add_argument("--plugin", help="load libvstrt.so from this path (before it is installed)")
    t.add_argument("--vsmlrt", help="import vsmlrt.py from this path instead of site-packages")
    t.add_argument("--trtexec", help="trtexec binary (default: <plugin dir>/vsmlrt-cuda/trtexec)")
    a = p.parse_args()
    if a.factor < 2:
        p.error("--factor must be >= 2")
    if a.matrix:
        return run_matrix(a)
    try:
        a.width, a.height = (int(x) for x in a.size.lower().split("x"))
    except ValueError:
        p.error("--size must be WxH")
    if a.depth is None:
        a.depth = 10 if a.width > 1920 else 8
    return run_one(a)


if __name__ == "__main__":
    sys.exit(main())
