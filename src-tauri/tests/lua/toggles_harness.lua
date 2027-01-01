-- Behaviour tests for the rendered omnideck-toggles.lua, against a mock of mpv's Lua API.
--
--   lua toggles_harness.lua <rendered omnideck-toggles.lua>
--
-- Run by `cargo test` (media_profiles::tests::toggles_behaviour_harness) when a Lua interpreter is
-- on PATH; works with LuaJIT and Lua 5.1-5.4. The mock models what the script relies on: a vf list
-- with labels, the refresh seek mpv makes after a vf change (same position), interpolate-rife.vpy
-- re-running (and re-writing its status) on every filter change and seek, timers on a fake clock,
-- subprocesses, log messages, and the pause property.
local SCRIPT = assert(arg[1], "usage: lua toggles_harness.lua <rendered omnideck-toggles.lua> [<the same for an mpv without VapourSynth>]")
local NO_FILTERS = arg[2]
local unpack = table.unpack or unpack

local failures, passed = 0, 0
local function check(cond, what)
  if cond then passed = passed + 1 else failures = failures + 1; print("  FAIL: " .. what) end
end

-- ---------------------------------------------------------------------------------------------
local W -- the current world (one per scenario)

local real_getenv, real_time, real_open, real_remove = os.getenv, os.time, io.open, os.remove
os.remove = function(p)
  if W and p == W.status_path then W.removed[#W.removed + 1] = p; W.status = nil; return true end
  return real_remove(p)
end
os.getenv = function(k)
  if W and W.env[k] ~= nil then return W.env[k] or nil end
  if k == "PATH" or k == "XDG_RUNTIME_DIR" or k:match("^OMNIDECK_") then return nil end
  return real_getenv(k)
end
os.time = function() return W and math.floor(1.7e9 + W.now) or real_time() end
io.open = function(p, m)
  if W and p == W.status_path then
    if not W.status then return nil end
    return { read = function() return "status" end, close = function() end }
  end
  return real_open(p, m)
end

local function file_of(arg)
  return arg:match("file=([^:]+)")
end
local function ud_of(arg)
  return arg:match(":user%-data=(.*)$") or ""
end

local function new_world(opts)
  opts = opts or {}
  local w = {
    now = 100.0, env = opts.env or {}, props = {}, vf = {}, ops = {}, osd = {}, subprocs = {},
    handlers = {}, keys = {}, msgs = {}, timers = {}, observers = {}, log = {}, status = nil, inits = 0, removed = {},
    init_delay = opts.init_delay or 0.3, seek_init_delay = opts.init_delay or 0.15, guard_status = opts.guard_status or 0,
    files = opts.files or {}, reject_ud = opts.reject_ud or false, script = opts.script or SCRIPT,
    -- what interpolate-rife.vpy decides for a user-data string
    rife = opts.rife or function() return { engine = "trt", cls = "fhd", k = 4, target = 95.904,
      src_fps = 23.976, synth_rate = 71.928, cap = 146.27, headroom = 0.7, reason = "ok" } end,
  }
  w.env.XDG_RUNTIME_DIR = w.env.XDG_RUNTIME_DIR or "/run/harness"
  w.status_path = "/run/harness/omnideck-interp-status-4242.json"
  for k, v in pairs({ pid = 4242, pause = false, ["display-width"] = 1920, ["display-height"] = 1080,
      ["video-params/w"] = 1920, ["video-params/h"] = 1080, ["time-pos"] = 10.0, scale = "ewa_lanczossharp",
      ["container-fps"] = 23.976, ["display-fps"] = 143.963,
      ["estimated-vf-fps"] = 0, ["frame-drop-count"] = 0, deband = true, seekable = true,
      ["track-list"] = { { type = "video", selected = true, ["demux-w"] = 1920, ["demux-h"] = 1080 } } }) do
    w.props[k] = v
  end
  for k, v in pairs(opts.props or {}) do w.props[k] = v end
  return w
end

local function timer(fn, period, periodic)
  local t = { fn = fn, at = W.now + period, period = period, periodic = periodic, dead = false }
  function t:kill() self.dead = true end
  W.timers[#W.timers + 1] = t
  return t
end
local function fire(name, ...)
  for _, f in ipairs(W.handlers[name] or {}) do f(...) end
end
local function has_rife()
  for _, e in ipairs(W.vf) do if e.file and e.file:find("interpolate%-rife%.vpy") then return e end end
end
-- interpolate-rife.vpy runs (filter (re)creation): it writes a fresh status for its user-data.
local function schedule_rife_init(delay)
  local e = has_rife()
  if not e then return end
  timer(function()
    local e2 = has_rife()
    if not e2 then return end
    W.inits = W.inits + 1
    local st = W.rife(e2.ud)
    st.pid, st.options, st.quality, st.time = st.pid or 4242, e2.ud, "ai", 1.7e9 + W.now
    W.status = st
  end, delay or W.init_delay, false)
end
local function seek_event(refresh)
  fire("seek")
  schedule_rife_init(W.seek_init_delay)
  timer(function() fire("playback-restart") end, 0.2, false)
end
local function vf_changed()
  -- mpv: a vf change re-creates the chain and issues a refresh seek to the current position
  schedule_rife_init()
  timer(function() seek_event(true) end, 0.05, false)
end

-- mpv's log buffer: lines reach the script in the order they were written, after pending work.
local function log_line(prefix, level, text)
  W.log[#W.log + 1] = { prefix = prefix, level = level, text = text }
  timer(function() fire("log-message", table.remove(W.log, 1)) end, 0, false)
end

local labels
local function install_mock()
  local mp = { msg = { warn = function(t) log_line("omnideck_toggles", "warn", t .. "\n") end } }
  function mp.get_time() return W.now end
  function mp.get_property_number(k, d) local v = W.props[k]; if type(v) == "number" then return v end; return d end
  function mp.get_property_bool(k) return W.props[k] == true end
  function mp.get_property(k) local v = W.props[k]; return v ~= nil and tostring(v) or nil end
  function mp.get_property_native(k, d)
    if k == "vf" then
      local out = {}
      for _, e in ipairs(W.vf) do out[#out + 1] = { label = e.label, name = "vapoursynth" } end
      return out
    end
    if W.props[k] ~= nil then return W.props[k] end
    return d
  end
  function mp.set_property(k, v) W.props[k] = v end
  function mp.set_property_bool(k, v) W.props[k] = v end
  function mp.set_property_number(k, v) W.props[k] = v end
  function mp.set_property_native(k, v) W.props[k] = v end
  function mp.osd_message(m) W.osd[#W.osd + 1] = m end
  function mp.enable_messages() end
  function mp.register_event(n, f) W.handlers[n] = W.handlers[n] or {}; table.insert(W.handlers[n], f) end
  function mp.add_hook(n, _, f) W.handlers[n] = W.handlers[n] or {}; table.insert(W.handlers[n], f) end
  function mp.observe_property(n, _, f) W.observers[n] = f end
  function mp.add_key_binding(k, _, f) W.keys[k] = f end
  function mp.register_script_message(n, f) W.msgs[n] = f end
  function mp.add_periodic_timer(p, f) return timer(f, p, true) end
  function mp.add_timeout(p, f) return timer(f, p, false) end
  local function subprocess(c)
    W.subprocs[#W.subprocs + 1] = c.args
    local args, i = c.args, 1
    if args[1]:match("/timeout$") then i = 5 end   -- timeout -k 1 <secs> <cmd...>
    local cmd = args[i]
    if cmd:match("nvidia%-smi$") then return { status = 0, stdout = tostring(W.smi_free or 20000) .. "\n" } end
    if cmd == "/opt/guard" and args[i + 1] == "acquire" then return { status = W.guard_status } end
    return { status = 0, stdout = "" }
  end
  function mp.command_native(c)
    if c[1] == "expand-path" then return "/nonexistent" end
    if c.name == "subprocess" then return subprocess(c) end
  end
  function mp.command_native_async(c, cb)
    local r = c.name == "subprocess" and subprocess(c) or nil
    if cb then timer(function() cb(true, r) end, 0.01, false) end
  end
  function mp.commandv(cmd, op, a)
    if cmd == "seek" then W.ops[#W.ops + 1] = "seek " .. op .. " " .. a; seek_event(false) end
    if cmd == "add" then
      W.ops[#W.ops + 1] = "add " .. op .. " " .. a
      W.filters_at_skip = labels()
      if op == "chapter" and (W.props.chapters or 0) > 0 then seek_event(false) end
    end
    if cmd ~= "vf" then return true end
    W.ops[#W.ops + 1] = op .. " " .. a
    if op == "remove" then
      local lbl, n = a:sub(2), {}
      for _, e in ipairs(W.vf) do if e.label ~= lbl then n[#n + 1] = e end end
      W.vf = n
    else
      if W.reject_ud and a:find("user-data", 1, true) then return nil, "error" end
      -- `vf add` may bring several entries at once; mpv refuses that to `append`
      if op == "append" and a:find(",@", 1, true) then return nil, "error" end
      for one in (a:gsub(",@", "\n@") .. "\n"):gmatch("(.-)\n") do
        W.vf[#W.vf + 1] = { label = one:match("^@([^:]+):"), file = file_of(one), ud = ud_of(one), arg = one }
      end
    end
    vf_changed()
    return true
  end
  function mp.command(list)
    W.steps = list
    for one in (list .. ";"):gmatch("%s*(.-)%s*;") do
      local words = {}
      for w in one:gmatch("%S+") do if w ~= "no-osd" then words[#words + 1] = w end end
      mp.commandv(unpack(words))
    end
    return true
  end
  local utils = {
    file_info = function(p) if W.files[p] then return { is_file = true } end end,
    parse_json = function() return W.status end,
  }
  package.loaded["mp"], package.loaded["mp.utils"] = nil, nil
  package.preload["mp"] = function() return mp end
  package.preload["mp.utils"] = function() return utils end
  _G.mp = mp
end

local function advance(dt)
  local stop = W.now + dt
  while true do
    local nxt
    for _, t in ipairs(W.timers) do
      if not t.dead and t.at <= stop and (not nxt or t.at < nxt.at) then nxt = t end
    end
    if not nxt then break end
    if not W.props.pause then W.props["time-pos"] = W.props["time-pos"] + (nxt.at - W.now) end
    W.now = nxt.at
    if nxt.periodic then nxt.at = nxt.at + nxt.period else nxt.dead = true end
    nxt.fn()
  end
  if not W.props.pause then W.props["time-pos"] = W.props["time-pos"] + (stop - W.now) end
  W.now = stop
end

local function open_file(opts)
  W = new_world(opts)
  install_mock()
  dofile(W.script)
  -- mpv opens the file, runs the hook with no track selected and no rate known, and then plays
  local tracks, fps = W.props["track-list"], W.props["container-fps"]
  local bare = {}
  for i, t in ipairs(tracks) do bare[i] = {}; for k, v in pairs(t) do bare[i][k] = v end; bare[i].selected = false; bare[i]["demux-fps"] = fps end
  W.props["track-list"], W.props["container-fps"] = bare, nil
  fire("on_preloaded")
  W.filters_at_start = #W.vf
  W.props["track-list"], W.props["container-fps"] = tracks, fps
  fire("file-loaded")
end
local function start(opts)
  open_file(opts)
  timer(function() fire("playback-restart") end, 0.2, false)
  advance(1.0)
  return W
end
local function state() return W.props["user-data/omnideck-toggles"] or {} end
local function chain()
  for _, e in ipairs(W.vf) do if e.label == "omniinterp" then return e.file:match("([%w%-]+)%.vpy$") end end
  return "none"
end
function labels()
  local l = {}
  for _, e in ipairs(W.vf) do l[#l + 1] = e.label end
  return table.concat(l, " ")
end
local function key(k) W.keys[k](); advance(1.5) end
local function user_seek(delta)
  W.props["time-pos"] = W.props["time-pos"] + delta
  seek_event(false)
end
local function set_pause(v)
  W.props.pause = v
  if W.observers.pause then W.observers.pause("pause", v) end
end
local function count_ops(pat)
  local n = 0
  for _, o in ipairs(W.ops) do if o:find(pat) then n = n + 1 end end
  return n
end
local function scenario(name, fn)
  print("# " .. name)
  local before = failures
  local ok, err = pcall(fn)
  if not ok then failures = failures + 1; print("  FAIL (error): " .. tostring(err)) end
  print((failures == before) and "ok - " .. name or "not ok - " .. name)
end

local MVTOOLS = function() return { engine = "mvtools", target = 60, reason = "trt-plugin-missing,ncnn-plugin-missing" } end

-- ---------------------------------------------------------------------------------------------
scenario("F4 cycles off->smooth->ai->ultra->off from the SELECTION when ai falls back (finding 1)", function()
  start({ rife = MVTOOLS })
  local seen = {}
  for _ = 1, 8 do
    key("F4")
    seen[#seen + 1] = state().interp .. "/" .. state().active .. "/" .. chain()
  end
  local want = { "smooth/smooth/interpolate-basic", "ai/smooth/interpolate-basic", "ultra/ultra/interpolate-ultra",
                 "off/off/none", "smooth/smooth/interpolate-basic", "ai/smooth/interpolate-basic",
                 "ultra/ultra/interpolate-ultra", "off/off/none" }
  for i = 1, #want do check(seen[i] == want[i], ("press %d: want %s got %s"):format(i, want[i], tostring(seen[i]))) end
end)

scenario("a key between the first picture and the start of playback waits for the start", function()
  open_file(); fire("seek")   -- (mpv says so when it starts further in)
  W.keys.F4()
  check(#W.ops == 0, "no filter change before the film runs, got " .. table.concat(W.ops, "; "))
  check((W.osd[#W.osd] or ""):find("SMOOTH", 1, true) ~= nil, "the key answers at once: " .. tostring(W.osd[#W.osd]))
  check(state().interp == "smooth", "selected: " .. tostring(state().interp))
  W.keys.F3()
  fire("playback-restart")
  check(#W.ops == 0, "the second picture is not there yet")
  W.props["time-pos"] = W.props["time-pos"] - 0.06; advance(0.06)   -- a slow start: no picture yet
  check(#W.ops == 0, "it does not go by the clock")
  advance(0.2)
  check(labels() == "omnirate omnidn omniinterp" and count_ops("^add") == 1, "both in one change: " .. labels())
  check(state().active == "smooth" and state().denoise == true, "running: " .. tostring(state().active))
  advance(2)
  -- the same after a skip, and three presses in a row go to the third mode with one change
  W.ops = {}
  fire("seek"); W.keys.F4(); W.keys.F4(); W.keys.F4()
  check(#W.ops == 0, "no filter change during a skip")
  fire("playback-restart"); advance(2)
  check(state().interp == "off" and labels() == "omnidn", "ai, ultra, off again: " .. tostring(state().interp) .. ", " .. labels())
  fire("seek"); W.keys.F4(); W.keys.F1(); fire("playback-restart"); advance(2)
  check(labels() == "" and state().active == "off", "F1 during the skip wins: " .. labels())
  set_pause(true); fire("seek"); W.keys.F3(); fire("playback-restart"); advance(0.2)
  check(labels() == "omnidn", "a paused film does not wait: " .. labels())
end)

scenario("the pictures a removed filter held are read again", function()
  start()
  key("F4")
  check(count_ops("^seek") == 0, "nothing is lost by adding one: " .. table.concat(W.ops, "; "))
  W.ops = {}; key("F4")
  check(W.ops[3] == "seek 0 relative+exact" and count_ops("^seek") == 1,
        "from one to the next, before the graphics card is asked: " .. table.concat(W.ops, "; "))
  key("F1"); key("F4")
  W.ops = {}; W.keys.F3(); advance(0.2)   -- the seek takes 0.2 s
  check(W.ops[#W.ops]:find("^seek") ~= nil, "nothing new in the chain before the film is there, or all pictures from "
        .. "the last keyframe on go through it: " .. table.concat(W.ops, "; "))
  advance(1)
  check(labels() == "omnirate omnidn omniinterp" and count_ops("^add") == 1 and count_ops("^seek") == 1, "then both, once: " .. table.concat(W.ops, "; "))
  key("F3")
  W.ops = {}; key("F1")
  check(count_ops("^seek") == 1 and W.ops[#W.ops]:find("^seek") ~= nil, "after switching off: " .. table.concat(W.ops, "; "))
  W.ops = {}; key("F1")
  check(#W.ops == 0, "nothing to switch off, nothing to read: " .. table.concat(W.ops, "; "))
  key("F4"); W.props.seekable = false; W.ops = {}; key("F1")
  check(count_ops("^seek") == 0, "not in a stream that cannot go back")
end)

scenario("F4 cycle with a working GPU engine", function()
  start()
  local seen = {}
  for _ = 1, 4 do key("F4"); seen[#seen + 1] = state().active .. "/" .. chain() end
  check(seen[1] == "smooth/interpolate-basic", "1: " .. seen[1])
  check(seen[2] == "ai/interpolate-rife", "2: " .. seen[2])
  check(seen[3] == "ultra/interpolate-ultra", "3: " .. seen[3])
  check(seen[4] == "off/none", "4: " .. seen[4])
end)

scenario("fallback swaps the chain to the CPU script; seeks never restart the GPU path (finding 2)", function()
  start({ rife = MVTOOLS })
  W.msgs["omnideck-interp"]("ai"); advance(2)
  check(chain() == "interpolate-basic", "after mvtools status the chain is basic, got " .. chain())
  check(state().reason:find("AI unavailable", 1, true) ~= nil, "reason recorded: " .. tostring(state().reason))
  check((W.steps or ""):find("vf remove @omniinterp; no-osd seek 0 relative+exact", 1, true) ~= nil, "out and on in one step: " .. tostring(W.steps))
  local inits = W.inits
  for _ = 1, 3 do user_seek(30); advance(2) end
  check(W.inits == inits, ("rife re-ran after a seek in fallback: %d -> %d"):format(inits, W.inits))
  check(chain() == "interpolate-basic", "still basic after seeks, got " .. chain())
end)

scenario("a GPU-path status change after a seek is picked up (status re-read)", function()
  local engine = "trt"
  start({ rife = function()
    if engine == "trt" then return { engine = "trt", cls = "fhd", k = 4, target = 95.904, reason = "ok" } end
    if engine == "ncnn" then return { engine = "ncnn", cls = "fhd", k = 2, target = 47.952, reason = "trt-init-failed: x" } end
    return { engine = "mvtools", target = 60, reason = "trt-init-failed: x,ncnn-init-failed: y" }
  end })
  W.msgs["omnideck-interp"]("ai"); advance(2)
  check(state().engine == "trt" and state().target == 95.904, "initial trt, got " .. tostring(state().engine))
  engine = "ncnn"
  user_seek(60); advance(2)
  check(state().engine == "ncnn" and state().target == 47.952, "after seek: ncnn 47.952, got " ..
        tostring(state().engine) .. " " .. tostring(state().target))
  engine = "mvtools"
  user_seek(60); advance(2)
  check(state().active == "smooth" and chain() == "interpolate-basic", "after seek to mvtools: basic, got " ..
        tostring(state().active) .. "/" .. chain())
end)

scenario("the next file retries ai after a fallback", function()
  local gpu = false
  start({ rife = function()
    if gpu then return { engine = "trt", cls = "fhd", k = 4, target = 95.904, reason = "ok" } end
    return MVTOOLS()
  end })
  W.msgs["omnideck-interp"]("ai"); advance(2)
  check(state().active == "smooth", "file 1 fell back")
  gpu = true
  fire("file-loaded"); advance(2)
  check(state().interp == "ai" and state().active == "ai" and chain() == "interpolate-rife",
        "file 2 runs ai, got " .. tostring(state().active) .. "/" .. chain())
  check(state().engine == "trt", "file 2 engine trt")
end)

scenario("passthrough removes the entry (native video), selection stays ai", function()
  start({ rife = function() return { engine = "passthrough", reason = "source-ge-59" } end })
  W.msgs["omnideck-interp"]("ai"); advance(2)
  check(chain() == "none", "no interp entry, got " .. chain())
  check(state().interp == "ai" and state().active == "off", "ai -> off")
  key("F4")
  check(state().interp == "ultra", "F4 from ai goes to ultra, got " .. tostring(state().interp))
end)

scenario("preflight GPU busy -> smooth; F4 then reaches ultra", function()
  start({ env = { OMNIDECK_VRAM_FREE_MIB = "1000" } })
  key("F4"); key("F4")
  check(state().interp == "ai" and state().active == "smooth" and chain() == "interpolate-basic", "skip -> basic")
  check(tostring(state().reason):find("GPU busy", 1, true) ~= nil, "reason GPU busy")
  key("F4")
  check(state().interp == "ultra" and chain() == "interpolate-ultra", "then ultra")
end)

scenario("GPU fault in the log -> smooth; warn-level TensorRT/CUDA notices are not faults (findings 1, 9)", function()
  start()
  W.msgs["omnideck-interp"]("ai"); advance(2)
  fire("log-message", { prefix = "vapoursynth", level = "warn", text = "TensorRT: [W] CUDA lazy loading is not enabled" })
  advance(0.5)
  check(state().active == "ai", "a TensorRT warning is not a fault")
  fire("log-message", { prefix = "vapoursynth", level = "warn", text = "vkQueueSubmit failed -4" })
  advance(1)
  check(state().active == "smooth" and chain() == "interpolate-basic", "fault -> basic, got " .. chain())
  check(state().interp == "ai", "selection stays ai")
  key("F4")
  check(state().interp == "ultra", "F4 after a fault -> ultra")
end)

scenario("watchdog: too slow at k=2 -> smooth (CPU script), F4 -> ultra", function()
  start({ rife = function() return { engine = "ncnn", cls = "fhd", k = 2, target = 47.952, reason = "ok" } end })
  W.msgs["omnideck-interp"]("ai"); advance(2)
  W.props["estimated-vf-fps"] = 47.952
  for _ = 1, 12 do W.props["frame-drop-count"] = W.props["frame-drop-count"] + 20; advance(2) end
  check(state().active == "smooth" and chain() == "interpolate-basic", "watchdog -> basic, got " ..
        tostring(state().active) .. "/" .. chain())
  key("F4")
  check(state().interp == "ultra", "then ultra")
end)

scenario("every interpolation gets an even picture rate, and a seek leaves the filters alone", function()
  start()
  key("F3")
  check(labels() == "omnidn", "denoise alone needs none, got " .. labels())
  for _, want in ipairs({ "smooth", "ai", "ultra" }) do
    key("F4")
    check(state().active == want and labels() == "omnirate omnidn omniinterp", want .. ": the rate first, got " .. labels())
    advance(3); W.ops = {}
    user_seek(10); advance(0.3); user_seek(10); advance(3)
    set_pause(true); user_seek(-20); advance(1); set_pause(false); advance(3)
    check(#W.ops == 0, want .. ": no vf change after seeks, got " .. table.concat(W.ops, " | "))
  end
  key("F4")
  check(state().active == "off" and labels() == "omnidn", "off: gone with it, got " .. labels())
  key("F3"); key("F4")
  fire("log-message", { prefix = "vapoursynth", level = "error", text = "Script evaluation failed" })
  advance(1)
  check(labels() == "", "a failed filter takes it along, got " .. labels())
end)

scenario("user-data rejected: retried without it, the option error is not an ai fault (finding 8)", function()
  start({ reject_ud = true })
  W.msgs["omnideck-interp"]("ai")
  fire("log-message", { prefix = "vf", level = "error", text = "Option vapoursynth: user-data not found" })
  advance(2)
  check(chain() == "interpolate-rife" and state().active == "ai", "still ai, got " .. tostring(state().active))
  check(state().ud == "", "ud empty, got " .. tostring(state().ud))
  check(state().engine == "trt", "status read for the plain entry")
end)

scenario("size class comes from the demuxer at file-loaded, not stale video-params (finding 7)", function()
  start({ env = { OMNIDECK_VRAM_FREE_MIB = "6000" },
          props = { ["display-width"] = 3840, ["display-height"] = 2160 } })
  W.msgs["omnideck-interp"]("ai"); advance(2)
  -- next file is 4K; video-params still say 1920x1080 from the previous file
  W.props["track-list"] = { { type = "video", selected = true, ["demux-w"] = 3840, ["demux-h"] = 2160 } }
  fire("file-loaded"); advance(2)
  check(tostring(state().ud):find("-encnn", 1, true) ~= nil, "uhd needs 11 GiB for TRT -> ncnn, ud = " .. tostring(state().ud))
  check(tostring(state().reason):find("TRT uhd", 1, true) ~= nil, "reason names TRT uhd: " .. tostring(state().reason))
end)

scenario("llm-guard is opt-in only; blocking subprocesses are bounded (findings 4, 5)", function()
  local files = { ["/fakebin/llm-guard"] = true, ["/fakebin/nvidia-smi"] = true, ["/fakebin/timeout"] = true,
                  ["/opt/guard"] = true }
  start({ env = { PATH = "/fakebin" }, files = files })
  W.msgs["omnideck-interp"]("ai"); advance(2)
  local guard_calls, unbounded = 0, 0
  for _, a in ipairs(W.subprocs) do
    for _, x in ipairs(a) do if x:find("llm%-guard") or x == "/opt/guard" then guard_calls = guard_calls + 1 end end
    if a[1] ~= "/fakebin/timeout" and a[1]:find("nvidia%-smi") then unbounded = unbounded + 1 end
  end
  check(guard_calls == 0, "llm-guard on PATH must not run without opt-in, calls = " .. guard_calls)
  check(unbounded == 0, "nvidia-smi always via timeout, unbounded = " .. unbounded)
  check(#W.subprocs > 0 and W.subprocs[1][1] == "/fakebin/timeout", "preflight queried nvidia-smi via timeout")

  start({ env = { PATH = "/fakebin", OMNIDECK_LLM_GUARD = "/opt/guard" }, files = files })
  W.msgs["omnideck-interp"]("ai"); advance(2)
  local acq = W.subprocs[1] or {}
  check(acq[1] == "/fakebin/timeout" and acq[5] == "/opt/guard" and acq[6] == "acquire",
        "opt-in guard acquired through timeout: " .. table.concat(acq, " "))
  key("F4")   -- ai -> ultra releases
  local released = false
  for _, a in ipairs(W.subprocs) do if a[1] == "/opt/guard" and a[2] == "release" then released = true end end
  check(released, "guard released when ai stops running")

  -- F9 never blocks: async query only
  local sync_before = #W.subprocs
  local async_used = false
  local orig = mp.command_native_async
  mp.command_native_async = function(c, cb) async_used = true; return orig(c, cb) end
  local orig_sync = mp.command_native
  local sync_calls = 0
  mp.command_native = function(c) if c.name == "subprocess" then sync_calls = sync_calls + 1 end; return orig_sync(c) end
  W.keys["F9"](); advance(0.5)
  check(async_used and sync_calls == 0, "F9 uses only async subprocesses (sync " .. sync_calls .. ")")
  check(#W.subprocs > sync_before, "F9 refreshed VRAM")
end)

local UHD = { props = { ["display-width"] = 3840, ["display-height"] = 2160,
  ["track-list"] = { { type = "video", selected = true, ["demux-w"] = 3840, ["demux-h"] = 2160 } } } }
local function with(base, extra)
  local o = {}
  for k, v in pairs(base) do o[k] = v end
  for k, v in pairs(extra) do o[k] = v end
  return o
end

scenario("N1: a 4K source never falls back to full-size CPU smooth (preflight, fault, .vpy CPU status)", function()
  start(with(UHD, { env = { OMNIDECK_VRAM_FREE_MIB = "1000" } }))
  W.msgs["omnideck-interp"]("ai"); advance(2)
  check(state().interp == "ai" and state().active == "off" and chain() == "none",
        "GPU busy + 4K -> native, got " .. tostring(state().active) .. "/" .. chain())
  check(tostring(state().reason):find("3840x2160 source", 1, true) ~= nil, "reason names the size: " .. tostring(state().reason))

  start(UHD)
  W.msgs["omnideck-interp"]("ai"); advance(2)
  check(state().active == "ai", "4K trt runs")
  fire("log-message", { prefix = "vapoursynth", level = "error", text = "CUDA error: out of memory" }); advance(1)
  check(state().active == "off" and chain() == "none", "fault + 4K -> native, got " .. tostring(state().active) .. "/" .. chain())
  key("F4")
  check(state().interp == "ultra", "F4 still moves on to ultra")

  -- 4K source on a 1080p panel: the .vpy ran CPU smooth on the downscaled clip; basic.vpy would not
  start({ rife = MVTOOLS, props = { ["track-list"] = UHD.props["track-list"] } })
  W.msgs["omnideck-interp"]("ai"); advance(2)
  check(state().active == "off" and chain() == "none", "mvtools status + 4K source -> native, got " ..
        tostring(state().active) .. "/" .. chain())
end)

scenario("N3: stale (not strictly newer) and foreign-pid statuses are never applied; shutdown removes the file", function()
  -- same user-data re-entered within a second: the previous init's status must not be taken for
  -- the new one (the new init, written later, says mvtools)
  local second = false
  start({ init_delay = 1.2, rife = function()
    if not second then return { engine = "trt", cls = "fhd", k = 4, target = 95.904, reason = "ok" } end
    return MVTOOLS()
  end })
  W.msgs["omnideck-interp"]("ai"); advance(2.5)
  check(state().engine == "trt", "first init applied")
  second = true
  W.msgs["omnideck-interp"]("ai"); advance(3)
  check(state().active == "smooth" and chain() == "interpolate-basic",
        "the new init's status won, got " .. tostring(state().active) .. "/" .. chain())

  start({ rife = function() return { pid = 9999, engine = "mvtools", target = 60, reason = "x" } end })
  W.msgs["omnideck-interp"]("ai"); advance(3)
  check(state().active == "ai" and state().engine == "", "another process's status is ignored, got " ..
        tostring(state().active) .. " engine=" .. tostring(state().engine))

  start()
  W.msgs["omnideck-interp"]("ai"); advance(2)
  fire("shutdown")
  check(#W.removed == 1 and W.removed[1] == W.status_path, "status file removed on shutdown")
end)

scenario("N5: opt-in guard skipped when no judder-free GPU target exists; a failed acquire is not held", function()
  local files = { ["/fakebin/timeout"] = true, ["/opt/guard"] = true }
  local function guard_calls(op)
    local c = 0
    for _, a in ipairs(W.subprocs) do
      for i, x in ipairs(a) do if x == "/opt/guard" and a[i + 1] == op then c = c + 1 end end
    end
    return c
  end
  start({ env = { PATH = "/fakebin", OMNIDECK_LLM_GUARD = "/opt/guard" }, files = files, rife = MVTOOLS,
          props = { ["display-fps"] = 60 } })
  W.msgs["omnideck-interp"]("ai"); advance(2)
  for _ = 1, 3 do fire("file-loaded"); advance(2) end
  check(guard_calls("acquire") == 0 and guard_calls("release") == 0,
        ("24p at 60 Hz: no guard churn, acquire %d release %d"):format(guard_calls("acquire"), guard_calls("release")))

  start({ env = { PATH = "/fakebin", OMNIDECK_LLM_GUARD = "/opt/guard" }, files = files, guard_status = 124 })
  W.msgs["omnideck-interp"]("ai"); advance(2)
  check(guard_calls("acquire") == 1 and guard_calls("release") == 1, "failed acquire undone at once")
  key("F4")
  check(guard_calls("release") == 1, "not held, so leaving ai releases nothing more: " .. guard_calls("release"))
end)

scenario("N7: the Xid poll and F9 refresh run under timeout; nothing runs without it", function()
  local files = { ["/fakebin/timeout"] = true, ["/fakebin/nvidia-smi"] = true, ["/fakebin/journalctl"] = true }
  start({ env = { PATH = "/fakebin" }, files = files })
  W.msgs["omnideck-interp"]("ai"); advance(12)
  local j, bounded = 0, true
  for _, a in ipairs(W.subprocs) do
    for i, x in ipairs(a) do
      if x:find("journalctl") then j = j + 1; if a[1] ~= "/fakebin/timeout" or i ~= 5 then bounded = false end end
    end
  end
  check(j > 0 and bounded, ("journalctl polled %d times, all via timeout: %s"):format(j, tostring(bounded)))

  start({ env = { PATH = "/fakebin" }, files = { ["/fakebin/nvidia-smi"] = true, ["/fakebin/journalctl"] = true } })
  W.msgs["omnideck-interp"]("ai"); advance(12)
  W.keys["F9"](); advance(1)
  check(#W.subprocs == 0, "without timeout no subprocess at all, got " .. #W.subprocs)
  check(state().active == "ai", "ai still runs (the .vpy decides)")
end)

scenario("an ai fallback skips the old filter's late errors but not its replacement's", function()
  start()
  W.msgs["omnideck-interp"]("ai"); advance(2)
  log_line("vapoursynth", "error", "Filter error at frame 60: boom")
  log_line("vf", "error", "Disabling filter omniinterp.00 because it has failed.")
  advance(0.5)   -- the film is read again first
  check(state().active == "smooth" and chain() == "interpolate-basic", "late lines are not the new filter's, got " ..
        tostring(state().active) .. "/" .. chain())
  log_line("vapoursynth", "error", "Script evaluation failed: No attribute with the name mv exists")
  advance(0.1)   -- well inside a second of the fallback
  check(state().active == "off" and chain() == "none", "smooth failed too -> native, got " ..
        tostring(state().active) .. "/" .. chain())
  check(state().interp == "ai", "the selection stays ai")
  check(state().reason:find("boom", 1, true) and state().reason:find("Script evaluation failed", 1, true),
        "both reasons kept: " .. tostring(state().reason))
  fire("file-loaded"); advance(2)
  check(state().active == "ai" and chain() == "interpolate-rife", "the next file tries ai again")
end)

scenario("a failing denoise is dropped first and interpolation keeps running", function()
  local ocl = "knlm.KNLMeansCL: no compatible opencl platforms"
  for _, mode in ipairs({ "ai", "smooth" }) do
    start()
    W.msgs["omnideck-interp"](mode); advance(2)
    key("F3")
    log_line("vapoursynth", "error", ocl); log_line("vf", "error", "Disabling filter omnidn.00 because it has failed.")
    advance(2)
    check(labels() == "omnirate omniinterp" and state().active == mode, mode .. " alone is left, got " .. labels() .. ", " .. tostring(state().active))
    check(W.osd[#W.osd]:find("Denoise failed", 1, true) or count_ops("remove @omnidn") > 0, "says so")
    if mode == "ai" then
      check(state().engine == "trt", "ai's status is read again")
      fire("file-loaded"); advance(2)
      check(labels() == "omnirate omniinterp" and state().active == "ai", "the next file runs ai without denoise")
    end
  end
  -- it was interpolation after all: the error comes back with denoise gone
  start()
  W.msgs["omnideck-interp"]("smooth"); advance(2); key("F3")
  for _ = 1, 2 do log_line("vapoursynth", "error", "No attribute with the name mv exists"); advance(0.5) end
  check(#W.vf == 0 and state().active == "off", "then native video, got " .. #W.vf .. " filters")
end)

scenario("a first frame that takes longer than the status poll is still picked up", function()
  start({ init_delay = 12 })
  W.msgs["omnideck-interp"]("ai"); advance(11)
  check(state().engine == "", "no status yet")
  advance(1.5)   -- the script has run; playback starts
  fire("playback-restart"); advance(1)
  check(state().active == "ai" and state().engine == "trt", "engine known, got '" .. tostring(state().engine) .. "'")
end)

scenario("the shader budget follows the output rate", function()
  start({ files = { ["/nonexistent/FSRCNNX_x2_16-0-4-1.glsl"] = true, ["/nonexistent/ravu-zoom-ar-r3.hook"] = true },
          props = { ["display-fps"] = 288, ["estimated-vf-fps"] = 23.976, ["video-params/dw"] = 1280, ["video-params/dh"] = 720 } })
  local function shaders() return table.concat(W.props["glsl-shaders"] or {}, ",") end
  W.msgs["omnideck-upscale"]("FSRCNNX 16"); advance(5)
  check(state().scale == "FSRCNNX 16", "fits at 24 fps, got " .. state().scale)
  W.keys["F4"]()   -- smooth; mpv's estimate still says 24
  check(state().scale == "ravu", "steps down at once for 288 fps, got " .. state().scale)
  check(W.osd[#W.osd]:find("over GPU budget", 1, true) ~= nil, "and says so: " .. W.osd[#W.osd])
  advance(1); W.props["estimated-vf-fps"] = 288; advance(5)
  check(shaders() == "/nonexistent/ravu-zoom-ar-r3.hook", "still ravu once measured, got " .. shaders())
  W.props["estimated-vf-fps"] = 0; user_seek(30); advance(1)
  check(state().scale == "ravu", "a seek does not re-admit it, got " .. state().scale)
  fire("file-loaded"); advance(1)
  check(state().scale == "ravu", "nor does the next file, got " .. state().scale)
  W.props["estimated-vf-fps"] = 50; advance(4)   -- e.g. a file the filter passes through
  check(state().scale == "FSRCNNX 16", "a lower measured rate brings it back, got " .. state().scale)
  W.props["estimated-vf-fps"] = 288; advance(4)
  check(state().scale == "ravu", "and a higher one drops it, got " .. state().scale)
  W.msgs["omnideck-interp"]("off")
  check(state().scale == "FSRCNNX 16", "interpolation off restores the choice, got " .. state().scale)
end)

scenario("the next episode starts with what was on in the one before", function()
  start({})
  W.keys["F4"](); W.keys["F3"](); W.keys["F2"](); W.keys["F6"](); advance(1)
  local s = state()
  check(s.interp == "smooth" and s.denoise and s.stretch and s.deband == false and s.upscale == "high", "all of it can be read")
  -- as OmniDeck passes it on (tracks.rs)
  local function yes(v) return v and "yes" or "no" end
  local opts = { ["omnideck-interp"] = s.interp, ["omnideck-denoise"] = yes(s.denoise), ["omnideck-stretch"] = yes(s.stretch),
                 ["omnideck-upscale"] = s.upscale, ["omnideck-deband"] = yes(s.deband) }
  start({ props = { ["script-opts"] = opts } })
  check(chain() == "interpolate-basic" and labels():find("omnidn", 1, true) ~= nil, "interpolation and denoise run: " .. labels())
  check(W.filters_at_start == 3 and #W.vf == 3, "from the first picture on, got " .. W.filters_at_start)
  check(W.props.panscan == 1.0 and W.props.deband == false, "so do the other two")
  check(table.concat(W.osd, "|"):find("As before: interpolation smooth, denoise, fill the screen, no tone smoothing", 1, true) ~= nil,
        "and it says so: " .. table.concat(W.osd, "|"))
  W.keys["F1"](); advance(1); fire("file-loaded"); advance(1)
  check(chain() == "none" and state().interp == "off" and state().stretch == false, "off again stays off for the next file")

  start({ props = { ["script-opts"] = { ["omnideck-interp"] = "ai" } } })
  check(chain() == "interpolate-rife" and state().interp == "ai", "ai goes through its checks, got " .. chain())
  local adds = 0
  for _, op in ipairs(W.ops) do if op:find("interpolate-rife", 1, true) then adds = adds + 1 end end
  check(W.filters_at_start == 2 and adds == 1, "ai is put in once, got " .. adds)
  start({ props = { ["script-opts"] = { ["omnideck-interp"] = "off", ["omnideck-denoise"] = "no", ["omnideck-upscale"] = "gone" } } })
  check(chain() == "none" and #W.osd == 0, "nothing on, nothing said")
end)

scenario("a skip to a chapter goes without interpolation, which comes back", function()
  start({ props = { chapters = 5 } })
  W.keys["PGUP"](); advance(1)
  check(#W.ops == 1 and W.ops[1] == "add chapter 1", "nothing on: only the skip, got " .. table.concat(W.ops, "; "))
  key("F3"); key("PGUP")
  check(W.filters_at_skip == "omnidn" and labels() == "omnidn", "denoise alone is quick enough and stays")
  key("F4")
  local on, before = labels(), #W.ops
  check(on == "omnirate omnidn omniinterp", "interpolation and denoise run: " .. on)
  check(state().chapters == true, "OmniDeck can see that the script does the skips")
  W.keys["PGDWN"]()
  check(W.filters_at_skip == "" and W.ops[#W.ops] == "add chapter -1", "no filter during the skip, got " .. W.filters_at_skip)
  check(W.steps:find("vf remove @omniinterp; add chapter -1", 1, true) ~= nil, "in one step, or a picture 3 s ahead gets in between: " .. W.steps)
  check(state().interp == "smooth" and state().denoise, "both stay chosen")
  advance(0.2)
  check(labels() == "", "nor while mpv still looks for the place")
  advance(1.3)
  check(labels() == on, "then the same again, got " .. labels())
  for i = before + 1, #W.ops do check(not W.ops[i]:find("^seek"), "one skip, not a second one: " .. W.ops[i]) end
  local function adds() local n = 0; for _, op in ipairs(W.ops) do if op:find("omniinterp:", 1, true) then n = n + 1 end end; return n end
  local was = adds()
  W.keys["@"](); advance(0.05); W.keys["@"](); advance(0.1); W.msgs["omnideck-chapter"]("1"); advance(1.5)
  check(adds() == was + 1 and labels() == on, "three quick ones put it in once, got " .. adds() - was)
  W.props.chapters = 0; before = #W.ops
  W.keys["PGUP"](); advance(1)
  check(#W.ops == before + 1 and labels() == on, "a film without chapters: nothing changes")
end)

scenario("in a paused film interpolation waits until it goes on", function()
  start({})
  local function pause(on) W.props.pause = on; W.observers["pause"]("pause", on); advance(1.5) end
  pause(true)
  key("F3")
  check(labels() == "omnidn", "denoise can be seen on the paused picture")
  key("F4"); advance(5)
  check(labels() == "omnidn" and state().interp == "smooth", "chosen, but not put in: " .. labels())
  check(table.concat(W.osd, "|"):find("Interpolation: SMOOTH", 1, true) ~= nil, "and it says so")
  pause(false)
  check(labels() == "omnirate omnidn omniinterp", "it comes when the film goes on, got " .. labels())
  pause(true)
  key("F1")
  check(labels() == "", "off is off at once")
  pause(false)
  check(labels() == "" and state().interp == "off", "and stays off")
end)

scenario("Escape and a double click leave full screen on a desktop only", function()
  start({ env = { GAMESCOPE_WAYLAND_DISPLAY = "gamescope-0" } })
  check(W.keys.ESC and W.keys.MBTN_LEFT_DBL, "in the session both are taken")
  start({ env = { GAMESCOPE_WAYLAND_DISPLAY = false } })
  check(not W.keys.ESC and not W.keys.MBTN_LEFT_DBL, "on a desktop they are mpv's own")
end)

scenario("a film that starts in the middle gets interpolation once it runs", function()
  local opts = { ["omnideck-interp"] = "smooth", ["omnideck-denoise"] = "yes" }
  start({ props = { start = "47", ["script-opts"] = opts } })
  check(W.filters_at_start == 0, "the way there is a skip too, got " .. W.filters_at_start)
  check(labels() == "omnirate omnidn omniinterp", "then it is there, got " .. labels())
  start({ props = { start = "0", ["script-opts"] = opts } })
  check(W.filters_at_start == 3, "from the beginning it is there at once")
end)

if NO_FILTERS then
  scenario("an mpv without VapourSynth says so and keeps the other keys", function()
    start({ script = NO_FILTERS })
    for k, what in pairs({ F4 = "Interpolation", F3 = "Denoise" }) do
      key(k)
      check(W.osd[#W.osd]:find(what .. " needs an mpv with VapourSynth", 1, true), k .. " says why, got " .. W.osd[#W.osd])
      check(#W.vf == 0, k .. " adds no filter")
    end
    W.msgs["omnideck-interp"]("ai"); advance(2)
    check(#W.vf == 0 and state().active ~= "ai", "no way around it")
    key("F6"); check(W.props.deband == false, "deband still switches")
    key("F5"); check(state().scale == "regular", "scaling still switches, got " .. tostring(state().scale))
    key("F1"); check(W.props.deband == true and #W.vf == 0, "reset works")
    -- chosen with another mpv, or written in an mpv.conf of one's own
    start({ script = NO_FILTERS, props = { ["script-opts"] = { ["omnideck-interp"] = "smooth", ["omnideck-denoise"] = "yes", ["omnideck-stretch"] = "yes" } } })
    check(#W.vf == 0 and #W.ops == 0, "no filter from the episode before, got " .. table.concat(W.ops, "; "))
    check(state().interp == "off" and not state().denoise and W.props.panscan == 1.0, "the rest is taken over")
  end)
end

print(("%d checks passed, %d failed"):format(passed, failures))
os.exit(failures == 0 and 0 or 1)
