#!/usr/bin/env python3
"""OmniDeck interp-bench: build TensorRT RIFE engines offline (ticket 08).

Engines are never built inside mpv. This script builds them ahead of time for fixed, padded
shapes by calling vsmlrt.RIFE() once per (model, shape, fp16) with the same backend settings
rife-bench.py --engine trt uses (static_shape, use_cuda_graph, engine_folder). vsmlrt runs
trtexec when the engine file is missing, so the RIFE() call time is the build time. Then one
frame is requested to check the engine deserializes and runs.

Engine settings that change the file: model, padded shape, fp16, RGBH/RGBS I/O. Runtime-only
settings (num_streams, use_cuda_graph) do not, so one engine serves every stream count.

Run only while nothing plays and llm-guard holds the GPU (README, ticket 08):

  python3 trt-build.py --model 23 72 --size 1920x1080 3840x2160
  python3 trt-build.py --model 23 --size 3840x2160 --uhd 1     # v4.6 at scale 0.5
"""
import argparse
import importlib.util
import json
import os
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location("rife_bench", os.path.join(HERE, "rife-bench.py"))
rb = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(rb)


def build_one(core, vs, a, model, size):
    a.model = model
    a.width, a.height = (int(x) for x in size.lower().split("x"))
    kw = rb.trt_setup(core, a)
    pad_w, pad_h = rb.trt_padding(a)
    shape = (a.width + pad_w, a.height + pad_h)
    before = rb.engine_files(a.engine_dir)
    clip = core.std.BlankClip(format=vs.RGBH if a.rgbh else vs.RGBS, width=shape[0], height=shape[1],
                              length=4, fpsnum=24000, fpsden=1001, color=[0.25, 0.5, 0.75])
    t0 = time.monotonic()
    node = kw["vsmlrt"].RIFE(clip, multi=2, scale=0.5 if a.uhd else 1.0,
                             model=kw["model"], backend=kw["backend"])
    t_build = time.monotonic() - t0
    t1 = time.monotonic()
    node.get_frame(1)                     # a synthesized frame: deserialize + first inference
    t_first = time.monotonic() - t1
    new = sorted(rb.engine_files(a.engine_dir) - before)
    sizes = {f: os.path.getsize(os.path.join(a.engine_dir, f)) for f in new}
    return {
        "date": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "model": model, "model_name": rb.MODELS[model], "source": size, "uhd": int(a.uhd),
        "padded": f"{shape[0]}x{shape[1]}", "fp16": int(a.fp16), "input": "RGBH" if a.rgbh else "RGBS",
        "build_s": round(t_build, 1), "first_frame_s": round(t_first, 3),
        "engines_new": new, "engine_bytes": sizes,
        "reused_existing": not new,
    }


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--model", type=int, nargs="+", default=[23], choices=sorted(rb.TRT_MODELS))
    p.add_argument("--size", nargs="+", default=["1920x1080"], help="source WxH (padded automatically)")
    p.add_argument("--uhd", type=int, choices=(0, 1), default=0, help="scale 0.5 (v4.6 only)")
    p.add_argument("--fp16", type=int, choices=(0, 1), default=1)
    p.add_argument("--rgbh", type=int, choices=(0, 1), default=1)
    p.add_argument("--engine-dir", default=rb.DEFAULT_ENGINE_DIR)
    p.add_argument("--models-dir", default=rb.DEFAULT_MODELS_DIR)
    p.add_argument("--plugin")
    p.add_argument("--vsmlrt")
    p.add_argument("--trtexec")
    p.add_argument("--gpu-id", type=int, default=0)
    p.add_argument("--jsonl", help="append one JSON line per engine to this file")
    a = p.parse_args()
    a.gpu_thread = 1                      # runtime-only; does not change the engine file

    import vapoursynth as vs
    core = vs.core
    out = open(a.jsonl, "a") if a.jsonl else None
    rc = 0
    for model in a.model:
        for size in a.size:
            try:
                rec = build_one(core, vs, a, model, size)
            except Exception as e:  # noqa: BLE001 - one failed shape must not hide the others
                rec = {"model": model, "source": size, "uhd": a.uhd, "fp16": a.fp16, "error": str(e)}
                rc = 1
            print(json.dumps(rec), flush=True)
            if out:
                out.write(json.dumps(rec) + "\n")
                out.flush()
    return rc


if __name__ == "__main__":
    sys.exit(main())
