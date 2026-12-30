# omnideck-generated v1 — GPU motion interpolation (RIFE v4.6: TensorRT or ncnn/Vulkan), CPU fallback.
# Delete this first line to take ownership (OmniDeck stops rewriting the file).
# {{TIER_INFO}}
#
# Engine ladder, decided at runtime on every script init (mpv re-creates the script on each seek):
#   1. TensorRT via vsmlrt (vstrt API4 plugin), only when the plugin AND a pre-built engine for the
#      padded shape exist. Engines are built offline (packaging/interp-bench/trt-build.py); this
#      script never converts a model, never builds an engine and never runs trtexec.
#   2. RIFE ncnn/Vulkan (`core.rife`, vapoursynth-plugin-rife-ncnn-vulkan), gpu_thread=1.
#   3. CPU MVTools BlockFPS (the interpolate-basic.vpy path) for sources up to 1088p.
#   4. Passthrough (no feasible target, >= 59 fps source, unknown rate, a 1440p+ source, or no
#      MVTools for step 3).
# A missing plugin, engine or infeasible target never fails the filter. The script writes
# $XDG_RUNTIME_DIR/omnideck-interp-status-<mpv pid>.json at every init (mpv re-creates the script on
# each seek), which omnideck-toggles.lua reads: on CPU smooth it swaps the chain to
# interpolate-basic.vpy, on passthrough it removes the entry, and F9 shows the engine.
#
# user-data (optional; set by omnideck-toggles.lua when mpv has the option), "-"-separated tokens:
#   d<W>x<H>    display size: downscale larger sources to fit it BEFORE RIFE (in YUV)
#   e<trt|ncnn> use only this engine (the Lua VRAM preflight sends encnn)
#   t<hz>       cap the target at <hz> (the Lua watchdog's lower rung)
#   f<hz>       force this target and ignore capacity (drills only)
# Test-only env: OMNIDECK_DISPLAY_FPS, OMNIDECK_RIFE_FORCE_MISSING=1 (no GPU engine),
# OMNIDECK_RIFE_ENGINE=trt|ncnn, OMNIDECK_RIFE_CAPACITY=<synth/s>, OMNIDECK_TRT_ENGINE_DIR=<dir>,
# OMNIDECK_RIFE_FAULT_AFTER=<n> (raise a filter error at output frame n).
import json
import os
import re
import time
import warnings
from fractions import Fraction
import vapoursynth as vs

core = vs.core


def pin_trt_libraries():
    """Keep vstrt and TensorRT loaded for the life of the mpv process.

    mpv builds a new VapourSynth core per script instance (every seek, every filter change), and
    each core autoloads libvstrt.so. Once TensorRT has run, unloading and re-loading
    libnvinfer_plugin segfaults mpv inside libnvinfer during the plugin's initializer (measured
    with TRT 11.5 on 2026-12-16: a coredump on the first seek after an AI run). Pinning the
    libraries with RTLD_NODELETE makes them initialise exactly once per process.
    """
    if not hasattr(core, "trt"):
        return
    import ctypes
    libs = [core.trt.plugin_path]
    try:
        with open("/proc/self/maps") as maps:   # whichever TensorRT major the plugin pulled in
            fields = (line.split() for line in maps)
            libs += sorted({f[5] for f in fields if len(f) == 6 and "/libnvinfer" in f[5]})
    except OSError:
        pass
    if len(libs) == 1:
        libs += ["libnvinfer_plugin.so.11", "libnvinfer.so.11"]
    flags = os.RTLD_NOW | os.RTLD_GLOBAL | getattr(os, "RTLD_NODELETE", 0x1000)
    for lib in libs:
        try:
            ctypes.CDLL(lib, mode=flags)
        except OSError:
            pass


pin_trt_libraries()
clip = video_in

# Display rate, same resolution order as interpolate-basic.vpy: OMNIDECK_DISPLAY_FPS env >
# mpv's injected display_fps > the rate OmniDeck baked from the session's RandR mode.
try:
    dfps = float(os.environ.get("OMNIDECK_DISPLAY_FPS", "0"))
except ValueError:
    dfps = 0.0
