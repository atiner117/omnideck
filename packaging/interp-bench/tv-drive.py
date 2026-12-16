#!/usr/bin/env python3
"""OmniDeck interp-bench: drive one standalone mpv through a scenario (tickets 04-06).

Starts its own mpv with the shim's config dir (so tv-toggles.lua / llm-guard.lua / tv-interpolate.vpy
apply as in a cast), sets the interpolation mode, engine and scaler through tv-toggles' script
messages, then runs a scenario and prints one JSON result. It only ever kills the mpv it started.

  --tv      on the TV (DISPLAY=:0, gamescope WSI env, fullscreen): needs approval D6
  default   headless (--vo=null --ao=null): no display touched

Scenarios:
  measure  run measure-mpv.sh for --secs (60 s window after a 10 s skip)
  seek     5 relative seeks within 10 s; then count VS re-inits and vf commands, check the
           filter is back and est-vf-fps recovers
  pause    pause, cycle F4 twice while paused (refresh seeks), check vf settles; unpause
  status   only wait for the filter status and print it

Safety: refuses to start when another mpv is playing (shim cast), and a watcher kills our mpv
if one starts playing during the run. Never reads mpv's `path` property.
"""
import argparse
import json
import os
import re
import socket
import subprocess
import sys
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
CONF = os.path.expanduser("~/.config/jellyfin-mpv-shim")
CLIPS = os.path.expanduser("~/Videos/interp-test")


class Ipc:
    def __init__(self, path):
        self.s = socket.socket(socket.AF_UNIX)
        self.s.connect(path)
        self.buf = b""
        self.rid = 0
        self.events = []
        self.lock = threading.Lock()

    def _read_until(self, rid, timeout=5.0):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            while b"\n" in self.buf:
                line, self.buf = self.buf.split(b"\n", 1)
                try:
                    msg = json.loads(line)
                except ValueError:
                    continue
                if "event" in msg:
                    msg["t"] = time.monotonic()
                    self.events.append(msg)
                elif msg.get("request_id") == rid:
                    return msg
            self.s.settimeout(max(0.01, end - time.monotonic()))
            try:
                chunk = self.s.recv(65536)
            except socket.timeout:
                break
            if not chunk:
                raise ConnectionError("mpv closed the socket")
            self.buf += chunk
        return None

    def cmd(self, *args):
        with self.lock:
            self.rid += 1
            self.s.sendall(json.dumps({"command": list(args), "request_id": self.rid}).encode() + b"\n")
            return self._read_until(self.rid)

    def get(self, prop, default=None):
        assert prop != "path"
        r = self.cmd("get_property", prop)
        return r["data"] if r and r.get("error") == "success" else default

    def pump(self, secs):
        end = time.monotonic() + secs
        while time.monotonic() < end:
            self.get("pid")
            time.sleep(0.1)


