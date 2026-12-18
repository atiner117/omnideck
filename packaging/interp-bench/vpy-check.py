#!/usr/bin/env python3
"""OmniDeck interp-bench: run the host tv-interpolate.vpy headless, the way mpv's vf_vapoursynth does.

Injects the globals mpv sets (video_in, video_in_dw/dh, container_fps, display_fps, user_data) with
mpv-style frame props (_ColorSpace, legacy _ColorRange, _ChromaLocation, a fake _MP_IMAGE blob,
_DurationNum/Den), executes the .vpy, then checks the output (ticket 03 acceptance):
  - output format == input format, output fps (and per-frame durations) == the target
  - every k-th output frame bit-identical to the (display-bounded) source frame
  - synthesized frames carry the source frame's _MP_IMAGE and colour props
  - throughput over --frames output frames, and the status JSON the script wrote
--compare <old.vpy> also runs the old script with the same user_data and compares the md5 of the
first --hash frames (byte-for-byte check for smooth/ultra).

  python3 vpy-check.py ~/.config/jellyfin-mpv-shim/tv-profiles/tv-interpolate.vpy ai-1080p288 --size 1920x1080
  python3 vpy-check.py <vpy> smooth-1080p288 --compare <vpy>.bak-20261216
No display and no mpv. For GPU qualities run it while nothing plays and llm-guard holds the GPU.
"""
import argparse
import hashlib
import json
import os
import sys
import tempfile
import time

import vapoursynth as vs

core = vs.core