if not dfps > 30:
    dfps = display_fps if display_fps and display_fps > 30 else float("{{DISPLAY_FPS_HINT}}")
hz = dfps if dfps > 30 else 60.0

options = globals().get("user_data") or ""
if isinstance(options, bytes):
    options = options.decode()
extra = {}
for tok in filter(None, options.split("-")):
    if re.fullmatch(r"d\d+x\d+|e(trt|ncnn)|[tf]\d+(\.\d+)?", tok):
        extra[tok[0]] = tok[1:]

# ---- constants: the one place for capacity and VRAM need -----------------------------------------
# Synthesized frames/s for RIFE v4.6, measured HEADLESS on ONE host: an RTX 3090 (driver 620.85.02,
# VapourSynth R81), 2026-12-16:
#   ncnn: "Headless RIFE (ncnn)", gpu_thread=1 rows (qhd and uhd were not measured at G=1: estimates).
#   trt:  "TensorRT fp16, installed packages", num_streams=2 rows (fhd = the 68 s soak).
# trt was measured with the GPU power limit at 420 W (the host's llm-guard raises it from 300 W while
# it holds the GPU; the fhd soak ran power-bound at 415 W), so a 300 W-capped 3090 delivers less.
# These are RTX 3090 numbers used as conservative defaults for a generic host: the 0.7 headroom
# below is applied on top, a slower GPU is caught by the Lua watchdog (it steps down to a lower
# target, then to CPU smooth), and OMNIDECK_RIFE_CAPACITY overrides the table for other GPUs.
CAP = {"trt": {"sd": 316.14, "fhd": 146.27, "uhd": 37.91},
       "ncnn": {"sd": 66.06, "fhd": 34.28, "qhd": 19.0, "uhd": 8.0}}
HEADROOM = 0.7  # synthesized rate S <= 0.7 x CAP (the VO and compositor need the rest of the GPU)
# VRAM need (MiB) = measured peak delta + 1 GiB, rounded up; same sources. omnideck-toggles.lua
# parses this line for its nvidia-smi preflight.
NEED_MIB_SPEC = "trt:sd=3072,fhd=4096,uhd=11264;ncnn:sd=2048,fhd=2048,qhd=3072,uhd=5120"
NCNN_MODEL, NCNN_GPU_THREAD = 23, 1  # v4.6. gpu_thread >= 2 faulted an RTX 3090 (NVIDIA Xid 13,
#                                      then VK_ERROR_DEVICE_LOST, ~1 per 45 s): never raise it.
TRT_MODEL, TRT_STREAMS = 46, 2       # vsmlrt.RIFEModel.v4_6, fp16, RGBH in/out, CUDA graphs
# Pre-built static engines: (class, padded width, padded height, RIFE scale).
TRT_SHAPES = (("sd", 1280, 736, 1.0), ("fhd", 1920, 1088, 1.0), ("uhd", 3840, 2176, 0.5))
_cache = os.environ.get("XDG_CACHE_HOME") or os.path.expanduser("~/.cache")
_data = os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share")
TRT_ENGINE_DIR = os.environ.get("OMNIDECK_TRT_ENGINE_DIR") or os.path.join(_cache, "omnideck-trt")
TRT_MODELS_DIR = os.path.join(_data, "omnideck-trt", "models")
# --------------------------------------------------------------------------------------------------

t_start = time.monotonic()
status = {"pid": os.getpid(), "time": time.time(), "quality": "ai", "options": options,
          "display_fps": round(hz, 3), "engine": "passthrough", "reason": None}


def write_status(**kw):
    status.update(kw)
    try:
        run = os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}"
        # per process: the script runs inside mpv, so this is mpv's pid (two players never collide)
        path = os.path.join(run, f"omnideck-interp-status-{os.getpid()}.json")
        tmp = f"{path}.{os.getpid()}.tmp"
        with open(tmp, "w") as f:
            json.dump(status, f)
        os.replace(tmp, path)
    except Exception:  # noqa: BLE001 - status is informational; never fail the filter for it
        pass


