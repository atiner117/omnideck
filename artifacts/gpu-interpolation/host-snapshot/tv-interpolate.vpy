# r2d2 TV interpolation: no CPU upscaling; retain source cadence and bit depth.
#
# user-data: <quality>-<mode>[-e<trt|ncnn>][-t<hz>][-f<hz>]
#   quality  smooth (CPU MVTools BlockFPS) | ultra (CPU FlowFPS) | ai (GPU RIFE v4.6)
#   mode     <1080p|1440p|4k><hz>, e.g. 1080p288
#   -e       ai only: use this engine and no other (tv-toggles' VRAM preflight sends -encnn)
#   -t<hz>   ai only: cap the nominal target at <hz>
#   -f<hz>   ai only, drills: force this nominal target and ignore capacity
# ai engines, in order: TensorRT via vsmlrt (pre-built engines only), RIFE ncnn/Vulkan, then the
# CPU smooth path (fhd and below) or passthrough. The script never fails the filter for a missing
# plugin, engine or infeasible target. It writes $XDG_RUNTIME_DIR/omnideck-interp-status.json.
# Spec: omnideck artifacts/gpu-interpolation (index.md sections 5, 6, 9; tickets 03 and 08).
# Test-only env: OMNIDECK_RIFE_FORCE_MISSING=1 (no GPU engine), OMNIDECK_RIFE_ENGINE=trt|ncnn,
# OMNIDECK_RIFE_CAPACITY=<synth/s>, OMNIDECK_TRT_ENGINE_DIR=<dir>, OMNIDECK_RIFE_FAULT_AFTER=<n>.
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
    the core autoloads libvstrt.so each time. Once TRT has run, unloading and reloading
    libnvinfer_plugin.so.11 segfaults mpv inside libnvinfer during the plugin's initializer
    (r2d2, TRT 11.5.0.63, 2026-12-16: coredumps on the first seek after an `ai` run). Pinning the
    libraries (ctypes never dlcloses, RTLD_NODELETE makes it explicit) means they initialise once.
    """
    if not hasattr(core, "trt"):
        return
    import ctypes
    flags = os.RTLD_NOW | os.RTLD_GLOBAL | getattr(os, "RTLD_NODELETE", 0x1000)
    for lib in (core.trt.plugin_path, "libnvinfer_plugin.so.11", "libnvinfer.so.11"):
        try:
            ctypes.CDLL(lib, mode=flags)
        except OSError:
            pass


pin_trt_libraries()
clip = video_in
options = user_data.decode() if isinstance(user_data, bytes) else user_data
quality, mode = options.split("-", 1)
mode, *extras = mode.split("-")
# 2026-12-15: TCL QM8L. mode = <1080p|1440p|4k><hz>, e.g. 4k144, 4k60, 1080p288, 1080p144.
parsed = re.fullmatch(r"(1080p|1440p|4k)(\d+)", mode)
if (quality not in ("smooth", "ultra", "ai") or not parsed
        or not all(re.fullmatch(r"e(trt|ncnn)|[tf]\d+", x) for x in extras)):
    raise ValueError("Expected smooth|ultra|ai-<1080p|1440p|4k><hz>[-e<trt|ncnn>][-t<hz>][-f<hz>]")
res, hz = parsed.group(1), int(parsed.group(2))
extra = {x[0]: x[1:] for x in extras}

# ---- ai constants: the one place for capacity and VRAM need --------------------------------------
# Headless synthesized frames/s for RIFE v4.6 on r2d2 (RTX 3090, driver 620.85.02, VS R81), measured
# 2026-12-16; artifacts/gpu-interpolation/measurements.md:
#   ncnn: "Headless RIFE (ncnn)", gpu_thread=1 rows (qhd/uhd not measured at G=1: estimates).
#   trt:  "TensorRT fp16, installed packages", num_streams=2 rows (fhd = the 68 s soak).
CAP = {"trt": {"sd": 316.14, "fhd": 146.27, "uhd": 37.91},
       "ncnn": {"sd": 66.06, "fhd": 34.28, "qhd": 19.0, "uhd": 8.0}}
HEADROOM = 0.7  # spec 6: synthesized rate S <= 0.7 x CAP (VO + gamescope take ~20 % of the GPU at 288 Hz)
# VRAM need (MiB) = peak delta + 1 GiB, rounded up; same sources. tv-toggles.lua parses this line.
NEED_MIB_SPEC = "trt:sd=3072,fhd=4096,uhd=11264;ncnn:sd=2048,fhd=2048,qhd=3072,uhd=5120"
NCNN_MODEL, NCNN_GPU_THREAD = 23, 1  # v4.6. gpu_thread >= 2 faults the GPU (Xid 13): never raise it.
TRT_MODEL, TRT_STREAMS = 46, 2       # vsmlrt.RIFEModel.v4_6, fp16, RGBH in/out, CUDA graphs
# Pre-built static engines (trt-build.py, offline): (class, padded width, padded height, RIFE scale).
TRT_SHAPES = (("sd", 1280, 736, 1.0), ("fhd", 1920, 1088, 1.0), ("uhd", 3840, 2176, 0.5))
TRT_ENGINE_DIR = os.environ.get("OMNIDECK_TRT_ENGINE_DIR") or os.path.expanduser("~/.cache/omnideck-trt")
TRT_MODELS_DIR = os.path.expanduser("~/.local/share/omnideck-trt/models")
# --------------------------------------------------------------------------------------------------

t_start = time.monotonic()
status = {"pid": os.getpid(), "time": time.time(), "quality": quality, "mode": mode,
          "options": options, "engine": "passthrough", "reason": None}


def write_status(**kw):
    status.update(kw)
    try:
        run = os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}"
        path = os.path.join(run, "omnideck-interp-status.json")
        tmp = f"{path}.{os.getpid()}.tmp"
        with open(tmp, "w") as f:
            json.dump(status, f)
        os.replace(tmp, path)
    except Exception:  # noqa: BLE001 - status is informational; never fail the filter for it
        pass


def cpu_target(q):
    # Targets (CPU optical flow): 1080p/1440p smooth = refresh (288 -> 144), ultra = half of that;
    # 4K halves again above 60 (4k144 -> 72, 4k120 -> 60) to stay in the old 4k60 cost class.
    # 24p sources land on clean multiples (x6 / x3) of the 144 Hz modes.
    nominal = hz if hz <= 144 else hz // 2
    if res == "4k" and nominal > 60:
        nominal //= 2
    if q == "ultra" and nominal > 72:
        nominal //= 2
    target = Fraction(nominal * 1000, 1001) if fractional else Fraction(nominal, 1)
    if q == "ultra":
        # Guard optical-flow cost on high-resolution sources, as in OmniDeck's template.
        budget = (os.cpu_count() or 1) * 12_000_000
        ceiling = Fraction(budget, width * height)
        target = min(target, ceiling).limit_denominator(1001)
    return target


def mvtools(clip, q):
    target = cpu_target(q)
    if source >= 59 or float(target) < source * 2 - .01:
        return clip, target, False
    sup = core.mv.Super(clip, pel=2, sharp=2)
    backward = core.mv.Analyse(sup, isb=True, delta=1, blksize=16, overlap=8, search=3, searchparam=4)
    forward = core.mv.Analyse(sup, isb=False, delta=1, blksize=16, overlap=8, search=3, searchparam=4)
    args = dict(num=target.numerator, den=target.denominator, thscd1=400, thscd2=130)
    if q == "smooth":
        out = core.mv.BlockFPS(clip, sup, backward, forward, mode=3, **args)
    else:
        out = core.mv.FlowFPS(clip, sup, backward, forward, **args)
    return out, target, True


# ---- ai helpers -----------------------------------------------------------------------------------
# mpv sets _ColorSpace (AVCOL_SPC numbering: 1 709, 5/6 601, 9 2020ncl), the legacy _ColorRange
# (0 full, 1 limited) and _ChromaLocation, but never _Matrix. R81 renames _ColorRange to _Range and
# inverts it (0 limited, 1 full, the zimg numbering): never pass a _ColorRange value to range=.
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


def clean_ks():
    """Integer multipliers k >= 2 whose target k x source divides the display rate and stays within
    the nominal cap (hz, or hz/2 above 144). Judder-free on the display by construction."""
    if source_int is None:
        return []
    cap_hz = hz if hz <= 144 else hz // 2
    return [k for k in range(2, 25) if source_int * k <= cap_hz and hz % (source_int * k) == 0]


def pick_k(cap):
    ks = clean_ks()
    if "f" in extra:
        forced = int(extra["f"])
        return next((k for k in range(2, 25) if source_int and source_int * k == forced), None)
    if "t" in extra:
        ks = [k for k in ks if source_int * k <= int(extra["t"])]
    ok = [k for k in ks if source * (k - 1) <= HEADROOM * cap]
    return max(ok) if ok else None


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


def scene_tagged(src, rgb):
    """_SceneChangeNext/_SceneChangePrev from MVTools on a <= 960 px wide luma proxy."""
    pw = min(960, src.width) // 8 * 8
    ph = max(64, round(src.height * pw / src.width / 2) * 2)
    proxy = core.resize.Bilinear(src, width=pw, height=ph, format=vs.GRAY8)
    sup = core.mv.Super(proxy, pel=1, hpad=16, vpad=16)
    bv = core.mv.Analyse(sup, isb=True, delta=1, blksize=16)
    fv = core.mv.Analyse(sup, isb=False, delta=1, blksize=16)
    sc = core.mv.SCDetection(proxy, bv, thscd1=400, thscd2=130)
    sc = core.mv.SCDetection(sc, fv, thscd1=400, thscd2=130)
    return core.std.CopyFrameProps(rgb, sc, props=["_SceneChangeNext", "_SceneChangePrev"])


def rife_chain(src, engine, k, trt):
    """RIFE at k x source. Originals pass through untouched; only synthesized frames are converted
    RGB -> source YUV (same format, matrix, range, chroma location) and carry the props (incl.
    _MP_IMAGE, so mpv restores colorimetry/HDR metadata) of the source frame they follow."""
    seen = []

    def tag(n, f):
        fout = f.copy()
        p = fout.props
        m, r, c = frame_matrix(f.props, f.width), frame_range(f.props), frame_chroma(f.props)
        # R81 stores mpv's legacy _ColorRange as _Range (same key): never delete _ColorRange here,
        # that deletes _Range too (checked on r2d2 2026-12-16).
        p["_Matrix"], p["_Range"], p["_ChromaLocation"] = m, r, c
        if not seen:
            seen.append(1)
            write_status(src_props={"matrix": m, "range": r, "chromaloc": c,
                                    "colorspace": f.props.get("_ColorSpace")})
        return fout

    src_m = core.std.ModifyFrame(src, clips=src, selector=tag)
    # No transfer/primaries arguments: RIFE sees the non-linear (gamma or PQ) R'G'B' code values.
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
    convs = {}

    def to_yuv(key):
        node = convs.get(key)
        if node is None:
            node = convs.setdefault(key, core.resize.Bicubic(
                synth, format=src.format.id, matrix=key[0], range=key[1], chromaloc=key[2]))
        return node

    def pick(n, f):
        return to_yuv((frame_matrix(f.props, f.width), frame_range(f.props), frame_chroma(f.props)))

    synth_yuv = core.std.FrameEval(to_yuv((1, 0, 0)), pick, prop_src=src_al)
    synth_yuv = core.std.CopyFrameProps(synth_yuv, src_al)
    parts = [src] + ([synth_yuv] if k == 2 else
                     [core.std.SelectEvery(synth_yuv, cycle=k - 1, offsets=j) for j in range(k - 1)])
    final = core.std.Interleave(parts)
    return core.std.AssumeFPS(final, fpsnum=rate.numerator * k, fpsden=rate.denominator)


def ai(clip):
    """(node, engine) for quality ai; engine is 'trt', 'ncnn', 'mvtools' or 'passthrough'."""
    w, h = clip.width, clip.height
    reasons = []
    if source >= 59:
        write_status(reason="source-ge-59")
        return clip, "passthrough"
    if not clean_ks() and "f" not in extra:
        # e.g. 24p at 4k60: no integer multiple of the source divides 60. Leave it to the TV's MEMC.
        if hz <= 60 or ncnn_class(w, h) in ("qhd", "uhd"):
            write_status(reason="no-clean-target", hint="use the TV's motion smoothing")
            return clip, "passthrough"
        reasons.append("no-clean-target")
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
            except Exception as e:  # noqa: BLE001
                trt = f"trt-check-failed: {e}"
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
            write_status(**info)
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
    # No GPU path: CPU smooth for fhd and below, passthrough above (spec 6/9).
    if missing and not reasons:
        reasons.append("plugin-missing")
    if ncnn_class(w, h) in ("qhd", "uhd"):
        write_status(engine="passthrough", reason=",".join(reasons))
        return clip, "passthrough"
    out, target, active = mvtools(clip, "smooth")
    write_status(engine="mvtools" if active else "passthrough", target=round(float(target), 3) if active else None,
                 reason=",".join(reasons))
    return out, "mvtools"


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
    bound_w, bound_h = {"1080p": (1920, 1080), "1440p": (2560, 1440), "4k": (3840, 2160)}[res]
    factor = min(1.0, bound_w / clip.width, bound_h / clip.height)
    width = max(4, int(clip.width * factor) // 4 * 4)
    height = max(4, int(clip.height * factor) // 4 * 4)
    if (width, height) != (clip.width, clip.height):
        clip = core.resize.Spline36(clip, width=width, height=height)
    fractional = any(abs(source - n / 1.001) < .005 for n in (24, 30, 48, 60))
    # integer source rate (24 for 23.976) for the clean-multiple rule; None for odd rates
    source_int = round(source * 1.001) if fractional else round(source)
    if abs(source_int / (1.001 if fractional else 1) - source) > .01:
        source_int = None

    if quality == "ai":
        out, engine = ai(clip)
        fault_after = os.environ.get("OMNIDECK_RIFE_FAULT_AFTER")
        if fault_after and engine in ("trt", "ncnn"):
            def _fault(n, base=out, after=int(fault_after)):
                if n >= after:
                    raise RuntimeError("OMNIDECK_RIFE_FAULT_AFTER test fault")
                return base
            out = core.std.FrameEval(out, _fault)
        out.set_output()
    else:
        out, target, active = mvtools(clip, quality)
        write_status(engine="mvtools" if active else "passthrough",
                     target=round(float(target), 3) if active else None, src=f"{width}x{height}",
                     src_fps=round(source, 3), reason=None if active else "no-gain")
        out.set_output()