def source(w, h, depth, colorspace, length):
    fmt = vs.YUV420P10 if depth == 10 else vs.YUV420P8
    peak = (1 << depth) - 1
    pan = 64
    sw, sh = (w + pan) // 8 * 2, h // 8 * 2
    scale = (peak + 1) // 256
    canvas = core.std.BlankClip(format=fmt, width=sw, height=sh, length=1,
                                color=[40 * scale, 120 * scale, 140 * scale])
    cols, rows = max(1, sw // 8), max(1, sh // 16)
    text = "\n".join("".join(chr(33 + (r * 31 + c * 7) % 90) for c in range(cols)) for r in range(rows))
    pattern = core.resize.Bicubic(core.text.Text(canvas, text), width=w + pan, height=h)
    pattern = core.std.Loop(pattern, times=length)
    crops = [core.std.CropAbs(pattern, width=w, height=h, left=2 * i, top=0) for i in range(pan // 2)]
    src = core.std.FrameEval(crops[0], lambda n: crops[n % len(crops)])
    src = core.text.FrameNum(src, alignment=5, scale=max(2, h // 120))
    src = core.std.AssumeFPS(src, fpsnum=24000, fpsden=1001)

    def mpv_props(n, f):
        fout = f.copy()
        p = fout.props
        p["_ColorSpace"] = colorspace
        p["_ChromaLocation"] = 0
        p["_SARNum"], p["_SARDen"] = 1, 1
        p["_MP_IMAGE"] = f"mp-image-{n}".encode()
        p["_DurationNum"], p["_DurationDen"] = 1001, 24000
        return fout

    import warnings
    with warnings.catch_warnings():
        warnings.simplefilter("ignore", DeprecationWarning)
        src = core.std.SetFrameProps(src, _ColorRange=1)   # mpv: 1 = limited (legacy numbering)
    return core.std.ModifyFrame(src, clips=src, selector=mpv_props)


def run_script(path, clip, user_data, display_fps):
    vs.clear_outputs()
    g = {"video_in": clip, "video_in_dw": clip.width, "video_in_dh": clip.height,
         "container_fps": 24000 / 1001, "display_fps": display_fps,
         "user_data": user_data.encode(), "__file__": path}
    t0 = time.monotonic()
    with open(path) as f:
        exec(compile(f.read(), path, "exec"), g)
    t_init = time.monotonic() - t0
    out = vs.get_output(0)
    return (out.clip if hasattr(out, "clip") else out), t_init


def md5(frame):
    h = hashlib.md5()
    for p in range(frame.format.num_planes):
        h.update(bytes(frame[p]))
    return h.hexdigest()


def same(a, b):
    """True when two frames are bit-identical (byte compare of every plane)."""
    for p in range(a.format.num_planes):
        if bytes(a[p]) != bytes(b[p]):
            return False
    return True


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("vpy")
    ap.add_argument("user_data")
    ap.add_argument("--size", default="1920x1080")
    ap.add_argument("--depth", type=int, choices=(8, 10))
    ap.add_argument("--colorspace", type=int, help="mpv _ColorSpace (default 9 above 1920 wide / 10-bit, else 1)")
    ap.add_argument("--display-fps", type=float, default=287.927)
    ap.add_argument("--frames", type=int, default=480, help="output frames to time")
    ap.add_argument("--hash", type=int, default=24, help="frames to md5 for --compare")
    ap.add_argument("--compare", help="old .vpy to compare output fps/format/md5 against")
    a = ap.parse_args()
    w, h = (int(x) for x in a.size.split("x"))
    depth = a.depth or (10 if w > 1920 else 8)
    cs = a.colorspace if a.colorspace is not None else (9 if (w > 1920 or depth == 10) else 1)
    run_dir = tempfile.mkdtemp(prefix="vpy-check-")
    os.environ["XDG_RUNTIME_DIR"] = run_dir
    src = source(w, h, depth, cs, 4000)
    out, t_init = run_script(a.vpy, src, a.user_data, a.display_fps)
    # host tv-interpolate.vpy writes omnideck-interp-status.json, the repo template a per-pid name
    status_path = os.path.join(run_dir, "omnideck-interp-status.json")
    if not os.path.exists(status_path):
        status_path = os.path.join(run_dir, f"omnideck-interp-status-{os.getpid()}.json")
    res = {"vpy": a.vpy, "user_data": a.user_data, "in": f"{w}x{h} {src.format.name}",
           "out": f"{out.width}x{out.height} {out.format.name}", "out_fps": str(out.fps),
           "same_format": out.format.id == src.format.id, "script_init_s": round(t_init, 3)}
    try:
        with open(status_path) as f:
            st = json.load(f)
    except (OSError, ValueError):
        st = None
    k = (st or {}).get("k")
    # reference for pass-through frames: the source after the script's display-bound downscale
    ref = src
    if (out.width, out.height) != (w, h):
        ref = core.resize.Spline36(src, width=out.width, height=out.height)
    t0 = time.monotonic()
    first = out.get_frame(0)
    res["first_frame_s"] = round(time.monotonic() - t0, 3)
    if k:
        checks = []
        for i in range(3):
            checks.append(same(out.get_frame(i * k), ref.get_frame(i)))
        res["kth_frames_identical"] = checks
        f1, s0 = out.get_frame(1), ref.get_frame(0)
        res["synth_differs"] = not same(f1, s0)
        res["synth_props"] = {key: (f1.props[key].decode() if isinstance(f1.props.get(key), bytes)
                                    else (int(f1.props[key]) if key in f1.props else None))
                              for key in ("_MP_IMAGE", "_Matrix", "_Range", "_ChromaLocation",
                                          "_ColorSpace", "_DurationNum", "_DurationDen")}
    res["frame1_duration"] = [out.get_frame(1).props.get("_DurationNum"), out.get_frame(1).props.get("_DurationDen")]
    t0 = time.monotonic()
    n = 0
    for _ in out.frames(prefetch=16, backlog=32):
        n += 1
        if n >= a.frames:
            break
    wall = time.monotonic() - t0
    res["timed_frames"] = n
    res["out_fps_achieved"] = round(n / wall, 2) if wall else None
    if a.compare:
        hashes = [md5(out.get_frame(i)) for i in range(a.hash)]
        old, _ = run_script(a.compare, src, a.user_data, a.display_fps)
        res["compare"] = {"old_out": f"{old.width}x{old.height} {old.format.name}", "old_fps": str(old.fps),
                          "fps_equal": old.fps == out.fps, "format_equal": old.format.id == out.format.id,
                          "md5_equal_frames": sum(md5(old.get_frame(i)) == hashes[i] for i in range(a.hash)),
                          "md5_frames": a.hash}
    with open(status_path) as f:
        res["status"] = json.load(f)   # re-read: the first frame may have added src_props
    print(json.dumps(res, indent=1))
    return 0


if __name__ == "__main__":
    sys.exit(main())
