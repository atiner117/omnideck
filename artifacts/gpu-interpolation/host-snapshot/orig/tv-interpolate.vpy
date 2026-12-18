# r2d2 TV interpolation: no CPU upscaling; retain source cadence and bit depth.
import os
import re
from fractions import Fraction
import vapoursynth as vs

core = vs.core
clip = video_in
options = user_data.decode() if isinstance(user_data, bytes) else user_data
quality, mode = options.split("-", 1)
# 2026-12-15: TCL QM8L. mode = <1080p|1440p|4k><hz>, e.g. 4k144, 4k60, 1080p288, 1080p144.
parsed = re.fullmatch(r"(1080p|1440p|4k)(\d+)", mode)
if quality not in ("smooth", "ultra") or not parsed:
    raise ValueError("Expected smooth|ultra-<1080p|1440p|4k><hz>")
res, hz = parsed.group(1), int(parsed.group(2))

source = float(container_fps or 0)
if source <= 1:
    source = float(clip.fps) if clip.fps.denominator else 0
if source <= 1:
    # No safe cadence assumption: leave unknown-rate content alone.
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

    # Targets (CPU optical flow): 1080p/1440p smooth = refresh (288 -> 144), ultra = half of that;
    # 4K halves again above 60 (4k144 -> 72, 4k120 -> 60) to stay in the old 4k60 cost class.
    # 24p sources land on clean multiples (x6 / x3) of the 144 Hz modes.
    nominal = hz if hz <= 144 else hz // 2
    if res == "4k" and nominal > 60:
        nominal //= 2
    if quality == "ultra" and nominal > 72:
        nominal //= 2
    fractional = any(abs(source - n / 1.001) < .005 for n in (24, 30, 48, 60))
    target = Fraction(nominal * 1000, 1001) if fractional else Fraction(nominal, 1)
    if quality == "ultra":
        # Guard optical-flow cost on high-resolution sources, as in OmniDeck's template.
        budget = (os.cpu_count() or 1) * 12_000_000
        ceiling = Fraction(budget, width * height)
        target = min(target, ceiling).limit_denominator(1001)

    if source >= 59 or float(target) < source * 2 - .01:
        clip.set_output()
    else:
        sup = core.mv.Super(clip, pel=2, sharp=2)
        backward = core.mv.Analyse(sup, isb=True, delta=1, blksize=16, overlap=8, search=3, searchparam=4)
        forward = core.mv.Analyse(sup, isb=False, delta=1, blksize=16, overlap=8, search=3, searchparam=4)
        args = dict(num=target.numerator, den=target.denominator, thscd1=400, thscd2=130)
        if quality == "smooth":
            out = core.mv.BlockFPS(clip, sup, backward, forward, mode=3, **args)
        else:
            out = core.mv.FlowFPS(clip, sup, backward, forward, **args)
        out.set_output()
