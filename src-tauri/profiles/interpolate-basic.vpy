# omnideck-generated v1 — basic motion interpolation (MVTools BlockFPS: cheap, robust).
# Delete this first line to take ownership (OmniDeck stops rewriting the file).
# {{TIER_INFO}}
#
# Rate-aware, bit-depth-preserving, display-aware.
import os
import vapoursynth as vs
core = vs.core
clip = video_in

# Display rate, most-authoritative first: OMNIDECK_DISPLAY_FPS env (explicit override,
# also the test hook) > mpv's injected display_fps > the rate OmniDeck baked from the
# session's RandR mode. mpv usually can't inject display_fps at filter init (the VO
# isn't up yet, and --display-fps-override is NOT forwarded here — measured, mpv 0.40)
# and passes 0 — the baked hint is what makes a 165 Hz panel actually get 165 instead
# of the 60 fallback.
try:
    dfps = float(os.environ.get("OMNIDECK_DISPLAY_FPS", "0"))
except ValueError:
    dfps = 0.0
if not dfps > 30:
    dfps = display_fps if display_fps and display_fps > 30 else float("{{DISPLAY_FPS_HINT}}")

# mpv injects the real source rate (container_fps); AssumeFPS is only the fallback for
# streams that don't declare one. MVTools needs a constant declared rate to retime from.
if container_fps and container_fps > 1:
    clip = core.std.AssumeFPS(clip, fpsnum=int(round(container_fps * 1000)), fpsden=1000)
else:
    clip = core.std.AssumeFPS(clip, fpsnum=24000, fpsden=1001)

# mod-4 crop for MVTools block alignment — WITHOUT forcing YUV420P8 (10-bit stays
# 10-bit; MVTools handles high bit depth natively).
w, h = clip.width // 4 * 4, clip.height // 4 * 4
if (w, h) != (clip.width, clip.height):
    clip = core.resize.Bicubic(clip, width=w, height=h)

# Target the panel mpv is actually driving; fall back to 60 when nothing knows it.
target_num, target_den = (int(round(dfps * 1000)), 1000) if dfps > 30 else (60, 1)

src_fps = clip.fps.numerator / clip.fps.denominator if clip.fps.denominator else 0
# mpv aborts when one source frame has to become about 17 or more (VapourSynth R81, mvtools 29: 15 fps
# at 288 Hz, and film at 480 Hz). Half the rate then: still an even part of the display's.
while src_fps and target_num / target_den > 16 * src_fps:
    target_den *= 2
# Up to 1080p the full display rate always fits. A larger picture costs more than a CPU has (measured on
# a 14700K: 4K to 72 Hz ran at 0.6 of real time, and the film stuttered), so it gets
#   * less work per picture: blocks that overlap less, and at 4K whole-pixel steps. Measured against real
#     in-between pictures that costs 1 to 2 dB; larger blocks would cost 5 dB around small moving things.
#   * a rate that fits: half the display's, or a quarter, until the budget (cpu_threads x 38 Mpx/s, at
#     most 800: more threads do not help there) holds. 0 = CPU thread count unknown, no limit.
# Below twice the film's own rate it would buy judder, not smoothness: the film plays as it is.
large = w * h > 1920 * 1200
budget = float("{{SMOOTH_BUDGET_PX}}") if large else 0
while budget > 0 and w * h * target_num / target_den > budget:
    target_den *= 2
if src_fps > 59 or (large and target_num / target_den < 2 * src_fps):
    # Already high-rate — don't double-interpolate (mpv.conf has the same guard).
    clip.set_output()
else:
    pel = 1 if w * h > 2560 * 1600 else 2
    overlap = 4 if large else 8
    sup = core.mv.Super(clip, pel=pel, sharp=2)
    bv = core.mv.Analyse(sup, isb=True, delta=1, blksize=16, overlap=overlap, search=3, searchparam=4)
    fv = core.mv.Analyse(sup, isb=False, delta=1, blksize=16, overlap=overlap, search=3, searchparam=4)
    out = core.mv.BlockFPS(clip, sup, bv, fv, num=target_num, den=target_den,
                           mode=3, thscd1=400, thscd2=130)
    # The MVTools filters fetch pictures 0 and 1 while they are created. mpv has none yet and hands out
    # black ones, VapourSynth keeps them, and they flashed after every skip. Forget them.
    if hasattr(core, "clear_cache"):
        core.clear_cache()
    out.set_output()