def blockfps(clip):
    """interpolate-basic.vpy's path: MVTools BlockFPS to the full display rate (60 if unknown)."""
    target_num, target_den = (int(round(dfps * 1000)), 1000) if dfps > 30 else (60, 1)
    if source > 59:
        return clip, None
    # as in interpolate-basic.vpy: mpv aborts when one source frame becomes about 17 or more
    while source and target_num / target_den > 16 * source:
        target_den *= 2
    w, h = clip.width // 4 * 4, clip.height // 4 * 4
    if (w, h) != (clip.width, clip.height):
        clip = core.resize.Bicubic(clip, width=w, height=h)
    sup = core.mv.Super(clip, pel=2, sharp=2)
    bv = core.mv.Analyse(sup, isb=True, delta=1, blksize=16, overlap=8, search=3, searchparam=4)
    fv = core.mv.Analyse(sup, isb=False, delta=1, blksize=16, overlap=8, search=3, searchparam=4)
    out = core.mv.BlockFPS(clip, sup, bv, fv, num=target_num, den=target_den,
                           mode=3, thscd1=400, thscd2=130)
    return out, target_num / target_den


# ---- colour props ---------------------------------------------------------------------------------
# mpv sets _ColorSpace (AVCOL_SPC numbering: 1 709, 5/6 601, 9 2020ncl), the legacy _ColorRange
# (0 full, 1 limited) and _ChromaLocation, but never _Matrix. VapourSynth R80+ maps _ColorRange to
# _Range and inverts it (0 limited, 1 full, the zimg numbering): never pass a _ColorRange value to
# range=. On R81 the two keys are aliases, so deleting _ColorRange deletes _Range too.
warnings.filterwarnings("ignore", message=".*_ColorRange.*", category=DeprecationWarning)
MATRICES = (1, 5, 6, 9)


def frame_matrix(props, width):
    for key in ("_Matrix", "_ColorSpace"):
        m = props.get(key)
        if m in MATRICES:
            return int(m)
    if props.get("_ColorSpace") == 10:
        return 9
    return 1 if width >= 1280 else 6


def frame_range(props):
    r = props.get("_Range")
    if r in (0, 1):
        return int(r)
    legacy = props.get("_ColorRange")
    return 1 - int(legacy) if legacy in (0, 1) else 0


def frame_chroma(props):
    c = props.get("_ChromaLocation")
    return int(c) if c in range(6) else 0


def ncnn_class(w, h):
    if w <= 1280 and h <= 736:
        return "sd"
    if w <= 1920 and h <= 1088:
        return "fhd"
    if w <= 2560 and h <= 1440:
        return "qhd"
    return "uhd"


# ---- target selection -----------------------------------------------------------------------------
def clean_ks():
    """Integer multipliers k >= 2 whose target k x source divides the display rate (the display
    shows each frame a whole number of refreshes, so the result is judder-free) and stays within
    the nominal cap: the display rate up to 144 Hz, half of it above (288 -> 144). "Divides" allows
    1 %, what mpv's display-resample absorbs (video-sync-max-video-change)."""
    cap_hz = hz if hz <= 144.5 else hz / 2
    ks = []
    for k in range(2, 25):
        t = source * k
        if t > cap_hz + 0.01:
            break
        n = round(hz / t)
        if n >= 1 and abs(hz / t - n) <= 0.01 * n:
            ks.append(k)
    return ks


def pick_k(cap):
    if "f" in extra:
        forced = float(extra["f"])
        return next((k for k in range(2, 25) if abs(source * k - forced) < 1), None)
    ks = clean_ks()
    if "t" in extra:
        ks = [k for k in ks if source * k <= float(extra["t"]) + 0.01]
    ok = [k for k in ks if source * (k - 1) <= HEADROOM * cap]
    return max(ok) if ok else None


