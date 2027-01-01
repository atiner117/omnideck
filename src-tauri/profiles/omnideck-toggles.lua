-- # omnideck-generated v1 — per-dimension playback toggles (replaces preset profiles).
-- Delete this first line to take ownership (OmniDeck stops rewriting the file).
-- {{TIER_INFO}}
--
-- One key per DIMENSION instead of one profile per combination — toggles compose:
--   F1  reset       everything off / back to defaults
--   F2  stretch     fill the screen (panscan) on/off
--   F3  denoise     KNLMeansCL on/off (composes with interpolation)
--   F4  interpolate off -> smooth (CPU, full display rate up to 1080p) -> ai (GPU RIFE) -> ultra
--                   (CPU optical flow) -> off. Playback starts with interpolation off; ai is opt-in.
--   F5  upscaling   high (ewa_lanczossharp) -> [GPU shaders, if installed] -> regular (spline36)
--                   -> off (bilinear)
--   F6  tone smooth deband (the 8-bit -> 10-bit gradient reconstruction) on/off
--   F9  status      show the current state of everything (engine, target, drops, VRAM, fallback)
--
-- ai = interpolate-rife.vpy: RIFE v4.6 on the GPU (TensorRT when pre-built engines exist, else
-- ncnn/Vulkan). When no GPU engine fits, the script reports CPU smooth or passthrough and this
-- script swaps the chain to the real interpolate-basic.vpy (or removes the entry), so a later seek
-- or the next file never restarts the GPU path behind its back. Runtime guards:
--   * VRAM preflight (only when nvidia-smi and coreutils `timeout` exist; bounded to 2 s): too
--     little free VRAM -> ncnn or CPU smooth.
--   * llm-guard: OFF unless explicitly configured, by the OMNIDECK_LLM_GUARD env var or
--     `script-opts=omnideck-llm_guard=<path>` in mpv.conf (an executable taking
--     `acquire|release <source>`). Then `<path> acquire omnideck-mpv` runs (bounded to 15 s)
--     before the GPU filter starts and `release` when ai stops running or mpv exits. Skipped for
--     a file with no judder-free RIFE target (that file runs on the CPU anyway).
--   * a filter error or GPU fault text in mpv's log -> CPU smooth, with the reason on the OSD;
--     any other filter failure, including that CPU smooth failing too -> native video.
--   * every CPU fallback is for sources up to 1080p only: a larger source takes most of the CPU, so
--     it falls back to native video instead (as interpolate-rife.vpy passes qhd/uhd through).
--   * NVIDIA Xid poll of the kernel journal (only when journalctl and nvidia-smi exist): an ncnn
--     device loss keeps returning frames without an error, so the log alone cannot see it.
--   * watchdog: frame drops above 1 % of output frames over 10 s -> a lower target, then smooth.
-- SELECTED vs RUNNING: F4 always cycles from the mode you selected. If ai falls back, the selection
-- stays ai (F9 shows "ai -> smooth"), the next F4 goes on to ultra, and the NEXT FILE tries ai again
-- (VRAM, source size and rate may differ per file). Within one file a fallback is final.
-- 24p on a 60/75/165 Hz panel has no judder-free RIFE multiple, so ai runs CPU smooth there.
--
-- F5 GPU shaders are NOT shipped (their licences differ from OmniDeck's). Drop any of
--   FSRCNNX_x2_8-0-4-1.glsl, FSRCNNX_x2_16-0-4-1.glsl, ravu-zoom-ar-r3.hook
-- into <this dir>/shaders/ or mpv's own ~~/shaders/ (usually ~/.config/mpv/shaders/) and they join
-- the F5 cycle. Each one is skipped for a cheaper one when it would exceed the GPU budget at the
-- current output frame rate; that is re-checked whenever the rate changes (F4, a fallback, a file).
--
-- Sync: the interpolation scripts count pictures at the rate the file declares. So mpv's `fps` filter
-- (@omnirate) always comes first and gives them exactly that: it repeats a picture that is missing and
-- drops one too many. Without it the picture leaves the sound (measured)
--   * by 1.7 to 3.4 s after an exact seek (a click on the seek bar, a chapter), because mpv then lets
--     the decoder skip pictures before the target;
--   * more and more in a file whose rate changes (phone videos, some anime): 10 s after 40 s of 30p in
--     a 24p file;
--   * with denoise on as well, by 0.4 to 1 s a minute in any Matroska file: its times are whole
--     milliseconds, denoise passes each picture's length on as the rate, and 24 fps became 23.8 or 24.4.
-- Until 2026-12 the script rebuilt the filter after every seek instead. That cured the seeks, but the
-- picture stood still for up to 4 s (9 s at 4K) after a plain skip: removing the filter lost the
-- pictures it held, and mpv went back a keyframe to get them again.

local mp = require "mp"
local utils = require "mp.utils"

local VPY = "{{PROFILE_DIR}}"
-- Interpolation (F4) and denoise (F3) are VapourSynth scripts. An mpv built without it keeps the rest.
local HAVE_FILTERS = "{{VAPOURSYNTH}}" ~= "no"
local NEEDS_FILTERS = "needs an mpv with VapourSynth"
local DISPLAY_FPS_HINT = tonumber("{{DISPLAY_FPS_HINT}}") or 0
local RIFE_VPY = VPY .. "/interpolate-rife.vpy"
local mypid = mp.get_property_number("pid", 0)
-- Same directory the .vpy writes to: $XDG_RUNTIME_DIR, else /run/user/<uid>. One file per mpv
-- process (the .vpy runs inside mpv, so its pid is ours): two players never share a status file.
local RUNTIME = os.getenv("XDG_RUNTIME_DIR")
if not RUNTIME then
  local f = io.open("/proc/self/status", "r")
  local uid = f and f:read("*a"):match("\nUid:%s*(%d+)")
  if f then f:close() end
  RUNTIME = uid and ("/run/user/" .. uid)
end
local STATUS_FILE = RUNTIME and string.format("%s/omnideck-interp-status-%d.json", RUNTIME, mypid)

-- ---- state ----------------------------------------------------------------
local INTERP = {
  { name = "off",    file = nil },
  { name = "smooth", file = VPY .. "/interpolate-basic.vpy" },
  { name = "ai",     file = RIFE_VPY },
  { name = "ultra",  file = VPY .. "/interpolate-ultra.vpy" },
}
local OFF, SMOOTH, AI, ULTRA = 1, 2, 3, 4
local interp = OFF -- the SELECTED mode (index into INTERP); F4 cycles from it
local eff = OFF    -- the RUNNING mode: differs from interp only while a selected ai fell back
local denoise = false
local stretch = false
-- Shader entries only join the cycle when their file is installed (see the header). cost_us =
-- fresh-pass VO time per output frame for a 720p source at 1080p output, measured from mpv's
-- vo-passes on ONE host (RTX 3090, 2026-12-16);
-- slower GPUs pay more, and the watchdog covers what the budget misses.
local UPSCALE = {
  { name = "high",       scale = "ewa_lanczossharp" },
  { name = "FSRCNNX 8",  scale = "ewa_lanczossharp", shader = "FSRCNNX_x2_8-0-4-1.glsl",  cost_us = 1470 },
  { name = "FSRCNNX 16", scale = "ewa_lanczossharp", shader = "FSRCNNX_x2_16-0-4-1.glsl", cost_us = 2370 },
  { name = "ravu",       scale = "ewa_lanczossharp", shader = "ravu-zoom-ar-r3.hook",     cost_us = 780 },
  { name = "regular",    scale = "spline36" },
  { name = "off",        scale = "bilinear" },
}
local upscale = 1
-- Shader admission: cost_us x output fps <= 35 % of a second of GPU time, shrunk by RIFE's share
-- of its usable capacity while ai runs on the GPU (720p TRT x6 + FSRCNNX 8 passed a looser rule
-- and dropped frames after ~25 s on the TV). 4K output costs ~4x the pixels (an estimate).
local BUDGET_US, UHD_COST_FACTOR = 350000, 4
local scale_eff, scale_note, shader_applied = nil, nil, nil
-- estimated-vf-fps still averages the old rate for a moment after a chain or file change
-- (rate_mark); until it settles the rate is taken from the mode. checked_fps = the last rate the
-- budget was checked at.
local RATE_SETTLE = 1.5
local rate_mark, checked_fps = -1e9, 0

-- VRAM need per engine/class (MiB); interpolate-rife.vpy's NEED_MIB_SPEC line overrides these.
local need = { trt = { sd = 3072, fhd = 4096, uhd = 11264 },
               ncnn = { sd = 2048, fhd = 2048, qhd = 3072, uhd = 5120 } }
local cur = { ud = nil, epoch = 0, status = nil, poll = nil }
local last_status_time = 0 -- `time` of the newest status consumed: only strictly newer ones count
local last_reason = nil
local ai_engine_pref = os.getenv("OMNIDECK_AI_ENGINE") -- tests: trt | ncnn
local ai_force_hz = nil   -- drills: force a target (user-data f<hz>)
local rung = {}           -- per resolution class: target cap (Hz) the watchdog stepped down to
local steps_this_file = 0
local drops_ring = {}     -- {time, frame-drop-count} every 2 s, for F9 "drops 10s"
local wd = { start = 0, samples = {} }
local xid_since, xid_tick = nil, 0
local recovering, guard_held = false, false
local ignore_option_errors_until = 0
local swap_marker, swap_marker_until, swap_count = nil, 0, 0 -- see remove_failed
local seek_epoch = nil
local vram_cache, status_shown_at = nil, -1e9
local running, waiting = false, nil   -- see change_vf
local until_it_moves

-- Optional host tools, looked up once on PATH; every use is skipped cleanly when absent.
local function which(name)
  for dir in (os.getenv("PATH") or ""):gmatch("[^:]+") do
    local info = utils.file_info(dir .. "/" .. name)
    if info and info.is_file then return dir .. "/" .. name end
  end
  return nil
end
local NVIDIA_SMI = which("nvidia-smi")
local JOURNALCTL = which("journalctl")
local TIMEOUT = which("timeout")
-- llm-guard is host-specific (it stops other GPU services): explicit opt-in only, never PATH.
local LLM_GUARD = os.getenv("OMNIDECK_LLM_GUARD")
if not LLM_GUARD or LLM_GUARD == "" then
  local so = mp.get_property_native("script-opts", {})
  LLM_GUARD = type(so) == "table" and so["omnideck-llm_guard"] or nil
end
if LLM_GUARD then
  local info = LLM_GUARD ~= "" and utils.file_info(LLM_GUARD)
  if not (info and info.is_file) then LLM_GUARD = nil end
end

do
  local f = io.open(RIFE_VPY, "r")
  local text = f and f:read("*a") or ""
  if f then f:close() end
  local spec = text:match('NEED_MIB_SPEC%s*=%s*"([^"]+)"')
  for eng, list in (spec or ""):gmatch("(%a+):([^;]+)") do
    need[eng] = need[eng] or {}
    for cls, mib in list:gmatch("(%a+)=(%d+)") do need[eng][cls] = tonumber(mib) end
  end
end

local function osd(msg, secs) mp.osd_message(msg, secs or 1.6) end
local function mark_rate() rate_mark = mp.get_time() end
-- All filters out, and `go` in the same step: a command for mpv, or else to where the film is now. True if
-- it goes there. A filter holds 2 to 3 s of pictures, and they are lost with it: the sound went on, and the
-- picture stood still for 3 to 6 s until it had caught up (measured). So mpv reads those pictures again.
-- Two steps were one too many: a picture that mpv took in between is 3 s ahead, and it stayed for these 3 s
-- before anything else happened, with hardware decoding one time in three. mpv answered nobody meanwhile.
local function take_out(go)
  local steps = {}
  for _, vf in ipairs(mp.get_property_native("vf", {})) do
    if vf.label == "omnirate" or vf.label == "omnidn" or vf.label == "omniinterp" then
      steps[#steps + 1] = "no-osd vf remove @" .. vf.label
    end
  end
  if #steps > 0 then
    mark_rate()
    if not go and mp.get_property_bool("seekable") then go = "no-osd seek 0 relative+exact" end
  end
  if go then steps[#steps + 1] = go end
  if #steps > 0 then mp.command(table.concat(steps, "; ")) end
  return go ~= nil
end

-- Blocking subprocess, always bounded: without coreutils `timeout` it is not run at all.
local function run_bounded(secs, args)
  if not TIMEOUT then return nil end
  local full = { TIMEOUT, "-k", "1", tostring(secs) }
  for _, a in ipairs(args) do full[#full + 1] = a end
  return mp.command_native({ name = "subprocess", args = full, playback_only = false,
                             capture_stdout = true, capture_stderr = true })
end
local SMI_ARGS = { "--query-gpu=memory.free", "--format=csv,noheader,nounits" }
local function parse_smi(r)
  return r and r.status == 0 and tonumber((r.stdout or ""):match("%d+")) or nil
end

local function read_status()
  if not STATUS_FILE then return nil end
  local f = io.open(STATUS_FILE, "r")
  if not f then return nil end
  local st = utils.parse_json(f:read("*a") or "")
  f:close()
  if type(st) ~= "table" or st.pid ~= mypid then return nil end
  return st
end
local function ai_gpu_active()
  return eff == AI and cur.status ~= nil and (cur.status.engine == "trt" or cur.status.engine == "ncnn")
end
-- The state for others over IPC (`user-data/omnideck-toggles`; pcall: older mpv lacks it): OmniDeck
-- reads what is switched on, for the next episode (`take_over`), the tests read all of it.
-- interp = the selected mode, active = the running one.
local function publish()
  local st = cur.status or {}
  pcall(mp.set_property_native, "user-data/omnideck-toggles", {
    interp = INTERP[interp].name, denoise = denoise, stretch = stretch, upscale = UPSCALE[upscale].name,
    deband = mp.get_property_bool("deband") or false, active = INTERP[eff].name, ud = cur.ud or "", engine = st.engine or "",
    target = st.target or 0, k = st.k or 0, cls = st.cls or "", status_reason = st.reason or "",
    reason = last_reason or "", scale = scale_eff and scale_eff.name or "", scale_note = scale_note or "",
    status_time = st.time or 0, chapters = true })   -- chapters: `omnideck-chapter` is there (OmniDeck's film.rs)
end

-- ---- AI sizing + preflight ------------------------------------------------------
local function display_size()
  local w = mp.get_property_number("display-width")
  local h = mp.get_property_number("display-height")
  if w and h and w > 0 and h > 0 then return w, h end
  return nil
end
-- Source size. At file-loaded `video-params` still describes the PREVIOUS file (it is only set
-- after the first decoded frame), so the selected video track's demuxer size comes first.
-- In `take_over` no track is selected yet: then it is the first one.
local function video_track()
  local first
  for _, t in ipairs(mp.get_property_native("track-list", {})) do
    if t.type == "video" and (t["demux-w"] or 0) > 0 and (t["demux-h"] or 0) > 0 then
      if t.selected then return t end
      first = first or t
    end
  end
  return first
end
local function source_size()
  local t = video_track()
  if t then return t["demux-w"], t["demux-h"] end
  local w, h = mp.get_property_number("video-params/w"), mp.get_property_number("video-params/h")
  if w and h and w > 0 and h > 0 then return w, h end
  return 1920, 1080
end
-- Size and class of the frame the .vpy interpolates (after its display-bound downscale).
local function classes()
  local w, h = source_size()
  local dw, dh = display_size()
  if dw then
    local factor = math.min(1, dw / w, dh / h)
    w, h = math.max(4, math.floor(w * factor / 4) * 4), math.max(4, math.floor(h * factor / 4) * 4)
  end
  local trt = (w <= 1280 and h <= 736) and "sd" or ((w <= 1920 and h <= 1088) and "fhd" or
              ((w <= 3840 and h <= 2176) and "uhd" or nil))
  local ncnn = (w <= 1280 and h <= 736) and "sd" or ((w <= 1920 and h <= 1088) and "fhd" or
               ((w <= 2560 and h <= 1440) and "qhd" or "uhd"))
  return trt, ncnn
end
local function vram_free()
  local o = tonumber(os.getenv("OMNIDECK_VRAM_FREE_MIB") or "")
  if o then return o end
  if not NVIDIA_SMI then return nil end
  local free = parse_smi(run_bounded(2, { NVIDIA_SMI, SMI_ARGS[1], SMI_ARGS[2] }))
  if free then vram_cache = free end
  return free
end
local function guard_release_detached()
  mp.command_native({ name = "subprocess", args = { LLM_GUARD, "release", "omnideck-mpv" },
                      playback_only = false, detach = true })
end
local function guard_acquire()
  if not LLM_GUARD or guard_held then return end
  -- synchronous: the other GPU services must be gone before RIFE allocates; bounded to 15 s
  local r = run_bounded(15, { LLM_GUARD, "acquire", "omnideck-mpv" })
  if r and r.status == 0 then guard_held = true; return end
  -- failed or timed out: it may have registered us before failing, so undo that (release is
  -- idempotent) and run unguarded
  if r then guard_release_detached() end
end
local function guard_release()
  if not guard_held then return end
  guard_held = false
  guard_release_detached()
end
local function set_eff(i)
  eff = i
  if i ~= AI then guard_release() end
end
-- Display rate as interpolate-rife.vpy resolves it: env > the live rate > the rate baked at render.
local function display_hz()
  local e = tonumber(os.getenv("OMNIDECK_DISPLAY_FPS") or "")
  if e and e > 30 then return e end
  local d = mp.get_property_number("display-fps")
  if d and d > 30 then return d end
  return DISPLAY_FPS_HINT > 30 and DISPLAY_FPS_HINT or 60
end
-- Mirrors interpolate-rife.vpy clean_ks() (capacity aside): can this file get a judder-free GPU
-- target at all? Only decides whether the opt-in llm-guard is worth stopping services for; the
-- .vpy still makes the real decision.
local function gpu_target_possible()
  if ai_force_hz then return true end
  local src = mp.get_property_number("container-fps") or (video_track() or {})["demux-fps"] or 0
  if src <= 1 or src >= 59 then return false end
  local hz = display_hz()
  local cap = hz <= 144.5 and hz or hz / 2
  for k = 2, 24 do
    local t = src * k
    if t > cap + 0.01 then break end
    local n = math.floor(hz / t + 0.5)
    if n >= 1 and math.abs(hz / t - n) <= 0.01 * n then return true end
  end
  return false
end
-- The CPU fallback for this file: SMOOTH (interpolate-basic.vpy, full source size) only up to 1080p;
-- above that native video, like interpolate-rife.vpy's passthrough for qhd/uhd.
local function cpu_fallback()
  local w, h = source_size()
  if w > 1920 or h > 1088 then return OFF, string.format(" (%dx%d source: native video)", w, h) end
  return SMOOTH, ""
end

-- Returns the engine request ("auto" | "trt" | "ncnn"), or nil + the reason to stay on the CPU.
-- Without nvidia-smi (AMD/Intel, or no NVIDIA tools) there is nothing to check: the .vpy decides.
local function preflight()
  if gpu_target_possible() then guard_acquire() end
  local free = vram_free()
  if not free then return ai_engine_pref or "auto", nil end
  local tc, nc = classes()
  local gib = free / 1024
  if ai_engine_pref ~= "ncnn" and tc and free >= need.trt[tc] then return ai_engine_pref or "auto", nil end
  if ai_engine_pref ~= "trt" and nc and free >= (need.ncnn[nc] or 1e9) then
    return "ncnn", (tc and ai_engine_pref ~= "ncnn")
      and string.format("VRAM %.1f GiB free < %.0f GiB for TRT %s", gib, need.trt[tc] / 1024, tc) or nil
  end
  return nil, string.format("GPU busy (%.1f GiB free)", gib)
end

-- ---- F5 shaders -------------------------------------------------------------------
local function shader_path(name)
  for _, dir in ipairs({ VPY .. "/shaders", mp.command_native({ "expand-path", "~~/shaders" }) or "" }) do
    local info = dir ~= "" and utils.file_info(dir .. "/" .. name)
    if info and info.is_file then return dir .. "/" .. name end
  end
  return nil
end
local function upscale_ratio()
  local dw = mp.get_property_number("video-out-params/dw") or mp.get_property_number("video-params/dw")
  local dh = mp.get_property_number("video-out-params/dh") or mp.get_property_number("video-params/dh")
  local W, H = display_size()
  W = W or mp.get_property_number("osd-width")
  H = H or mp.get_property_number("osd-height")
  if not dw or not dh or not W or not H or dw <= 0 or dh <= 0 or W <= 0 then return nil end
  return math.min(W / dw, H / dh)
end
-- The output rate as reported: the AI target or mpv's settled estimate, else nil.
local function measured_fps()
  local st = cur.status
  if eff == AI and st and st.target and st.target > 0 then return st.target end
  if mp.get_time() - rate_mark < RATE_SETTLE then return nil end
  local f = mp.get_property_number("estimated-vf-fps", 0)
  return f > 1 and f or nil
end
-- The rate the running mode aims for (interpolate-basic/-ultra.vpy; a large source may end up lower).
local function expected_fps()
  local src = mp.get_property_number("container-fps", 24) or 24
  if src > 59 or (eff ~= SMOOTH and eff ~= ULTRA) then return src end
  local hz = display_hz()
  return math.max(src, (eff == ULTRA and hz > 100) and hz / 2 or hz)
end
local function out_fps() return measured_fps() or expected_fps() end
-- Replace only OUR entry in glsl-shaders: a user's own shaders from mpv.conf stay.
local function set_shader(path)
  if shader_applied == path then return end
  local list = {}
  for _, s in ipairs(mp.get_property_native("glsl-shaders", {})) do
    if s ~= shader_applied then list[#list + 1] = s end
  end
  if path then list[#list + 1] = path end
  mp.set_property_native("glsl-shaders", list)
  shader_applied = path
end
local apply_scale
-- Re-check a shader's budget after the output rate changed; plain scalers need no re-check
-- (and re-setting `scale` would override a user's own choice on every file).
local function reapply_scale()
  if UPSCALE[upscale].shader or shader_applied then apply_scale(false) end
end
-- From the 2 s tick: catches every rate change the mode alone does not tell (a file with another
-- rate, ultra's pixel budget, a filter that passes the source through).
local function recheck_scale()
  if mp.get_property_bool("pause") or mp.get_property_bool("seeking") then return end
  local fps = measured_fps()
  if fps and math.abs(fps - checked_fps) > 0.05 * checked_fps then reapply_scale() end
end
-- For the OSD line of an interpolation change that made the shader step down.
local function scale_warning()
  return scale_eff and scale_eff ~= UPSCALE[upscale] and scale_note and ("\nUpscaling: " .. scale_note) or ""
end
function apply_scale(announce)
  checked_fps = out_fps()
  local want = UPSCALE[upscale]
  local eff_scale, note = want, nil
  local path = want.shader and shader_path(want.shader)
  if want.shader and not path then
    eff_scale, note = UPSCALE[1], want.shader .. " not installed"
  elseif want.shader then
    local ratio = upscale_ratio()
    if ratio and ratio < 1.01 then
      note = "no upscaling at this resolution"
    else
      local load = 0
      if ai_gpu_active() and (cur.status.cap or 0) > 0 then
        load = math.min(0.9, (cur.status.synth_rate or 0) / ((cur.status.headroom or 0.7) * cur.status.cap))
      end
      local W = display_size()
      local factor = (W and W >= 3000) and UHD_COST_FACTOR or 1
      local fps, budget = checked_fps, BUDGET_US * (1 - load)
      local function fits(s) return s.cost_us * factor * fps <= budget end
      if not fits(want) then
        eff_scale = UPSCALE[1]
        for _, s in ipairs(UPSCALE) do
          if s.shader and s.cost_us < want.cost_us and fits(s) and shader_path(s.shader)
             and (not eff_scale.shader or s.cost_us > eff_scale.cost_us) then
            eff_scale = s
          end
        end
        note = string.format("%s over GPU budget at %.0f fps -> %s", want.name, fps, eff_scale.name)
      end
    end
  end
  if mp.get_property("scale") ~= eff_scale.scale then mp.set_property("scale", eff_scale.scale) end
  set_shader(eff_scale.shader and shader_path(eff_scale.shader) or nil)
  local changed = scale_eff ~= eff_scale or scale_note ~= note
  scale_eff, scale_note = eff_scale, note
  if announce then
    osd("Upscaling: " .. want.name:upper() .. " (" .. eff_scale.scale ..
        (eff_scale.shader and (" + " .. eff_scale.shader) or "") .. ")" .. (note and ("\n" .. note) or ""))
  elseif changed and note and eff_scale ~= want then
    osd("Upscaling: " .. note, 3)
  end
  publish()
end

-- ---- vf chain -------------------------------------------------------------
-- Labeled entries so each dimension owns its slot; rebuild keeps a fixed order
-- (denoise feeds interpolation — denoising retimed frames would cost 2-7x more).

local rebuild_vf
-- A failed filter is being replaced. Its own error lines may still be queued for us, and its
-- replacement's errors must not be lost with them. mpv delivers the log in order and removing the
-- filter waits for its last frame, so a line of our own written in between separates the two exactly.
local function remove_failed(reason)   -- for rebuild_vf: true if mpv reads the pictures again
  local goes = take_out()
  swap_count = swap_count + 1
  swap_marker = string.format("filter replaced #%d", swap_count)
  swap_marker_until = mp.get_time() + 1.0   -- in case the line is dropped (log buffer overflow)
  mp.msg.warn(swap_marker .. ": " .. reason)
  return goes
end
-- ai stops running for this file: `to` is SMOOTH (interpolate-basic.vpy) or OFF (no entry). The
-- selection stays ai; the next file tries ai again.
local function fall_back(to, reason, msg)
  if to == SMOOTH then
    local note
    to, note = cpu_fallback()
    if to == OFF then
      reason, msg = reason .. note, msg:gsub("%-> smooth %(CPU%)", "-> native video") .. note
    end
  end
  last_reason = reason
  xid_since = nil   -- the next AI run polls from its own start, not from this fault's Xid line
  set_eff(to)
  rebuild_vf("fallback", remove_failed(reason))
  osd(msg .. scale_warning(), 4)
end

-- A status the .vpy wrote for our current entry: at its init, and again after every seek.
local function apply_status(st, announce)
  local prev = cur.status
  cur.status = st
  local fmt = function(v) return string.format("%.2f", v or 0) end
  if st.engine == "trt" or st.engine == "ncnn" then
    xid_since = xid_since or os.time()
    if st.reason ~= "ok" then last_reason = st.reason end
    if announce or not prev or prev.engine ~= st.engine or prev.target ~= st.target then
      osd(string.format("Interpolation: AI (%s RIFE v4.6, %s %s -> %s)%s", st.engine:upper(), st.cls or "",
          fmt(st.src_fps), fmt(st.target), st.reason ~= "ok" and ("\n(" .. tostring(st.reason) .. ")") or ""), 4)
    end
    reapply_scale()
    publish()
  elseif st.engine == "mvtools" then
    fall_back(SMOOTH, "AI unavailable (" .. tostring(st.reason or "?") .. ")",
              "AI interp unavailable (" .. tostring(st.reason or "?") .. ") -> smooth (CPU)")
  else
    fall_back(OFF, "AI passthrough (" .. tostring(st.reason or "?") .. ")",
              "AI interp: passthrough (" .. tostring(st.reason or "?") .. ")" ..
              (st.hint and ("\n" .. st.hint) or ""))
  end
end

-- interpolate-rife.vpy writes its status at script init (TRT uhd init takes ~2 s).
local function start_status_poll(epoch, announce)
  if cur.poll then cur.poll:kill(); cur.poll = nil end
  if eff ~= AI or not cur.ud then return end
  local tries, ud = 0, cur.ud
  local poll
  poll = mp.add_periodic_timer(0.5, function()
    if cur.poll ~= poll or eff ~= AI then poll:kill(); return end
    if not running then return end   -- the answer may be to change the filters
    tries = tries + 1
    local st = read_status()
    local t = st and tonumber(st.time) or 0
    if st and st.options == ud and t > last_status_time and t >= epoch - 1 then
      poll:kill(); cur.poll = nil
      last_status_time = t
      apply_status(st, announce)
    elseif tries >= 16 then
      poll:kill(); cur.poll = nil
    end
  end)
  cur.poll = poll
end

-- See Sync above. A file that declares no rate gets the one the scripts assume then.
local RATE = "@omnirate:lavfi=[fps='if(gt(source_fps,1),source_fps,24000/1001)']"
local DENOISE = "@omnidn:vapoursynth=" .. VPY .. "/denoise.vpy"
local function append_interp_entry(file, ud)
  mark_rate()
  -- `add`, not `append`: only that takes several at once, and each change of the chain costs a hitch
  local entry = RATE .. (denoise and "," .. DENOISE or "") .. ",@omniinterp:vapoursynth=file=" .. file
  -- user-data is a newer vf_vapoursynth option; an mpv without it fails the append, so retry (the
  -- .vpy then just skips the display-size downscale and the engine/target hints). The rejected
  -- option's error lines are not a filter fault.
  if ud and ud ~= "" then
    if not mp.commandv("vf", "add", entry .. ":user-data=" .. ud) then
      ignore_option_errors_until = mp.get_time() + 1.0
      ud = ""
      mp.commandv("vf", "add", entry)
    end
  else
    ud = nil
    mp.commandv("vf", "add", entry)
  end
  cur.ud, cur.epoch, cur.status = ud, os.time(), nil
  wd.start, wd.samples = mp.get_time(), {}
  if cur.poll then cur.poll:kill(); cur.poll = nil end
  if file == RIFE_VPY then start_status_poll(cur.epoch, true) end
  publish()
end

-- ctx: "enter" (F4 / new file: run the preflight), "step" (watchdog: keep the engine),
-- "fallback". Appends the entry for the RUNNING mode (eff), with the even rate and denoise before it.
local function append_interp(ctx)
  local q = INTERP[eff]
  if not q.file then cur.ud, cur.status = nil, nil; publish(); return end
  if eff ~= AI then append_interp_entry(q.file, nil); return end
  local eng, why
  if ctx == "step" then
    eng = (cur.ud or ""):match("%-e(%a+)") or ai_engine_pref or "auto"
  else
    eng, why = preflight()
  end
  if not eng then
    local to, note = cpu_fallback()
    last_reason = "AI skipped: " .. why .. note
    set_eff(to)
    osd("AI interp skipped: " .. why .. (to == OFF and (" -> native video" .. note) or " -> smooth (CPU)"), 4)
    if to == SMOOTH then append_interp_entry(INTERP[SMOOTH].file, nil) else cur.ud, cur.status = nil, nil; publish() end
    return
  end
  if why then last_reason = why end
  local ud = "ai"
  local dw, dh = display_size()
  if dw then ud = ud .. string.format("-d%dx%d", dw, dh) end
  if eng == "trt" or eng == "ncnn" then ud = ud .. "-e" .. eng end
  local tc, nc = classes()
  local cls = tc or nc
  if ai_force_hz then ud = ud .. "-f" .. ai_force_hz
  elseif rung[cls] then ud = ud .. "-t" .. rung[cls] end
  append_interp_entry(RIFE_VPY, ud)
end

function rebuild_vf(ctx, goes)   -- goes: they are out already, see remove_failed
  if goes == nil then goes = take_out() end
  mark_rate()
  -- The new ones come when the film is there. mpv reads from the last keyframe on, and in the chain already
  -- they had to work through all of that: the picture stood still for up to 10 s, by the distance (measured).
  if goes and (denoise or INTERP[eff].file) then
    if waiting ~= "enter" then waiting = ctx or "enter" end
    publish()
    until_it_moves()
    return
  end
  append_interp(ctx or "enter")
  if denoise and not INTERP[eff].file then mp.commandv("vf", "append", DENOISE) end
  reapply_scale()
end

-- A GPU fault or filter error while ai runs: CPU smooth for the rest of this file.
local function ai_fault(reason)
  if recovering then return end
  recovering = true
  fall_back(SMOOTH, reason, "AI interp failed (" .. reason .. ") -> smooth (CPU)")
  recovering = false
end

local function step_down(why)
  local st = cur.status
  steps_this_file = steps_this_file + 1
  if st and (st.k or 2) > 2 and steps_this_file <= 2 then
    last_reason = "AI too slow (" .. why .. ")"
    local tc, nc = classes()          -- the same key append_interp looks up
    rung[tc or nc] = math.floor(st.target) - 1
    ai_force_hz = nil
    osd("AI interp too slow (" .. why .. ") -> lower target", 4)
    rebuild_vf("step")
  else
    fall_back(SMOOTH, "AI too slow (" .. why .. ")", "AI interp too slow (" .. why .. ") -> smooth (CPU)")
  end
end

-- ---- watchdog + Xid poll ------------------------------------------------------
local function poll_xid()
  -- An NVIDIA Xid (device fault) reaches mpv silently when ncnn keeps returning (garbage) frames.
  -- Reading the kernel journal needs the systemd-journal/adm group; without it the poll finds nothing.
  -- Bounded like every other subprocess here (a wedged journal must not pile up children).
  if not (JOURNALCTL and NVIDIA_SMI and TIMEOUT and xid_since) then return end
  mp.command_native_async({ name = "subprocess", playback_only = false, capture_stdout = true,
    capture_stderr = true, args = { TIMEOUT, "-k", "1", "5", JOURNALCTL, "-k", "-q", "--no-pager", "-o",
    "cat", "--since", "@" .. xid_since, "-g", "NVRM: Xid" } }, function(ok, r)
    if not ok or not r or not r.stdout or not ai_gpu_active() then return end
    for line in r.stdout:gmatch("[^\n]+") do
      -- this process's channel, or Xid 79 (GPU fell off the bus: no pid in the line)
      if line:find("pid=" .. mypid .. ",", 1, true) or line:find(": 79,", 1, true) then
        local code = line:match("Xid %b(): (%d+)")
        ai_fault("GPU fault: Xid" .. (code and (" " .. code) or ""))
        return
      end
    end
  end)
end

local function watchdog_tick()
  recheck_scale()
  local now = mp.get_time()
  local drops = mp.get_property_number("frame-drop-count")
  if drops then
    drops_ring[#drops_ring + 1] = { now, drops }
    while #drops_ring > 0 and now - drops_ring[1][1] > 10.5 do table.remove(drops_ring, 1) end
  end
  if not ai_gpu_active() then return end
  xid_tick = xid_tick + 1
  if xid_tick % 2 == 0 then poll_xid() end
  if mp.get_property_bool("pause") or mp.get_property_bool("paused-for-cache") or mp.get_property_bool("seeking") then
    wd.start, wd.samples = now, {}
    return
  end
  if now - wd.start < 8 then return end
  local est = mp.get_property_number("estimated-vf-fps")
  if not est or not drops then return end
  table.insert(wd.samples, { now, est, drops })
  while #wd.samples > 0 and now - wd.samples[1][1] > 10.5 do table.remove(wd.samples, 1) end
  local first, last = wd.samples[1], wd.samples[#wd.samples]
  if #wd.samples < 5 or last[1] - first[1] < 7.5 then return end
  local T = cur.status.target or 0
  local sum = 0
  for _, s in ipairs(wd.samples) do sum = sum + s[2] end
  -- estimated-vf-fps stays at T while RIFE starves (measured on the TV); the drop counter is
  -- what actually trips. 1 % of the output frames in the window.
  local mean, ddrop, span = sum / #wd.samples, last[3] - first[3], last[1] - first[1]
  if ddrop > 0.01 * T * span or mean < 0.97 * T then
    step_down(string.format("%.1f/%.1f fps, %d drops/%.0fs", mean, T, ddrop, span))
  end
end
mp.add_periodic_timer(2, watchdog_tick)

-- ---- toggles ---------------------------------------------------------------
-- A key answers at once, but the filters change only while the picture moves: not between the first
-- picture and the second, at a start or after a seek (there mpv's gpu-next output stood still for 10 s,
-- seen on a graphics card without free memory for it), and not once per press when several come
-- quickly. In a paused film nothing moves, so it does not wait, except for interpolation: mpv would read
-- on from the last keyframe through it, only to show the same picture, and the film then stood still for
-- up to 12 s when it went on.
local settle, change_vf
local function not_running()
  running = false
  if settle then settle:kill(); settle = nil end
end
function until_it_moves()
  not_running()
  local from = mp.get_property_number("time-pos", 0)
  settle = mp.add_periodic_timer(0.05, function()
    if mp.get_property_bool("seeking") then return end
    if not mp.get_property_bool("pause") and mp.get_property_number("time-pos", from) < from + 0.1 then return end
    settle:kill(); settle = nil
    running = true
    local ctx = waiting
    waiting = nil
    if ctx then change_vf(ctx) end
  end)
end
mp.register_event("start-file", not_running)
mp.register_event("seek", not_running)
mp.register_event("playback-restart", until_it_moves)
function change_vf(ctx)   -- "enter": to the mode selected now; "step": with the running one
  local to = ctx == "enter" and interp or eff
  if not running or (INTERP[to].file and mp.get_property_bool("pause")) then
    if waiting ~= "enter" then waiting = ctx end
    publish()
    return false
  end
  if ctx == "enter" then set_eff(interp) end
  rebuild_vf(ctx)
  until_it_moves()   -- the next key too: three quick presses are one or two changes
  return true
end

mp.observe_property("pause", "bool", function(_, paused)
  if not paused and waiting then until_it_moves() end
end)

-- A skip to a chapter goes to its very first picture, so mpv reads from the keyframe before it, and the
-- interpolation worked through all of that: the picture stood still for 2 to 14 s, by the distance
-- (measured). So the filters are out for the skip. They come back once the film moves.
local function skip_chapter(n, quietly)
  local skip = (quietly and "no-osd " or "") .. "add chapter " .. n
  if INTERP[eff].file and mp.get_property_number("chapters", 0) > 0 then
    if waiting ~= "enter" then waiting = "step" end
    take_out(skip)
    publish()
    until_it_moves()
  else
    mp.command(skip)
  end
end

local function set_interp(i)
  if INTERP[i].file and not HAVE_FILTERS then osd("Interpolation " .. NEEDS_FILTERS, 4); return end
  interp = i
  if i == AI then steps_this_file = 0 end
  local done = change_vf("enter")
  local extra = ({ [2] = " (CPU)", [3] = " (GPU RIFE; checking...)",
                   [4] = " (CPU optical flow)" })[i] or ""
  if eff == i or not done then
    osd("Interpolation: " .. (i == AI and "AI" or INTERP[i].name:upper()) .. extra .. scale_warning())
  end -- else the preflight already showed why ai is running as smooth
end

local function cycle_interp()
  set_interp(interp % #INTERP + 1)   -- from the SELECTION, never from a fallback
end

local function toggle_denoise()
  if not HAVE_FILTERS then osd("Denoise " .. NEEDS_FILTERS, 4); return end
  denoise = not denoise
  change_vf("step")
  osd("Denoise: " .. (denoise and "ON" or "OFF"))
end

local function toggle_stretch()
  stretch = not stretch
  mp.set_property_number("panscan", stretch and 1.0 or 0.0)
  publish()
  osd("Stretch to fill: " .. (stretch and "ON" or "OFF"))
end

-- Entries whose shader is not installed are skipped, so without shaders the cycle is unchanged.
local function cycle_upscale()
  repeat
    upscale = upscale % #UPSCALE + 1
  until not UPSCALE[upscale].shader or shader_path(UPSCALE[upscale].shader)
  apply_scale(true)
end

local function toggle_deband()
  local v = not mp.get_property_bool("deband")
  mp.set_property_bool("deband", v)
  publish()
  osd("Tone smoothing (deband): " .. (v and "ON" or "OFF"))
end

local function reset_all()
  interp, denoise, stretch, upscale = OFF, false, false, 1
  change_vf("enter")
  mp.set_property_number("panscan", 0.0)
  apply_scale(false)
  mp.set_property_bool("deband", true) -- generated mpv.conf default
  publish()
  osd("Playback filters: reset (all off, defaults restored)")
end

local function render_status()
  local st = cur.status
  local mode = INTERP[interp].name
  if eff ~= interp then mode = mode .. " -> " .. INTERP[eff].name .. " (fallback)" end
  local detail = ""
  if eff == AI and st then
    if st.engine == "trt" or st.engine == "ncnn" then
      detail = string.format(" %s v4.6 %s %.2f->%.2f", st.engine:upper(), st.cls or "", st.src_fps or 0, st.target or 0)
    end
  end
  local drops10 = 0
  if #drops_ring > 1 then drops10 = drops_ring[#drops_ring][2] - drops_ring[1][2] end
  osd(string.format(
    "interp %s%s (est %.2f fps) · drops 10s %d%s\nupscale %s%s · denoise %s · deband %s · stretch %s%s",
    mode, detail, mp.get_property_number("estimated-vf-fps", 0), drops10,
    vram_cache and string.format(" · VRAM free %.1f GiB", vram_cache / 1024) or "",
    scale_eff and scale_eff.name or UPSCALE[upscale].name, scale_note and (" (" .. scale_note .. ")") or "",
    denoise and "on" or "off",
    mp.get_property_bool("deband") and "on" or "off",
    stretch and "on" or "off",
    last_reason and ("\nlast fallback: " .. last_reason) or ""), 4)
end
-- F9 never blocks: it shows the last VRAM reading at once and refreshes it in the background
-- (nvidia-smi can hang for a long time after a GPU fault, exactly when F9 gets pressed).
local function show_status()
  status_shown_at = mp.get_time()
  render_status()
  if not (NVIDIA_SMI and TIMEOUT) then return end
  local args = { TIMEOUT, "-k", "1", "2", NVIDIA_SMI, SMI_ARGS[1], SMI_ARGS[2] }
  mp.command_native_async({ name = "subprocess", args = args, playback_only = false,
                            capture_stdout = true, capture_stderr = true }, function(ok, r)
    local free = ok and parse_smi(r) or nil
    if free and free ~= vram_cache then
      vram_cache = free
      if mp.get_time() - status_shown_at < 3.5 then render_status() end
    end
  end)
end

-- ---- seek handling ------------------------------------------------------------------
-- ai: mpv re-creates the script on every seek, so the status is re-read once playback restarts (the
-- engine or target can differ from before).
mp.register_event("seek", function()
  wd.start, wd.samples = mp.get_time(), {}
  mark_rate()
  if eff == AI then seek_epoch = seek_epoch or os.time() end
end)
mp.register_event("playback-restart", function()
  wd.start, wd.samples = mp.get_time(), {}
  if eff == AI then
    -- Also when no status was ever read: the script runs on the first decoded frame, and a stream
    -- that stalls before it outlasts the poll started at file-loaded.
    if (seek_epoch or not cur.status) and not cur.poll then
      start_status_poll(seek_epoch or cur.epoch, not cur.status)
    end
  end
  seek_epoch = nil
end)

-- What was on in the episode before, from OmniDeck as script-opts (`omnideck-interp=smooth`,
-- `omnideck-denoise=yes`, …). In an mpv.conf of your own they are what every film starts with. Once,
-- for the first file: from then on the keys decide. In a hook, because mpv waits for that: from
-- "file-loaded" the filter came after the first picture, and one start in four stood still for 10 s
-- (the picture output did not come back from the change of format so early).
local before = mp.get_property_native("script-opts", {})
local taken = false
local function take_over()
  if not before then return end
  local function opt(k) return type(before) == "table" and before["omnideck-" .. k] or nil end
  local said = {}
  for i, q in ipairs(INTERP) do
    if i ~= OFF and HAVE_FILTERS and q.name == opt("interp") then interp = i; said[#said + 1] = "interpolation " .. q.name end
  end
  if HAVE_FILTERS and opt("denoise") == "yes" then denoise = true; said[#said + 1] = "denoise" end
  if opt("stretch") == "yes" then
    stretch = true; said[#said + 1] = "fill the screen"
    mp.set_property_number("panscan", 1.0)
  end
  for i, s in ipairs(UPSCALE) do
    if i ~= 1 and s.name == opt("upscale") then
      upscale = i; said[#said + 1] = "upscaling " .. s.name
      apply_scale(false)
    end
  end
  if opt("deband") == "no" and mp.get_property_bool("deband") then
    mp.set_property_bool("deband", false); said[#said + 1] = "no tone smoothing"
  end
  before = nil
  if #said == 0 then return end
  osd("As before: " .. table.concat(said, ", "), 3)
  taken = true
  -- Not for a start in the middle: that is a skip too (see skip_chapter). There it comes once the film moves.
  local start = mp.get_property("start") or "none"
  if interp ~= OFF and start ~= "none" and tonumber(start) ~= 0 then waiting = "enter"; publish()
  elseif interp ~= OFF or denoise then set_eff(interp); rebuild_vf("enter")
  else publish() end
end
mp.add_hook("on_preloaded", 50, take_over)

-- A new file with ai SELECTED tries ai again, whatever the last file fell back to (the preflight
-- and the .vpy decide afresh: class, VRAM and rate can differ). Other modes keep the vf chain mpv
-- carries over between files.
mp.register_event("file-loaded", function()
  steps_this_file = 0
  rate_mark = mp.get_time()
  if interp == AI and not taken then change_vf("enter") end
  taken = false
  reapply_scale()
end)
mp.register_event("shutdown", function()
  guard_release()
  if STATUS_FILE then os.remove(STATUS_FILE) end
end)

-- ---- filter failures ----------------------------------------------------------
-- Report/recover real filter failures instead of claiming a failed filter is still on. The warn
-- level is enabled for GPU fault text, which is only acted on when it matches GPU_FAULT. These
-- are fault strings, not library names: a TensorRT/CUDA notice at warn level is not a fault.
local GPU_FAULT = { "vkQueueSubmit failed", "vkWaitForFences failed", "DEVICE_LOST", "device lost",
                    "CUDA error", "CUDA_ERROR", "cudaError", "out of memory", "illegal memory access",
                    "NVRM: Xid" }
mp.enable_messages("warn")
mp.register_event("log-message", function(e)
  if swap_marker and (e.text or ""):find(swap_marker, 1, true) then swap_marker = nil; return end
  if recovering then return end
  local vfmsg = e.prefix == "vapoursynth" or e.prefix == "vf" or e.prefix == "lavfi"
  if not vfmsg then return end
  local text = e.text or ""
  local gpu = false
  for _, p in ipairs(GPU_FAULT) do if text:find(p, 1, true) then gpu = true; break end end
  if e.level ~= "error" and e.level ~= "fatal" and not gpu then return end
  local now = mp.get_time()
  if swap_marker and now < swap_marker_until then return end   -- still the removed filter's lines
  -- the user-data retry: the rejected option's lines come from the option parser, not the script
  if now < ignore_option_errors_until and e.prefix ~= "vapoursynth" then return end
  -- mpv's log does not say which of our filters failed. Denoise needs a working OpenCL and is the
  -- cheaper one to lose, so it goes first; if the error comes back, interpolation goes too.
  if denoise and not gpu and INTERP[eff].file then
    recovering = true
    denoise = false
    rebuild_vf("step", remove_failed("denoise dropped"))
    osd("Denoise failed -> off. Check the player log.", 4)
    recovering = false
    return
  end
  if eff == AI then
    ai_fault((gpu and "GPU error: " or "filter error: ") .. text:gsub("%s+$", ""):sub(1, 60))
    return
  end
  if e.level ~= "error" and e.level ~= "fatal" then return end   -- GPU words matter for ai only
  if not INTERP[eff].file and not denoise then return end
  recovering = true
  -- ai's CPU replacement failed as well: ai stays selected, so the next file tries it again
  local ai_too = interp == AI
  if ai_too then last_reason = (last_reason or "AI unavailable") .. "; then: " .. text:gsub("%s+$", ""):sub(1, 60)
  else interp = OFF end
  denoise = false
  set_eff(OFF)
  take_out()
  cur.ud, cur.status = nil, nil
  reapply_scale()
  publish()
  osd(ai_too and "AI interp and its CPU fallback failed -> native video. Check the player log."
      or "Playback filter failed; restored native video. Check the player log.", 4)
  recovering = false
end)

-- ---- bindings ---------------------------------------------------------------
-- In the gamescope session there is no desktop to go back to: out of full screen the window gets the
-- size of the film, and gamescope stretches it, subtitles and all. Escape is the controller's B, and
-- Back on many remotes. Open menus take Escape before this, and keys of your own input.conf too.
if os.getenv("GAMESCOPE_WAYLAND_DISPLAY") then
  for _, key in ipairs({ "ESC", "MBTN_LEFT_DBL" }) do
    mp.add_key_binding(key, "omnideck-stay-full-" .. key, function() end)
  end
end
mp.add_key_binding("F1", "omnideck-reset", reset_all)
mp.add_key_binding("F2", "omnideck-stretch", toggle_stretch)
mp.add_key_binding("F3", "omnideck-denoise", toggle_denoise)
mp.add_key_binding("F4", "omnideck-interp", cycle_interp)
mp.add_key_binding("F5", "omnideck-upscale", cycle_upscale)
mp.add_key_binding("F6", "omnideck-deband", toggle_deband)
mp.add_key_binding("F9", "omnideck-status", show_status)
-- mpv's own chapter keys. Yours in an input.conf go before these.
for key, n in pairs({ PGUP = 1, PGDWN = -1, ["@"] = 1, ["!"] = -1 }) do
  mp.add_key_binding(key, "omnideck-chapter-" .. key, function() skip_chapter(n) end)
end
mp.register_script_message("omnideck-chapter", function(n, show) skip_chapter(tonumber(n) or 1, show ~= "show") end)
-- Deterministic test hooks (`script-message omnideck-interp ai`); they change nothing else.
mp.register_script_message("omnideck-interp", function(name)
  for i, q in ipairs(INTERP) do if q.name == name then set_interp(i); return end end
end)
mp.register_script_message("omnideck-upscale", function(name)
  local key = (name or ""):lower():gsub("[%s_-]", "")
  for i, s in ipairs(UPSCALE) do
    if s.name:lower():gsub("[%s_-]", "") == key then upscale = i; apply_scale(true); return end
  end
end)
mp.register_script_message("omnideck-ai-engine", function(e)
  ai_engine_pref = (e == "trt" or e == "ncnn") and e or nil
end)
mp.register_script_message("omnideck-ai-force", function(hz) ai_force_hz = tonumber(hz) end)