def foreign_busy(own):
    """Return a description when an mpv other than `own` is playing (not idle)."""
    out = subprocess.run(["pgrep", "-x", "mpv"], capture_output=True, text=True).stdout.split()
    for pid in out:
        if own and pid == str(own):
            continue
        try:
            argv = open(f"/proc/{pid}/cmdline", "rb").read().split(b"\0")
        except OSError:
            continue
        sock = next((a.split(b"=", 1)[1].decode() for a in argv if a.startswith(b"--input-ipc-server=")), None)
        if not sock or not os.path.exists(sock):
            return f"mpv {pid} without socket"
        try:
            c = Ipc(sock)
            idle = c.get("idle-active")
            c.s.close()
        except OSError:
            return f"mpv {pid} not answering"
        if idle is not True:
            return f"mpv {pid} is playing"
    return None


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--clip", required=True)
    ap.add_argument("--label", required=True)
    ap.add_argument("--tv", action="store_true")
    ap.add_argument("--interp", default="smooth", choices=("off", "smooth", "ai", "ultra"))
    ap.add_argument("--engine", choices=("trt", "ncnn"))
    ap.add_argument("--force-hz", type=int)
    ap.add_argument("--scale")
    ap.add_argument("--env", action="append", default=[], help="K=V for the mpv process")
    ap.add_argument("--scenario", default="status", choices=("status", "measure", "seek", "pause"))
    ap.add_argument("--secs", type=int, default=60)
    ap.add_argument("--start", type=float, default=0)
    ap.add_argument("--length", type=float, default=100)
    ap.add_argument("--out", default=os.path.join(HERE, "results"))
    ap.add_argument("--shot", action="store_true", help="window screenshots (with OSD) after the mode "
                    "switch and of F9 at the end")
    a = ap.parse_args()
    os.makedirs(a.out, exist_ok=True)
    busy = foreign_busy(None)
    if busy:
        print(json.dumps({"label": a.label, "abort": f"TV busy: {busy}"}))
        return 10
    sock = os.path.join(os.environ.get("XDG_RUNTIME_DIR", "/tmp"), f"interp-drive-{os.getpid()}.sock")
    env = dict(os.environ)
    for kv in a.env:
        k, v = kv.split("=", 1)
        env[k] = v
    args = ["mpv", "--player-operation-mode=cplayer", f"--config-dir={CONF}", f"--input-ipc-server={sock}",
            f"--start={a.start}", f"--length={a.length}", f"--log-file={a.out}/{a.label}.mpv.log"]
    if a.tv:
        env.update(DISPLAY=":0", WAYLAND_DISPLAY="gamescope-0", GAMESCOPE_WAYLAND_DISPLAY="gamescope-0",
                   ENABLE_GAMESCOPE_WSI="1")
        args.append("--fullscreen")
    else:
        args += ["--vo=null", "--ao=null"]
    args.append(os.path.join(CLIPS, a.clip))
    p = subprocess.Popen(args, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    res = {"label": a.label, "clip": a.clip, "tv": a.tv, "interp": a.interp, "engine": a.engine,
           "scale": a.scale, "env": a.env, "mpv_pid": p.pid, "date": time.strftime("%Y-%m-%dT%H:%M:%S%z")}
    stop = threading.Event()

    def watcher():
        while not stop.wait(1):
            b = foreign_busy(p.pid)
            if b:
                res["killed_by_watcher"] = b
                p.terminate()
                return
    threading.Thread(target=watcher, daemon=True).start()
    try:
        for _ in range(100):
            if os.path.exists(sock):
                break
            time.sleep(0.1)
        ipc = Ipc(sock)
        ipc.cmd("observe_property", 1, "vf")
        # tv-toggles appends its default (smooth) on file-loaded
        for _ in range(100):
            if any(v.get("label") == "tvinterp" for v in (ipc.get("vf") or [])):
                break
            time.sleep(0.1)
        if a.engine:
            ipc.cmd("script-message", "tv-ai-engine", a.engine)
        if a.force_hz:
            ipc.cmd("script-message", "tv-ai-force", str(a.force_hz))
        if a.scale:
            ipc.cmd("script-message", "tv-scale", a.scale)
        t_switch = time.monotonic()
        if a.interp != "smooth":
            ipc.cmd("script-message", "tv-interp", a.interp)
        state = None
        for _ in range(200):
            state = ipc.get("user-data/tv-toggles") or {}
            if a.interp == "off" or state.get("engine"):
                break
            time.sleep(0.1)
        res["status_after_s"] = round(time.monotonic() - t_switch, 2)
        if a.shot:
            # the mode OSD (4 s) is up now; a window screenshot includes it
            time.sleep(0.8)
            ipc.cmd("screenshot-to-file", os.path.join(a.out, f"{a.label}-osd.png"), "window")
        res["toggles"] = state
        res["vf"] = [{"label": v.get("label"), "ud": v.get("params", {}).get("user-data")} for v in ipc.get("vf") or []]
        st_path = os.path.join(os.environ.get("XDG_RUNTIME_DIR", "/tmp"), "omnideck-interp-status.json")
        try:
            st = json.load(open(st_path))
            res["vpy_status"] = st if st.get("pid") == p.pid else {"stale_pid": st.get("pid")}
        except (OSError, ValueError):
            res["vpy_status"] = None
        if a.scenario == "measure":
            r = subprocess.run([os.path.join(HERE, "measure-mpv.sh"), sock, a.label, str(a.secs)],
                               env=dict(os.environ, OUT_DIR=a.out), capture_output=True, text=True)
            res["measure_rc"] = r.returncode
            res["summary"] = dict(l.split("=", 1) for l in r.stdout.splitlines() if "=" in l and not l.startswith("vf="))
        elif a.scenario == "seek":
            ipc.pump(12)                                     # past warm-up
            ipc.events.clear()
            seeks = [8, -4, 10, 6, -8]
            t0 = time.monotonic()
            for s in seeks:
                ipc.cmd("seek", s, "relative")
                ipc.pump(2.0)
            t_seeks = time.monotonic() - t0
            ipc.pump(12)
            ev = ipc.events
            restarts = [e["t"] for e in ev if e.get("event") == "playback-restart"]
            seek_t = [e["t"] for e in ev if e.get("event") == "seek"]
            lat = []
            for st_ in seek_t:
                nxt = [r for r in restarts if r >= st_]
                if nxt:
                    lat.append(round((nxt[0] - st_) * 1000))
            res["seek"] = {"seeks": len(seeks), "window_s": round(t_seeks, 1), "seek_events": len(seek_t),
                           "restart_events": len(restarts), "seek_to_restart_ms": lat,
                           "vf_changes": sum(1 for e in ev if e.get("event") == "property-change" and e.get("name") == "vf")}
            res["after"] = {"vf": [v.get("params", {}).get("user-data") for v in ipc.get("vf") or []],
                            "est_vf_fps": ipc.get("estimated-vf-fps"), "toggles": ipc.get("user-data/tv-toggles"),
                            "drops": ipc.get("frame-drop-count")}
        elif a.scenario == "pause":
            ipc.pump(6)
            ipc.cmd("set_property", "pause", True)
            ipc.pump(1)
            ipc.events.clear()
            nxt = {"smooth": "ultra", "ai": "smooth", "ultra": "smooth", "off": "smooth"}[a.interp]
            ipc.cmd("script-message", "tv-interp", nxt)
            ipc.pump(4)
            ipc.cmd("script-message", "tv-interp", a.interp)
            ipc.pump(10)
            ev = ipc.events
            res["pause"] = {"vf_changes_14s": sum(1 for e in ev if e.get("event") == "property-change" and e.get("name") == "vf"),
                            "seek_events": sum(1 for e in ev if e.get("event") == "seek"),
                            "vf_after": [v.get("params", {}).get("user-data") for v in ipc.get("vf") or []]}
            ipc.events.clear()
            ipc.pump(3)
            res["pause"]["vf_changes_last_3s"] = sum(1 for e in ipc.events if e.get("event") == "property-change" and e.get("name") == "vf")
            ipc.cmd("set_property", "pause", False)
            t = ipc.get("time-pos")
            ipc.pump(3)
            res["pause"]["advancing_after_unpause"] = (ipc.get("time-pos") or 0) > (t or 0) + 1
            res["pause"]["toggles"] = ipc.get("user-data/tv-toggles")
        res["final_toggles"] = ipc.get("user-data/tv-toggles")
        if a.shot:
            ipc.cmd("keypress", "F9")
            ipc.pump(1.0)
            ipc.cmd("screenshot-to-file", os.path.join(a.out, f"{a.label}-f9.png"), "window")
    except Exception as e:  # noqa: BLE001 - always report and clean up
        res["error"] = f"{type(e).__name__}: {e}"
    finally:
        stop.set()
        if p.poll() is None:
            p.terminate()
            try:
                p.wait(5)
            except subprocess.TimeoutExpired:
                p.kill()
        try:
            os.unlink(sock)
        except OSError:
            pass
    log = os.path.join(a.out, f"{a.label}.mpv.log")
    try:
        text = open(log, errors="replace").read()
        res["log"] = {"vs_inits": len(re.findall(r"\[vapoursynth\] initializing", text)),
                      "vf_errors": len(re.findall(r"\]\[e\]\[(vapoursynth|vf|lavfi)\]", text)),
                      "script_errors": len(re.findall(r"\]\[e\]\[tv_toggles", text)),
                      "tv_toggles_instances": sorted(set(re.findall(r"\]\[\w\]\[(tv_toggles\w*)\]", text)))}
    except OSError:
        pass
    print(json.dumps(res))
    return 0


if __name__ == "__main__":
    sys.exit(main())