# ---- TensorRT -------------------------------------------------------------------------------------
def trt_lookup(w, h):
    """(class, pw, ph, scale, engine path) of the smallest pre-built engine that holds w x h, or a
    reason string. Mirrors vsmlrt.get_engine_path for the trt-build.py settings, so a missing engine
    is detected here and never built."""
    if not hasattr(core, "trt"):
        return "trt-plugin-missing"
    try:
        import vsmlrt
    except Exception:  # noqa: BLE001
        return "trt-plugin-missing"
    shape = next((s for s in TRT_SHAPES if s[1] >= w and s[2] >= h), None)
    if shape is None:
        return "trt-engine-missing"
    cls, pw, ph, scale = shape
    net = os.path.join(TRT_MODELS_DIR, "rife", "rife_v4.6.onnx")
    if scale != 1.0:
        net = f"{net}_scale{scale!r}.onnx"   # written by vsmlrt.RIFEMerge for scale != 1
    if not os.path.isfile(net):
        return "trt-engine-missing"
    name = core.trt.DeviceProperties(0)["name"]
    name = (name.decode() if isinstance(name, bytes) else str(name)).replace(" ", "-")
    path = vsmlrt.get_engine_path(
        network_path=net, min_shapes=(0, 0), opt_shapes=(pw, ph), max_shapes=(pw, ph),
        workspace=None, fp16=True, use_cublas=False, static_shape=True, tf32=False,
        use_cudnn=False, input_format=1, output_format=1, builder_optimization_level=3,
        max_aux_streams=None, short_path=None, bf16=False, engine_folder=TRT_ENGINE_DIR,
        trt_version=vsmlrt.parse_trt_version(int(core.trt.Version()["tensorrt_version"])),
        device_name=name)
    if not (os.access(path, os.R_OK) and os.path.getsize(path) >= 1024):
        return "trt-engine-missing"
    return cls, pw, ph, scale, path


def refuse_build(*args, **kwargs):
    raise RuntimeError("omnideck: refusing to convert or build a TensorRT engine inside mpv")


# ---- RIFE chain -----------------------------------------------------------------------------------
def scene_tagged(src, rgb):
    """_SceneChangeNext/_SceneChangePrev from MVTools on a <= 960 px wide luma proxy."""
    pw = min(960, src.width) // 8 * 8
    ph = max(64, round(src.height * pw / src.width / 2) * 2)
    proxy = core.resize.Bilinear(src, width=pw, height=ph, format=vs.GRAY8)
    # mv.Analyse fetches frames 0 and 1 while it is created. mpv answers any request during init
    # with a black dummy, VapourSynth caches it, and playback then shows it: 2 x k black frames
    # after every seek. Blank stand-ins keep that fetch away from the video; the cost is one false
    # cut (a repeated frame) at frame 1.
    proxy = core.std.BlankClip(proxy, length=2) + proxy[2:]
    sup = core.mv.Super(proxy, pel=1, hpad=16, vpad=16)
    bv = core.mv.Analyse(sup, isb=True, delta=1, blksize=16)
    fv = core.mv.Analyse(sup, isb=False, delta=1, blksize=16)
    sc = core.mv.SCDetection(proxy, bv, thscd1=400, thscd2=130)
    sc = core.mv.SCDetection(sc, fv, thscd1=400, thscd2=130)
    return core.std.CopyFrameProps(rgb, sc, props=["_SceneChangeNext", "_SceneChangePrev"])


