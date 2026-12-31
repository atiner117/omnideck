#!/usr/bin/env python3
"""OmniDeck interp-bench: headless drills for the toggles scripts' mode/seek logic (review fixes).

One standalone mpv (--vo=null --ao=null, its own IPC socket) per drill, with the same safety as
tv-drive.py: refuses to start while another mpv plays, a watcher kills OUR mpv if a cast starts, and
only our PID is ever terminated. Prints one JSON object per drill.

Flavors:
  host (default)  the TV machine's own tv-toggles.lua: the shim's config dir (tv-toggles.lua + llm-guard.lua
                  autoload), user-data/tv-toggles, `tv-interp`, label tvinterp; starts in smooth.
  repo            OmniDeck's generated set: `--no-config --include=<profile-dir>/mpv.conf` (which
                  scripts-appends omnideck-toggles.lua, as media_play launches it),
                  user-data/omnideck-toggles, `omnideck-interp`, label omniinterp; starts off.

Drills:
  f4cycle   OMNIDECK_RIFE_FORCE_MISSING=1: F4 x8. Every ai press falls back to CPU smooth, and the
            next press must still reach ultra (selected vs running mode).
  fallback  OMNIDECK_RIFE_FORCE_MISSING=1: select ai, wait for the fallback, then 3 seeks. The chain
            must stay CPU smooth and no new ai status may appear (RIFE never re-runs).
  seeks     smooth: two relative seeks 1 s apart, then pause, seek, unpause. repo: the script leaves
            the chain alone (its fps filter keeps the sync). host: both seeks healed (entry removed
            and re-added twice), healed on unpause, no vf churn while paused.
  ai        GPU (run it inside `llm-guard acquire bench`): select ai, wait for the engine, seek, and
            check the script re-read the status the re-created .vpy wrote (repo flavor only).

  python3 toggles-drill.py f4cycle --out results/
  python3 toggles-drill.py f4cycle --flavor repo --profile-dir ~/build/x/omnideck/mpv-profiles
f4cycle/fallback/seeks are CPU only (the GPU path is forced missing); nvidia-smi is queried by the
preflight, bounded by `timeout 2`.
"""
import argparse
import importlib.util
import json
import os
import re
import subprocess
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("tv_drive", os.path.join(HERE, "tv-drive.py"))
tv_drive = importlib.util.module_from_spec(spec)
spec.loader.exec_module(tv_drive)
Ipc, foreign_busy, CONF, CLIPS = tv_drive.Ipc, tv_drive.foreign_busy, tv_drive.CONF, tv_drive.CLIPS
RUNDIR = os.environ.get("XDG_RUNTIME_DIR", "/tmp")

FLAVORS = {
    "host": dict(key="user-data/tv-toggles", msg="tv-interp", label="tvinterp", script_name="tv_toggles",
                 start_mode="smooth"),
    "repo": dict(key="user-data/omnideck-toggles", msg="omnideck-interp", label="omniinterp",
                 script_name="omnideck_toggles", start_mode="off"),
}


