# OmniDeck interp-bench: OFFLINE RIFE interpolation, run inside `mpv --o=...` (encode mode).
#
# mpv decodes the file and feeds frames in as `video_in` (no VapourSynth source plugin needed);
# this script interpolates with RIFE on TensorRT and hands YUV back to mpv's encoder. Offline means
# no real-time budget: a heavy model at k x source with no drops. Engines are built here on first
# use (trtexec, minutes), unlike interpolate-rife.vpy which refuses to build inside a player.
#
# Environment:
#   PRERENDER_K      integer multiplier (default 6: 23.976 -> 143.86)
#   PRERENDER_MODEL  vsmlrt.RIFEModel value (default 4262 = v4.26_heavy)
#   PRERENDER_SCALE  flow scale (default 1.0, 0.5 above 2560 px wide: vsmlrt's 4K advice)
#   PRERENDER_STREAMS TensorRT streams (default 2)
#
# Colour: RIFE runs on non-linear R'G'B' (gamma or PQ code values), like the live path. Source
# frames pass through untouched (only lifted to 10 bit); synthesized frames go back to the source
# matrix/range/chroma location and carry the props of the source frame they follow (incl.
# _MP_IMAGE, so mpv keeps colorimetry and HDR10 metadata for the encoder).
import os
import shutil
import warnings
from fractions import Fraction

import vapoursynth as vs

core = vs.core
warnings.filterwarnings("ignore", message=".*_ColorRange.*", category=DeprecationWarning)

import vsmlrt  # noqa: E402

K = int(os.environ.get("PRERENDER_K", "6"))
MODEL = vsmlrt.RIFEModel(int(os.environ.get("PRERENDER_MODEL", "4262")))
STREAMS = int(os.environ.get("PRERENDER_STREAMS", "2"))
_cache = os.environ.get("XDG_CACHE_HOME") or os.path.expanduser("~/.cache")
_data = os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share")
ENGINE_DIR = os.environ.get("OMNIDECK_TRT_ENGINE_DIR") or os.path.join(_cache, "omnideck-trt")
vsmlrt.models_path = os.path.join(_data, "omnideck-trt", "models")
if shutil.which("trtexec"):
    vsmlrt.trtexec_path = shutil.which("trtexec")

src = video_in  # noqa: F821 - injected by mpv
fps = float(container_fps or 0) or float(src.fps)  # noqa: F821
rate = Fraction(fps).limit_denominator(1001)
src = core.std.AssumeFPS(src, fpsnum=rate.numerator, fpsden=rate.denominator)
scale = float(os.environ.get("PRERENDER_SCALE") or (0.5 if src.width > 2560 else 1.0))

MATRICES = (1, 5, 6, 9)


def frame_matrix(p, width):
    for key in ("_Matrix", "_ColorSpace"):
        if p.get(key) in MATRICES:
            return int(p.get(key))
    if p.get("_ColorSpace") == 10:
        return 9
    return 1 if width >= 1280 else 6


def frame_range(p):
    r = p.get("_Range")
    if r in (0, 1):
        return int(r)
    legacy = p.get("_ColorRange")
    return 1 - int(legacy) if legacy in (0, 1) else 0


def tag(n, f):
    fout = f.copy()
    p = fout.props
    # Set, never delete: on R81 _ColorRange aliases _Range.
    p["_Matrix"], p["_Range"] = frame_matrix(f.props, f.width), frame_range(f.props)
    c = f.props.get("_ChromaLocation")
    p["_ChromaLocation"] = int(c) if c in range(6) else 0
    return fout


# Never get_frame() here: mpv only feeds video_in after the script returns (it would deadlock).
# zimg reads _Matrix/_Range/_ChromaLocation from each frame, which tag() sets.
src = core.std.ModifyFrame(src, clips=src, selector=tag)
OUT_FMT = vs.YUV420P10
src10 = src if src.format.id == OUT_FMT else core.resize.Point(src, format=OUT_FMT)

# Scene changes: MVTools with the live path's proxy and thresholds; vsmlrt.RIFE repeats the frame at
# a cut. A plain luma difference (PlaneStats > 0.1) missed most cuts between shots of similar
# brightness: 30 of 43 on three 4K films, every miss confirmed by eye.
# mv.Analyse fetches frames 0 and 1 while it is created. mpv answers any request during init with a
# black dummy, VapourSynth caches it, and the render would start with 2 x k black frames. Two blank
# frames in front take that fetch and are dropped again, so every real frame is analysed.
pw = min(960, src.width) // 8 * 8
ph = max(64, round(src.height * pw / src.width / 2) * 2)
proxy = core.resize.Bilinear(src, width=pw, height=ph, format=vs.GRAY8)
proxy = core.std.BlankClip(proxy, length=2) + proxy
sup = core.mv.Super(proxy, pel=1, hpad=16, vpad=16)
bv = core.mv.Analyse(sup, isb=True, delta=1, blksize=16)
sc = core.mv.SCDetection(proxy, bv, thscd1=400, thscd2=130)[2:]
rgb = core.resize.Bicubic(src, format=vs.RGBH)
rgb = core.std.CopyFrameProps(rgb, sc, props=["_SceneChangeNext"])
mult = int(64 / scale)
padw, padh = -src.width % mult, -src.height % mult
if padw or padh:
    rgb = core.std.AddBorders(rgb, right=padw, bottom=padh)
os.makedirs(ENGINE_DIR, exist_ok=True)
backend = vsmlrt.Backend.TRT(fp16=True, num_streams=STREAMS, output_format=1,
                             use_cuda_graph=os.environ.get("PRERENDER_CUDA_GRAPH", "1") == "1",
                             static_shape=True, engine_folder=ENGINE_DIR, device_id=0)
out = vsmlrt.RIFE(rgb, multi=K, scale=scale, model=MODEL, backend=backend)
if padw or padh:
    out = core.std.Crop(out, right=padw, bottom=padh)

synth = core.std.SelectEvery(out, cycle=K, offsets=list(range(1, K)))
src_al = src10 if K == 2 else core.std.Interleave([src10] * (K - 1))
# Every converter is created here, up front: creating a filter inside the FrameEval callback
# deadlocked VapourSynth R81 (a 4K HDR source needs matrix 9, which the default node is not).
convs = {(m, r, c): core.resize.Bicubic(synth, format=OUT_FMT, matrix=m, range=r, chromaloc=c)
         for m in MATRICES for r in (0, 1) for c in range(6)}


def pick(n, f):
    p = f.props
    return convs[(int(p["_Matrix"]), int(p["_Range"]), int(p["_ChromaLocation"]))]


synth = core.std.FrameEval(convs[(1, 0, 0)], pick, prop_src=src_al)
synth = core.std.CopyFrameProps(synth, src_al)
parts = [src10] + ([synth] if K == 2 else
                   [core.std.SelectEvery(synth, cycle=K - 1, offsets=j) for j in range(K - 1)])
final = core.std.Interleave(parts)
final = core.std.AssumeFPS(final, fpsnum=rate.numerator * K, fpsden=rate.denominator)
final.set_output()