def rife_chain(src, engine, k, trt):
    """RIFE at k x source. Originals pass through untouched; only synthesized frames are converted
    RGB -> source YUV (same format, matrix, range, chroma location) and carry the props (incl.
    _MP_IMAGE, so mpv restores colorimetry and HDR metadata) of the source frame they follow.
    The output is always YUV: mpv's vapoursynth bridge cannot take RGB back."""
    seen = []

    def tag(n, f):
        fout = f.copy()
        p = fout.props
        m, r, c = frame_matrix(f.props, f.width), frame_range(f.props), frame_chroma(f.props)
        # Set, never delete: deleting _ColorRange would delete _Range too (R81 alias).
        p["_Matrix"], p["_Range"], p["_ChromaLocation"] = m, r, c
        if not seen:
            seen.append(1)
            write_status(src_props={"matrix": m, "range": r, "chromaloc": c,
                                    "colorspace": f.props.get("_ColorSpace")})
        return fout

    src_m = core.std.ModifyFrame(src, clips=src, selector=tag)
    # No transfer/primaries arguments: RIFE sees the non-linear (gamma or PQ) R'G'B' code values.
    # PQ is perceptual like SDR gamma; linear HDR light would span 5 orders of magnitude.
    rgb = core.resize.Bicubic(src_m, format=vs.RGBH if engine == "trt" else vs.RGBS)
    rgb = scene_tagged(src, rgb)
    if engine == "trt":
        import vsmlrt
        vsmlrt.models_path = TRT_MODELS_DIR
        vsmlrt.convert_model = refuse_build            # never convert or build inside mpv
        vsmlrt.trtexec_path = "/nonexistent/omnideck-no-trtexec-in-mpv"
        cls, pw, ph, scale, _ = trt
        padw, padh = pw - src.width, ph - src.height
        if padw or padh:
            rgb = core.std.AddBorders(rgb, right=padw, bottom=padh)
        backend = vsmlrt.Backend.TRT(fp16=True, num_streams=TRT_STREAMS, output_format=1,
                                     use_cuda_graph=True, static_shape=True,
                                     engine_folder=TRT_ENGINE_DIR, device_id=0)
        out = vsmlrt.RIFE(rgb, multi=k, scale=scale, model=TRT_MODEL, backend=backend)
        if padw or padh:
            out = core.std.Crop(out, right=padw, bottom=padh)
    else:
        out = core.rife.RIFE(rgb, model=NCNN_MODEL, factor_num=k, factor_den=1,
                             gpu_thread=NCNN_GPU_THREAD, uhd=ncnn_class(src.width, src.height) == "uhd",
                             sc=True)
    # offset 0 of each k-cycle is the source frame; keep the synthesized ones
    synth = core.std.SelectEvery(out, cycle=k, offsets=list(range(1, k)))
    src_al = src_m if k == 2 else core.std.Interleave([src_m] * (k - 1))
    # Every converter is created up front, never inside the FrameEval callback: creating a filter
    # there deadlocked VapourSynth R81 on a 3840x2160 HDR10 source (matrix 9, not the default node;
    # found by packaging/interp-bench/prerender.vpy on 2026-12-16).
    convs = {(m, r, c): core.resize.Bicubic(synth, format=src.format.id, matrix=m, range=r,
                                            chromaloc=c)
             for m in MATRICES for r in (0, 1) for c in range(6)}

    def pick(n, f):
        return convs[(frame_matrix(f.props, f.width), frame_range(f.props), frame_chroma(f.props))]

    synth_yuv = core.std.FrameEval(convs[(1, 0, 0)], pick, prop_src=src_al)
    synth_yuv = core.std.CopyFrameProps(synth_yuv, src_al)
    parts = [src] + ([synth_yuv] if k == 2 else
                     [core.std.SelectEvery(synth_yuv, cycle=k - 1, offsets=j) for j in range(k - 1)])
    final = core.std.Interleave(parts)
    return core.std.AssumeFPS(final, fpsnum=rate.numerator * k, fpsden=rate.denominator)