class Run:
    def __init__(self, a, label, env, extra_args=()):
        self.f = FLAVORS[a.flavor]
        self.flavor = a.flavor
        self.sock = os.path.join(RUNDIR, f"toggles-drill-{os.getpid()}.sock")
        e = dict(os.environ)
        e.update(env)
        self.log = os.path.join(a.out, f"{label}.mpv.log")
        args = ["mpv", "--player-operation-mode=cplayer"]
        if a.flavor == "repo":
            args += ["--no-config", f"--include={os.path.join(a.profile_dir, 'mpv.conf')}"]
        else:
            args.append(f"--config-dir={CONF}")
        args += [f"--input-ipc-server={self.sock}", f"--start={a.start}", "--length=900",
                 f"--log-file={self.log}", "--vo=null", "--ao=null", *extra_args]
        if a.script:   # baseline runs: only this toggles script (no autoload, so no llm-guard.lua either)
            args += ["--load-scripts=no", f"--script={a.script}"]
        args.append(os.path.join(CLIPS, a.clip))
        self.p = subprocess.Popen(args, env=e, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.killed_by = None
        self.stop = threading.Event()
        threading.Thread(target=self._watch, daemon=True).start()
        for _ in range(100):
            if os.path.exists(self.sock):
                break
            time.sleep(0.1)
        self.ipc = Ipc(self.sock)
        self.ipc.cmd("observe_property", 1, "vf")
        for _ in range(100):   # playing (and, for the host, its default smooth entry appended)
            if self.ipc.get("time-pos") is not None and (a.flavor == "repo" or self.chain()):
                break
            time.sleep(0.1)

    @property
    def status_path(self):
        if self.flavor == "repo":
            return os.path.join(RUNDIR, f"omnideck-interp-status-{self.p.pid}.json")
        return os.path.join(RUNDIR, "omnideck-interp-status.json")

    def read_status(self):
        try:
            st = json.load(open(self.status_path))
        except (OSError, ValueError):
            return None
        return st if st.get("pid") == self.p.pid else None

    def _watch(self):
        while not self.stop.wait(1):
            b = foreign_busy(self.p.pid)
            if b:
                self.killed_by = b
                self.p.terminate()
                return

    def chain(self, vf=None):
        """What the interpolation entry runs: the host's user-data, or the repo's script name (+ ud)."""
        for v in (vf if vf is not None else self.ipc.get("vf") or []):
            if v.get("label") == self.f["label"]:
                p = v.get("params", {})
                if self.flavor == "host":
                    return p.get("user-data") or "?"
                name = os.path.basename(p.get("file", "?")).removesuffix(".vpy")
                return name + (":" + p["user-data"] if p.get("user-data") else "")
        return None

    def cpu_smooth(self, c):
        return (c or "").startswith("smooth-" if self.flavor == "host" else "interpolate-basic")

    def state(self):
        return self.ipc.get(self.f["key"]) or {}

    def select(self, mode):
        self.ipc.cmd("script-message", self.f["msg"], mode)

    def settle(self, secs=4.0):
        """Wait until an ai selection has a running decision (engine reported or fallen back)."""
        end = time.monotonic() + secs
        while time.monotonic() < end:
            st = self.state()
            if st.get("interp") != "ai" or st.get("active") != "ai" or st.get("engine"):
                break
            time.sleep(0.1)
        self.ipc.pump(0.5)

    def mark(self, name):
        """A marker line in the mpv log; log_heals() splits the vf commands at these."""
        self.ipc.cmd("print-text", f"DRILL-MARK {name}")

    def log_heals(self, log):
        """Per marked segment: vf commands on our entry, and heals (a remove followed by an append).
        Read from the mpv log, not from vf property events: mpv coalesces those when the remove and
        the append land a few ms apart (the unpause heal does)."""
        seg, out, removed = "start", {"start": {"vf_cmds": 0, "heals": 0}}, False
        label = self.f["label"]
        for line in log.splitlines():
            m = re.search(r'DRILL-MARK ([\w-]+)', line)
            if m:
                seg, removed = m.group(1), False
                out.setdefault(seg, {"vf_cmds": 0, "heals": 0})
                continue
            if "Run command: vf," not in line or f"@{label}" not in line:
                continue
            out[seg]["vf_cmds"] += 1
            if 'operation="remove"' in line:
                removed = True
            elif re.search('operation="(append|add)"', line) and removed:
                out[seg]["heals"] += 1
                removed = False
        return out

    def close(self):
        self.stop.set()
        try:
            self.ipc.cmd("quit")
        except OSError:
            pass
        try:
            self.p.wait(10)
        except subprocess.TimeoutExpired:
            self.p.terminate()
            self.p.wait(5)
        log = open(self.log, errors="replace").read() if os.path.exists(self.log) else ""
        lines = log.splitlines()
        self.segments = self.log_heals(log)
        name = self.f["script_name"]
        return {"lua_errors": [l for l in lines if re.search(rf"\]\[e\]\[{name}\d*\]", l)][:5],
                "toggles_instances": sorted({m.group(1) for l in lines
                                             for m in [re.search(rf"\]\[\w\]\[({name}\d*)\]", l)] if m}),
                "mpv_rc": self.p.returncode,
                "status_file_left": os.path.exists(self.status_path) if self.flavor == "repo" else None}


def f4cycle(r):
    order = ["off", "smooth", "ai", "ultra"]
    i = order.index(r.f["start_mode"])
    want = [order[(i + n) % 4] for n in range(1, 9)]
    steps = []
    for n in range(8):
        r.ipc.cmd("keypress", "F4")
        time.sleep(0.3)
        r.settle()
        st = r.state()
        steps.append({"press": n + 1, "selected": st.get("interp"), "running": st.get("active"),
                      "chain": r.chain(), "reason": st.get("reason")})
    ok = [s["selected"] for s in steps] == want and all(
        (s["running"] == "smooth" and r.cpu_smooth(s["chain"])) if s["selected"] == "ai" else
        (s["running"] == s["selected"]) for s in steps)
    return {"steps": steps, "want_selected": want, "pass": ok}


def fallback(r):
    r.select("ai")
    time.sleep(0.3)
    r.settle(6)
    st = r.state()
    t_fb = time.time()
    before = {"selected": st.get("interp"), "running": st.get("active"), "chain": r.chain(),
              "reason": st.get("reason")}
    ai_after, chains = [], []
    for _ in range(3):
        r.ipc.cmd("seek", "30", "relative")
        r.ipc.pump(2.0)
        s = r.read_status()
        if s and s.get("quality") == "ai" and s.get("time", 0) > t_fb:
            ai_after.append(s)
        chains.append(r.chain())
    after = r.state()
    ok = (before["running"] == "smooth" and r.cpu_smooth(before["chain"]) and not ai_after
          and all(r.cpu_smooth(c) for c in chains) and after.get("active") == "smooth")
    return {"before": before, "chain_after_each_seek": chains, "ai_status_after_fallback": ai_after,
            "last_status": r.read_status(), "after": {"selected": after.get("interp"),
            "running": after.get("active")}, "pass": ok}


def seeks(r):
    if r.f["start_mode"] != "smooth":
        r.select("smooth")
    r.ipc.pump(3.0)
    r.mark("quick")
    r.ipc.cmd("seek", "10", "relative")
    r.ipc.pump(1.0)
    r.ipc.cmd("seek", "10", "relative")
    r.ipc.pump(3.0)
    r.ipc.cmd("set_property", "pause", True)
    r.ipc.pump(1.5)
    r.mark("paused")
    r.ipc.cmd("seek", "-20", "relative")
    r.ipc.pump(3.0)
    r.mark("unpause")
    r.ipc.cmd("set_property", "pause", False)
    r.ipc.pump(3.0)
    r.mark("idle")
    r.ipc.pump(4.0)
    r.mark("end")
    return {"chain": r.chain()}


def seeks_verdict(seg, heals):
    g = lambda k, f: seg.get(k, {}).get(f, -1)
    res = {"quick_seeks_heals": g("quick", "heals"), "paused_vf_cmds": g("paused", "vf_cmds"),
           "heals_on_unpause": g("unpause", "heals"), "idle_4s_vf_cmds": g("idle", "vf_cmds"),
           "segments": seg}
    res["pass"] = (res["quick_seeks_heals"] == (2 if heals else 0) and res["paused_vf_cmds"] == 0
                   and res["heals_on_unpause"] == (1 if heals else 0) and res["idle_4s_vf_cmds"] == 0)
    return res


def ai(r):
    """Real GPU run: the engine is reported, and after a seek the re-created .vpy's newer status is
    read back (status_time advances) with the same engine and target."""
    r.select("ai")
    time.sleep(0.3)
    r.settle(10)
    first = r.state()
    st1 = r.read_status()
    r.ipc.pump(3.0)
    t_seek = time.time()
    r.ipc.cmd("seek", "30", "relative")
    end = time.monotonic() + 8
    second = r.state()
    while time.monotonic() < end:
        second = r.state()
        if (second.get("status_time") or 0) > (first.get("status_time") or 0):
            break
        time.sleep(0.2)
    st2 = r.read_status()
    r.ipc.pump(3.0)
    est = r.ipc.get("estimated-vf-fps")
    drops = r.ipc.get("frame-drop-count")
    keys = ("interp", "active", "engine", "cls", "k", "target", "ud", "status_time", "reason")
    res = {"before_seek": {k: first.get(k) for k in keys}, "after_seek": {k: second.get(k) for k in keys},
           "vpy_status_pid_is_mpv": bool(st1) and st1.get("pid") == r.p.pid,
           "status_rewritten_after_seek": bool(st2) and st2.get("time", 0) > t_seek,
           "estimated_vf_fps": est, "frame_drop_count": drops, "chain": r.chain()}
    res["pass"] = (first.get("engine") in ("trt", "ncnn") and second.get("engine") == first.get("engine")
                   and (second.get("status_time") or 0) > (first.get("status_time") or 0)
                   and second.get("target") == first.get("target") and res["vpy_status_pid_is_mpv"]
                   and res["status_rewritten_after_seek"] and second.get("active") == "ai")
    return res


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("drill", choices=("f4cycle", "fallback", "seeks", "ai"))
    ap.add_argument("--flavor", choices=tuple(FLAVORS), default="host")
    ap.add_argument("--profile-dir", help="repo flavor: the rendered OmniDeck mpv-profiles dir")
    ap.add_argument("--clip", default="A-1080p-sdr-h264.mkv")
    ap.add_argument("--start", type=float, default=5)  # the test clips are 120 s long
    ap.add_argument("--out", default=os.path.join(HERE, "results"))
    ap.add_argument("--script", help="host: load only this toggles script (e.g. the .bak, for a baseline)")
    ap.add_argument("--env", action="append", default=[], help="K=V for the mpv process")
    ap.add_argument("--mpv-arg", action="append", default=[], help="extra mpv option")
    a = ap.parse_args()
    if a.flavor == "repo" and not a.profile_dir:
        ap.error("--flavor repo needs --profile-dir")
    if a.drill == "ai" and a.flavor != "repo":
        ap.error("the ai drill is for the repo flavor")
    os.makedirs(a.out, exist_ok=True)
    busy = foreign_busy(None)
    if busy:
        print(json.dumps({"drill": a.drill, "abort": f"TV busy: {busy}"}))
        return 10
    env = {} if a.drill in ("seeks", "ai") else {"OMNIDECK_RIFE_FORCE_MISSING": "1"}
    env.update(kv.split("=", 1) for kv in a.env)
    res = {"drill": a.drill, "flavor": a.flavor, "clip": a.clip, "env": env, "mpv_args": a.mpv_arg,
           "date": time.strftime("%Y-%m-%dT%H:%M:%S%z")}
    if a.script:
        res["script"] = os.path.basename(a.script)
    label = f"drill-{a.drill}" + ("-repo" if a.flavor == "repo" else "") + ("-baseline" if a.script else "")
    r = Run(a, label, env, a.mpv_arg)
    res["mpv_pid"] = r.p.pid
    try:
        res.update({"f4cycle": f4cycle, "fallback": fallback, "seeks": seeks, "ai": ai}[a.drill](r))
    finally:
        res.update(r.close())
        res["killed_by_watcher"] = r.killed_by
    if a.drill == "seeks":
        res.update(seeks_verdict(r.segments, a.flavor == "host"))
    print(json.dumps(res))
    return 0 if res.get("pass") and not r.killed_by else 1


if __name__ == "__main__":
    raise SystemExit(main())