def ai(clip, orig):
    """(node, engine): engine is 'trt', 'ncnn', 'mvtools' or 'passthrough'. clip is the
    display-bounded source; orig the untouched one, which passthrough returns (mpv's GPU dscale
    does the downscale for free; a CPU resize per frame would buy nothing)."""
    w, h = clip.width, clip.height
    reasons = []
    if source >= 59:
        write_status(reason="source-ge-59")
        return orig, "passthrough"
    if not clean_ks() and "f" not in extra:
        # e.g. 24p at 60 or 165 Hz: no integer multiple of the source divides the display rate, so
        # every AI target would judder. CPU smooth (BlockFPS to the full display rate) below.
        reasons.append("no-clean-target")
        status["hint"] = "no judder-free AI target at this display rate"
    forced = extra.get("e") or os.environ.get("OMNIDECK_RIFE_ENGINE")
    engines = [forced] if forced in ("trt", "ncnn") else ["trt", "ncnn"]
    missing = os.environ.get("OMNIDECK_RIFE_FORCE_MISSING") == "1"
    cap_override = os.environ.get("OMNIDECK_RIFE_CAPACITY")
    for engine in (engines if not reasons else []):
        trt = None
        if missing:
            reasons.append("plugin-missing")
            break
        if engine == "trt":
            try:
                trt = trt_lookup(w, h)
            except Exception as e:  # noqa: BLE001 - e.g. a vsmlrt whose API differs: use ncnn
                trt = f"trt-check-failed: {str(e).splitlines()[0][:120] if str(e) else type(e).__name__}"
            if isinstance(trt, str):
                reasons.append(trt)
                continue
            cls = trt[0]
        else:
            if not hasattr(core, "rife"):
                reasons.append("ncnn-plugin-missing")
                continue
            cls = ncnn_class(w, h)
        cap = float(cap_override) if cap_override else CAP[engine].get(cls, 0.0)
        k = pick_k(cap)
        info = dict(engine=engine, model="v4.6", cls=cls, cap=cap, headroom=HEADROOM,
                    src=f"{w}x{h}", src_fps=round(source, 3))
        if trt:
            info.update(shape=f"{trt[1]}x{trt[2]}", scale=trt[3], streams=TRT_STREAMS)
        else:
            info.update(gpu_thread=NCNN_GPU_THREAD)
        if k is None:
            reasons.append(f"no-feasible-target({engine} {cls} cap {cap:g})")
            status.update(info)   # written with the final engine below: an interim one could be read as final
            break   # ncnn is slower than trt everywhere: if trt cannot, ncnn cannot either
        try:
            node = rife_chain(clip, engine, k, trt)
        except Exception as e:  # noqa: BLE001 - e.g. engine deserialize or VRAM; try the next engine
            reasons.append(f"{engine}-init-failed: {str(e).splitlines()[0][:160] if str(e) else type(e).__name__}")
            continue
        target = float(rate) * k
        write_status(**info, k=k, target=round(target, 3), synth_rate=round(target - float(rate), 3),
                     reason=",".join(reasons) or "ok", init_s=round(time.monotonic() - t_start, 3))
        return node, engine
    # No GPU path: CPU smooth for 1088p and below, passthrough above.
    if missing and not reasons:
        reasons.append("plugin-missing")
    if ncnn_class(w, h) in ("qhd", "uhd"):
        write_status(engine="passthrough", target=None, reason=",".join(reasons))
        return orig, "passthrough"
    if not hasattr(core, "mv"):
        # Not "mvtools": the Lua would swap to interpolate-basic.vpy, which needs it just the same.
        write_status(engine="passthrough", target=None, reason=",".join(reasons + ["mvtools-missing"]))
        return orig, "passthrough"
    out, target = blockfps(clip)
    write_status(engine="mvtools" if target else "passthrough", target=round(target, 3) if target else None,
                 reason=",".join(reasons))
    return (out, "mvtools") if target else (orig, "passthrough")


source = float(container_fps or 0)
if source <= 1:
    source = float(clip.fps) if clip.fps.denominator else 0
if source <= 1:
    # No safe cadence assumption: leave unknown-rate content alone.
    write_status(reason="unknown-fps")
    clip.set_output()
else:
    rate = Fraction(source).limit_denominator(1001)
    clip = core.std.AssumeFPS(clip, fpsnum=rate.numerator, fpsden=rate.denominator)
    orig = clip
    # Interpolate at most at display size: a 4K film on a 1080p panel is interpolated at 1080p.
    # Done in YUV, before any RGB conversion (RIFE cost and PCIe traffic scale with pixels).
    if "d" in extra:
        bound_w, bound_h = (int(x) for x in extra["d"].split("x"))
        factor = min(1.0, bound_w / clip.width, bound_h / clip.height)
        width = max(4, int(clip.width * factor) // 4 * 4)
        height = max(4, int(clip.height * factor) // 4 * 4)
        if factor < 1.0 and (width, height) != (clip.width, clip.height):
            clip = core.resize.Spline36(clip, width=width, height=height)
    out, engine = ai(clip, orig)
    fault_after = os.environ.get("OMNIDECK_RIFE_FAULT_AFTER")
    if fault_after and engine in ("trt", "ncnn"):
        def _fault(n, base=out, after=int(fault_after)):
            if n >= after:
                raise RuntimeError("OMNIDECK_RIFE_FAULT_AFTER test fault")
            return base
        out = core.std.FrameEval(out, _fault)
    out.set_output()
