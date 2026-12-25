-- r2d2 independent playback toggles; never changes the display without two presses.
-- Loaded once, by mpv's scripts/ autoload (scripts/tv-toggles.lua symlink), like llm-guard.lua.
-- 2026-12-16: mpv.conf no longer also lists it in scripts-append (it ran twice: tv_toggles and
-- tv_toggles2, so every filter append happened twice).
-- 2026-12-16b (review fixes): F4 cycles from the SELECTED mode; a fallback (ai -> smooth/off) only
-- changes the RUNNING mode `eff` and really swaps the filter to smooth-<mode> (or removes it), so a
-- seek never restarts the GPU path; the next file tries ai again. The ai status is re-read after
-- every seek. The seek heal ignores only the refresh seek of our own vf change (same position),
-- and a paused seek heals on unpause. nvidia-smi and llm-guard run under `timeout`; F9 and the
-- status OSD never block (cached VRAM, async refresh).
-- 2026-12-16c: GPU fault matching uses fault strings only; the Xid journal poll runs under timeout.
local mp = require 'mp'
local utils = require 'mp.utils'
local home = os.getenv('HOME')
-- Fixed path: the script is loaded through a symlink in scripts/, so its own directory is wrong.
local root = home .. '/.config/jellyfin-mpv-shim/tv-profiles'
local mode_file = home .. '/.config/omnideck/display-mode'
local helper = home .. '/.local/bin/omnideck-display'
local vpy = root .. '/tv-interpolate.vpy'
local guard = home .. '/.local/bin/llm-guard'
local shader_dir = home .. '/.config/jellyfin-mpv-shim/shaders'
local status_file = (os.getenv('XDG_RUNTIME_DIR') or '/run/user/1000') .. '/omnideck-interp-status.json'
-- Andrew's startup defaults: Smooth, crop-to-fill, high GPU scaling.
local interp, denoise, stretch, upscale = 2, false, true, 1
local eff = interp -- the RUNNING mode; differs from interp only while a selected ai fell back
-- F4. ai = GPU RIFE (TensorRT, else ncnn), opt-in; the default stays CPU smooth (D2/D5, 2026-12-16).
local qualities = {'off', 'smooth', 'ai', 'ultra'}
local SMOOTH, AI = 2, 3
-- F5. ewa_lanczossharp stays the default. Shaders hook in the VO (glsl-shaders), after
-- interpolation, so they run once per output frame. cost_us = fresh-pass total per output frame
-- at 1080p output (720p source), measured 2026-12-16 from vo-passes (artifacts/gpu-interpolation/
-- measurements.md, "Shader VO cost" and "E2E"). Admission (spec 4): cost_us x output fps <= 35 % of
-- a second of GPU time, scaled down by RIFE's share of its usable capacity while AI runs.
local scales = {
    {name = 'lanczos', scale = 'ewa_lanczossharp'},
    {name = 'FSRCNNX 8', scale = 'ewa_lanczossharp', shader = 'FSRCNNX_x2_8-0-4-1.glsl', cost_us = 1470},
    {name = 'FSRCNNX 16', scale = 'ewa_lanczossharp', shader = 'FSRCNNX_x2_16-0-4-1.glsl', cost_us = 2370},
    {name = 'ravu', scale = 'ewa_lanczossharp', shader = 'ravu-zoom-ar-r3.hook', cost_us = 780},
    {name = 'spline36', scale = 'spline36'},
    {name = 'bilinear', scale = 'bilinear'},
}
local BUDGET_US = 350000
local UHD_COST_FACTOR = 4 -- 4K output: x4 pixels. Estimate, not measured (4K modes need the couch).
-- VRAM need per engine/class (MiB); the .vpy's NEED_MIB_SPEC line overrides these at load.
local need = {trt = {sd = 3072, fhd = 4096, uhd = 11264}, ncnn = {sd = 2048, fhd = 2048, qhd = 3072, uhd = 5120}}
local pending_mode, pending_at, healing = nil, 0, false
local recovering = false
local heal_timer, ignore_vf_errors_until = nil, 0
local heal_on_unpause, seek_epoch, last_status_time, passthrough_hint = false, nil, 0, nil
local self_mark = {t = -1e9, pos = nil}  -- our last vf change: its refresh seek lands on this position
local vram_cache, status_shown_at = nil, -1e9
local cur = {ud = nil, epoch = 0, status = nil, poll = nil}
local last_reason = nil
local ai_engine_pref = os.getenv('TV_TOGGLES_AI_ENGINE') -- tests: trt | ncnn
local ai_force_hz = nil   -- drills: force a target (user-data -f<hz>)
local rung = {}           -- per resolution class: target cap (hz) reached by the watchdog
local steps_this_file = 0
local scale_eff, scale_note, shader_applied = nil, nil, nil
local drops_ring = {}     -- {t, frame-drop-count} every 2 s, for F9 "drops 10s"
local wd = {start = 0, samples = {}}
local xid_since, xid_tick = nil, 0
local mypid = mp.get_property_number('pid', 0)

do
    local f = io.open(vpy, 'r')
    local text = f and f:read('*a') or ''
    if f then f:close() end
    local spec = text:match('NEED_MIB_SPEC%s*=%s*"([^"]+)"')
    for eng, list in (spec or ''):gmatch('(%a+):([^;]+)') do
        need[eng] = need[eng] or {}
        for cls, mib in list:gmatch('(%a+)=(%d+)') do need[eng][cls] = tonumber(mib) end
    end
end

-- 2026-12-15: TCL QM8L modes (4k144, 4k60, 1080p288, 1080p144; 4k120/1440p144 also valid).
-- The live display wins over the mode file: it can differ until the session restarts.
local function mode()
    local hz = mp.get_property_number('display-fps', 0)
    local w = mp.get_property_number('display-width', 0)
    if hz > 1 and w > 1 then
        local res = w >= 3000 and '4k' or (w >= 2400 and '1440p' or '1080p')
        local best, nominal = 1e9, 60
        for _, n in ipairs({60, 120, 144, 288}) do
            if math.abs(hz - n) < best then best, nominal = math.abs(hz - n), n end
        end
        return res .. nominal
    end
    local f = io.open(mode_file, 'r')
    local wanted = f and f:read('*l') or '4k144'
    if f then f:close() end
    return wanted
end
local function osd(text) mp.osd_message(text, 4) end
local function cancel() pending_mode = nil end
local function mark_self() self_mark.t, self_mark.pos = mp.get_time(), mp.get_property_number('time-pos') end
-- The refresh seek mpv makes after OUR vf change lands on the same position within ~1.5 s; a user's
-- seek moves it. Only the former is ignored by the seek heal.
local function is_refresh_seek()
    if mp.get_time() - self_mark.t > 1.5 then return false end
    local pos = mp.get_property_number('time-pos')
    if not pos or not self_mark.pos then return true end
    return math.abs(pos - self_mark.pos) < 0.5
end
local function remove(label)
    for _, vf in ipairs(mp.get_property_native('vf', {})) do
        if vf.label == label then mark_self(); mp.commandv('vf', 'remove', '@' .. label); return end
    end
end

local function read_status()
    local f = io.open(status_file, 'r')
    if not f then return nil end
    local st = utils.parse_json(f:read('*a') or '')
    f:close()
    if type(st) ~= 'table' or st.pid ~= mypid then return nil end
    return st
end
local function ai_gpu_active()
    return eff == AI and cur.status and (cur.status.engine == 'trt' or cur.status.engine == 'ncnn')
end
local function publish()
    local st = cur.status or {}
    mp.set_property_native('user-data/tv-toggles', {
        interp = qualities[interp], active = qualities[eff], ud = cur.ud or '', engine = st.engine or '', target = st.target or 0,
        k = st.k or 0, cls = st.cls or '', status_reason = st.reason or '', reason = last_reason or '',
        scale = scale_eff and scale_eff.name or '', scale_note = scale_note or ''})
end

-- Size and class of the frame the .vpy interpolates (after its display-bound downscale).
local function bounded_size()
    local w = mp.get_property_number('video-params/w')
    local h = mp.get_property_number('video-params/h')
    if not w or not h or w <= 0 then return 1920, 1080 end
    local m = mode()
    local res = m:match('^(1080p)') or m:match('^(1440p)') or m:match('^(4k)') or '4k'
    local bound = ({['1080p'] = {1920, 1080}, ['1440p'] = {2560, 1440}, ['4k'] = {3840, 2160}})[res]
    local bw, bh = bound[1], bound[2]
    local factor = math.min(1, bw / w, bh / h)
    return math.max(4, math.floor(w * factor / 4) * 4), math.max(4, math.floor(h * factor / 4) * 4)
end
local function classes()
    local w, h = bounded_size()
    local trt = (w <= 1280 and h <= 736) and 'sd' or ((w <= 1920 and h <= 1088) and 'fhd' or
                ((w <= 3840 and h <= 2176) and 'uhd' or nil))
    local ncnn = (w <= 1280 and h <= 736) and 'sd' or ((w <= 1920 and h <= 1088) and 'fhd' or
                 ((w <= 2560 and h <= 1440) and 'qhd' or 'uhd'))
    return trt, ncnn
end

-- Blocking subprocesses are always bounded (coreutils timeout): nvidia-smi can hang for a long
-- time after a GPU fault, and this thread also runs the fault handler and the key bindings.
local function run_bounded(secs, args)
    local full = {'timeout', '-k', '1', tostring(secs)}
    for _, a in ipairs(args) do full[#full + 1] = a end
    return mp.command_native({name = 'subprocess', args = full, playback_only = false,
                              capture_stdout = true, capture_stderr = true})
end
local SMI = {'nvidia-smi', '--query-gpu=memory.free', '--format=csv,noheader,nounits'}
local function parse_smi(r) return r and r.status == 0 and tonumber((r.stdout or ''):match('%d+')) or nil end
local function vram_free()
    local o = tonumber(os.getenv('TV_TOGGLES_VRAM_FREE_MIB') or '')
    if o then return o end
    local free = parse_smi(run_bounded(2, SMI))
    if free then vram_cache = free end
    return free
end
-- llm-guard first (synchronous, idempotent, flock-serialised with llm-guard.lua), then the real
-- gate: free VRAM >= need. Returns the engine request ('auto' | 'trt' | 'ncnn') or nil + reason.
local function preflight()
    run_bounded(15, {guard, 'acquire', 'mpv'})
    local free = vram_free()
    if not free then return ai_engine_pref or 'auto', nil end
    local tc, nc = classes()
    local gib = free / 1024
    if ai_engine_pref ~= 'ncnn' and tc and free >= need.trt[tc] then return ai_engine_pref or 'auto', nil end
    if ai_engine_pref ~= 'trt' and nc and free >= (need.ncnn[nc] or 1e9) then
        return 'ncnn', (tc and ai_engine_pref ~= 'ncnn') and string.format('VRAM %.1f GiB free < %.0f GiB for TRT %s', gib, need.trt[tc] / 1024, tc) or nil
    end
    return nil, string.format('GPU busy (%.1f GiB free)', gib)
end

-- ---- F5 shader admission ------------------------------------------------------------------
local function upscale_ratio()
    local dw = mp.get_property_number('video-out-params/dw') or mp.get_property_number('video-params/dw')
    local dh = mp.get_property_number('video-out-params/dh') or mp.get_property_number('video-params/dh')
    local W = mp.get_property_number('display-width') or mp.get_property_number('osd-width')
    local H = mp.get_property_number('display-height') or mp.get_property_number('osd-height')
    if not dw or not dh or not W or not H or dw <= 0 or dh <= 0 or W <= 0 then return nil end
    return math.min(W / dw, H / dh)
end
local function out_fps()
    local st = cur.status
    if eff == AI and st and st.target and st.target > 0 then return st.target end
    local f = mp.get_property_number('estimated-vf-fps', 0)
    if f > 1 then return f end
    return mp.get_property_number('container-fps', 24) or 24
end
local function apply_scale(announce)
    local want = scales[upscale]
    local eff, note = want, nil
    if want.shader then
        local ratio = upscale_ratio()
        if not utils.file_info(shader_dir .. '/' .. want.shader) then
            eff, note = scales[1], want.name .. ' shader file missing'
        elseif ratio and ratio < 1.01 then
            note = 'no upscaling at this resolution'
        else
            local fps = out_fps()
            local load = 0
            if ai_gpu_active() and (cur.status.cap or 0) > 0 then
                -- RIFE's share of its usable capacity (0.7 x CAP). TV check 2026-12-16: 720p TRT x6
                -- (120 synth/s) + FSRCNNX 8 dropped frames after ~25 s; + ravu held 0 drops.
                load = math.min(0.9, (cur.status.synth_rate or 0) / ((cur.status.headroom or 0.7) * cur.status.cap))
            end
            local factor = (mp.get_property_number('display-width', 1920) >= 3000) and UHD_COST_FACTOR or 1
            local budget = BUDGET_US * (1 - load)
            local function fits(s) return s.cost_us * factor * fps <= budget end
            if not fits(want) then
                eff = scales[1]
                for _, s in ipairs(scales) do
                    if s.shader and s.cost_us < want.cost_us and fits(s) and (not eff.shader or s.cost_us > eff.cost_us) then
                        eff = s
                    end
                end
                note = string.format('%s over GPU budget at %.0f fps -> %s', want.name, fps, eff.name)
            end
        end
    end
    if mp.get_property('scale') ~= eff.scale then mp.set_property('scale', eff.scale) end
    local path = eff.shader and (shader_dir .. '/' .. eff.shader) or ''
    if shader_applied ~= path then
        mp.set_property_native('glsl-shaders', eff.shader and {path} or {})
        shader_applied = path
    end
    local changed = scale_eff ~= eff or scale_note ~= note
    scale_eff, scale_note = eff, note
    if announce or (changed and note and eff ~= want) then
        osd('Scale ' .. want.name .. (note and ('\n' .. note) or ''))
    end
    publish()
end

-- ---- interpolation filter -----------------------------------------------------------------
local append_interp
-- ai stops running for this file: `to` is SMOOTH (smooth-<mode>) or 1 (off: no entry). The
-- selection stays ai and the next file tries ai again.
local function fall_back(to, reason, msg)
    last_reason = reason
    xid_since = nil   -- the next AI run polls from its own start, not this fault's Xid line
    ignore_vf_errors_until = mp.get_time() + 1.0
    eff = to; healing = false; heal_on_unpause = false
    if heal_timer then heal_timer:kill(); heal_timer = nil end
    remove('tvinterp')
    append_interp('fallback')
    osd(msg)
end
-- A status the .vpy wrote for our current entry: at its init, and again after every seek.
local function apply_status(st, announce)
    local prev = cur.status
    cur.status = st
    local fmt = function(v) return string.format('%.2f', v or 0) end
    if st.engine == 'trt' or st.engine == 'ncnn' then
        xid_since = xid_since or os.time()
        if st.reason ~= 'ok' then last_reason = st.reason end
        if announce or not prev or prev.engine ~= st.engine or prev.target ~= st.target then
            osd(string.format('Interpolation AI: %s v4.6 %s %s -> %s%s', st.engine:upper(), st.cls or '',
                fmt(st.src_fps), fmt(st.target), st.reason ~= 'ok' and ('\n(' .. st.reason .. ')') or ''))
        end
        apply_scale(false)
    elseif st.engine == 'mvtools' then
        fall_back(SMOOTH, 'AI unavailable (' .. tostring(st.reason or '?') .. ')',
                  'AI interp unavailable (' .. tostring(st.reason or '?') .. ') -> smooth (CPU)')
    else
        passthrough_hint = st.hint
        fall_back(1, 'AI passthrough (' .. tostring(st.reason or '?') .. ')',
                  'AI interp: passthrough (' .. tostring(st.reason or '?') .. ')' .. (st.hint and ('\n' .. st.hint) or ''))
    end
end
-- the .vpy writes its status at every script init (uhd TRT init takes ~2 s); only a status
-- strictly newer than the last one consumed counts
local function start_poll(epoch, announce)
    if cur.poll then cur.poll:kill(); cur.poll = nil end
    if eff ~= AI or not cur.ud then return end
    local tries, ud = 0, cur.ud
    local poll
    poll = mp.add_periodic_timer(0.5, function()
        tries = tries + 1
        if cur.poll ~= poll or eff ~= AI then poll:kill(); return end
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
local function append_filter(ud)
    mark_self()
    mp.commandv('vf', 'append', '@tvinterp:vapoursynth=file=' .. vpy .. ':user-data=' .. ud)
    cur.ud, cur.epoch, cur.status = ud, os.time(), nil
    wd.start, wd.samples = mp.get_time(), {}
    if cur.poll then cur.poll:kill(); cur.poll = nil end
    if ud:match('^ai%-') then start_poll(cur.epoch, true) end
    publish()
end
-- Appends the entry for the RUNNING mode (eff).
function append_interp(ctx)
    local q = qualities[eff]
    if q == 'off' then cur.ud, cur.status = nil, nil; publish(); return end
    if q ~= 'ai' then append_filter(q .. '-' .. mode()); return end
    passthrough_hint = nil
    local eng, why
    if ctx == 'step' then
        eng = (cur.ud or ''):match('%-e(%a+)') or ai_engine_pref or 'auto'
    else
        eng, why = preflight()
    end
    if not eng then
        last_reason = 'AI skipped: ' .. why
        eff = SMOOTH
        osd('AI interp skipped: ' .. why .. ' -> smooth (CPU)')
        append_filter('smooth-' .. mode())
        return
    end
    if why then last_reason = why end
    local ud = 'ai-' .. mode()
    if eng == 'trt' or eng == 'ncnn' then ud = ud .. '-e' .. eng end
    local tc, nc = classes()
    local cls = tc or nc
    if ai_force_hz then ud = ud .. '-f' .. ai_force_hz
    elseif rung[cls] then ud = ud .. '-t' .. rung[cls] end
    append_filter(ud)
end
local function rebuild(ctx)
    healing = false; heal_on_unpause = false
    if heal_timer then heal_timer:kill(); heal_timer = nil end
    remove('tvinterp'); remove('tvdn')
    if denoise then
        mark_self()
        mp.commandv('vf', 'append', '@tvdn:lavfi=[hqdn3d=1.5:1.5:3:3]')
    end
    append_interp(ctx)
end
-- GPU fault or runtime error while AI runs: CPU smooth for the rest of this file.
local function ai_fault(reason)
    if recovering then return end
    recovering = true
    fall_back(SMOOTH, reason, 'AI interp failed (' .. reason .. ') -> smooth (CPU)')
    recovering = false
end
local function step_down(why)
    local st = cur.status
    steps_this_file = steps_this_file + 1
    if st and (st.k or 2) > 2 and steps_this_file <= 2 then
        local tc, nc = classes()          -- same key append_interp looks up
        rung[tc or nc] = math.floor(st.target) - 1
        ai_force_hz = nil
        last_reason = 'AI too slow (' .. why .. ')'
        osd(string.format('AI interp too slow (%s) -> lower target', why))
        rebuild('step')
    else
        fall_back(SMOOTH, 'AI too slow (' .. why .. ')', 'AI interp too slow (' .. why .. ') -> smooth (CPU)')
    end
end

-- ---- watchdog (spec 6) + Xid poll ------------------------------------------------------------
local function watchdog_tick()
    local now = mp.get_time()
    local drops = mp.get_property_number('frame-drop-count')
    if drops then
        drops_ring[#drops_ring + 1] = {now, drops}
        while #drops_ring > 0 and now - drops_ring[1][1] > 10.5 do table.remove(drops_ring, 1) end
    end
    if not ai_gpu_active() then return end
    xid_tick = xid_tick + 1
    if xid_tick % 2 == 0 and xid_since then
        -- an Xid (device fault) reaches mpv silently: ncnn keeps returning (garbage) frames
        mp.command_native_async({name = 'subprocess', playback_only = false, capture_stdout = true,
            capture_stderr = true, args = {'timeout', '-k', '1', '5', 'journalctl', '-k', '-q', '--no-pager', '-o', 'cat',
            '--since', '@' .. xid_since, '-g', 'NVRM: Xid'}}, function(ok, r)
            if not ok or not r or not r.stdout or not ai_gpu_active() then return end
            for line in r.stdout:gmatch('[^\n]+') do
                if line:find('pid=' .. mypid .. ',', 1, true) or line:find(': 79,', 1, true) then
                    ai_fault('GPU fault: ' .. (line:match('Xid %b(): (%d+)') and ('Xid ' .. line:match('Xid %b(): (%d+)')) or 'Xid'))
                    return
                end
            end
        end)
    end
    if mp.get_property_bool('pause') or mp.get_property_bool('paused-for-cache') or mp.get_property_bool('seeking') then
        wd.start, wd.samples = now, {}
        return
    end
    if now - wd.start < 8 then return end
    local est = mp.get_property_number('estimated-vf-fps')
    if not est or not drops then return end
    table.insert(wd.samples, {now, est, drops})
    while #wd.samples > 0 and now - wd.samples[1][1] > 10.5 do table.remove(wd.samples, 1) end
    local first, last = wd.samples[1], wd.samples[#wd.samples]
    if #wd.samples < 5 or last[1] - first[1] < 7.5 then return end
    local T = cur.status.target or 0
    local sum = 0
    for _, s in ipairs(wd.samples) do sum = sum + s[2] end
    local mean, ddrop, span = sum / #wd.samples, last[3] - first[3], last[1] - first[1]
    if ddrop > 0.01 * T * span or mean < 0.97 * T then
        step_down(string.format('%.1f/%.1f fps, %d drops/%.0fs', mean, T, ddrop, span))
    end
end
mp.add_periodic_timer(2, watchdog_tick)

local function render_status()
    local st = cur.status
    local q = qualities[interp]
    if eff ~= interp then q = q .. ' -> ' .. qualities[eff] .. ' (fallback)' end
    local detail = ''
    local est = mp.get_property_number('estimated-vf-fps', 0)
    if eff ~= 1 and st then
        if st.engine == 'trt' or st.engine == 'ncnn' then
            detail = string.format(': %s v4.6 %s %.2f->%.2f', st.engine:upper(), st.cls or '', st.src_fps or 0, st.target or 0)
        elseif st.engine == 'mvtools' then
            detail = string.format(': CPU %.2f->%.2f', st.src_fps or 0, st.target or 0)
        else
            detail = ': passthrough' .. (st.reason and (' (' .. st.reason .. ')') or '')
        end
    end
    local drops10 = 0
    if #drops_ring > 1 then drops10 = drops_ring[#drops_ring][2] - drops_ring[1][2] end
    local free = vram_cache
    local hint = (st and st.hint) or (eff ~= interp and passthrough_hint) or nil
    osd(string.format('TV %s | interp %s%s (est %.2f fps)\ndrops 10s: %d | VRAM free %s | scale %s%s\nlast fallback: %s\nDenoise %s | deband %s | crop %s%s\nF7 4K144  F8 4K60  F10 1080p144  F11 1080p288',
        mode(), q, detail, est, drops10, free and string.format('%.1f GiB', free / 1024) or '?',
        scale_eff and scale_eff.name or scales[upscale].name, scale_note and (' (' .. scale_note .. ')') or '',
        last_reason or 'none', denoise and 'hqdn3d (light)' or 'off',
        mp.get_property_bool('deband') and 'on' or 'off', stretch and 'on' or 'off',
        hint and ('\n' .. hint) or ''))
end
-- Never blocks: shows the cached VRAM reading at once and refreshes it in the background.
local function status()
    status_shown_at = mp.get_time()
    render_status()
    local args = {'timeout', '-k', '1', '2'}
    for _, a in ipairs(SMI) do args[#args + 1] = a end
    mp.command_native_async({name = 'subprocess', args = args, playback_only = false,
                             capture_stdout = true, capture_stderr = true}, function(ok, r)
        local free = ok and parse_smi(r) or nil
        if free and free ~= vram_cache then
            vram_cache = free
            if mp.get_time() - status_shown_at < 3.5 then render_status() end
        end
    end)
end
local function reset()
    cancel(); healing = false; heal_on_unpause = false
    if heal_timer then heal_timer:kill(); heal_timer = nil end
    interp, denoise, stretch, upscale = 1, false, false, 1
    eff = 1
    -- Reset is explicitly "native video", including any old unlabeled preset filter.
    mark_self()
    mp.set_property_native('vf', {})
    cur.ud, cur.status = nil, nil
    mp.set_property_number('panscan', 0)
    mp.set_property_native('glsl-shaders', {}); shader_applied = ''
    apply_scale(false)
    mp.set_property_bool('deband', true)
    osd('TV filters reset: native cadence, original aspect ratio')
end
local function request_mode(wanted)
    if wanted == mode() then cancel(); osd('Display already ' .. wanted); return end
    local now = mp.get_time()
    if pending_mode ~= wanted or now - pending_at > 5 then
        pending_mode, pending_at = wanted, now
        osd('Switch TV to ' .. wanted .. '?\nPress the SAME key again within 5s. Restarts the session; movie must be resumed.')
        return
    end
    cancel()
    if not utils.file_info(helper) then osd('Display helper missing; no change made'); return end
    mp.command_native_async({name='subprocess', args={helper, wanted}, playback_only=false, detach=true},
        function(ok, result)
            if not ok or (result and result.status and result.status ~= 0) then
                osd('Display switch failed; check omnideck-display status')
            end
        end)
end
local function bind(key, name, fn)
    -- Also overrides the old preset input.conf during safe, no-restart live migration.
    mp.add_forced_key_binding(key, 'tv-' .. name, fn)
end
local function set_interp(i)
    interp, eff = i, i
    if i == AI then steps_this_file = 0 end
    rebuild('enter'); status()
end
bind('F1', 'reset', reset)
bind('F2', 'stretch', function() cancel(); stretch=not stretch; mp.set_property_number('panscan', stretch and 1 or 0); status() end)
bind('F3', 'denoise', function() cancel(); denoise=not denoise; rebuild('enter'); status() end)
-- F4 cycles from the SELECTED mode: a fallback (eff) never makes it loop smooth <-> ai.
bind('F4', 'interp', function() cancel(); set_interp(interp % #qualities + 1) end)
bind('F5', 'scale', function() cancel(); upscale=upscale%#scales+1; apply_scale(true) end)
bind('F6', 'deband', function() cancel(); mp.set_property_bool('deband',not mp.get_property_bool('deband')); status() end)
bind('F9', 'status', function() cancel(); status() end)
-- Display modes (two presses within 5 s; restarts the session).
bind('F7', '4k144', function() request_mode('4k144') end)
bind('F8', '4k60', function() request_mode('4k60') end)
bind('F10', '1080p144', function() request_mode('1080p144') end)
bind('F11', '1080p288', function() request_mode('1080p288') end)
-- Deterministic test hooks (change nothing else).
mp.register_script_message('tv-interp', function(name)
    for i, q in ipairs(qualities) do if q == name then cancel(); set_interp(i); return end end
end)
mp.register_script_message('tv-scale', function(name)
    local key = (name or ''):lower():gsub('[%s_-]', '')
    for i, s in ipairs(scales) do
        if s.name:lower():gsub('[%s_-]', '') == key then upscale = i; apply_scale(true); return end
    end
end)
mp.register_script_message('tv-ai-engine', function(e) ai_engine_pref = (e == 'trt' or e == 'ncnn') and e or nil end)
mp.register_script_message('tv-ai-force', function(hz) ai_force_hz = tonumber(hz) end)
-- Seek heal for the CPU modes: re-append the filter once playback settles. Not for ai: mpv already
-- rebuilds the VS script on every seek (the status is re-read instead), and a heal would pay the
-- RIFE init (0.5 s fhd / 2.2 s uhd TRT) twice. The refresh seek of our own vf change (same
-- position) is ignored: healing those looped remove/append forever while paused (ticket 01). Every
-- seek that moves the position heals; a paused one heals on unpause. Rapid seeks re-append once,
-- 0.4 s after the last.
mp.register_event('seek', function()
    wd.start, wd.samples = mp.get_time(), {}
    if eff == AI then seek_epoch = seek_epoch or os.time(); return end
    if eff == 1 then return end
    if is_refresh_seek() then return end
    if mp.get_property_bool('pause') then heal_on_unpause = true; return end
    if heal_timer then heal_timer:kill(); heal_timer = nil end
    if not healing then healing = true; remove('tvinterp') end
end)
mp.register_event('playback-restart', function()
    wd.start, wd.samples = mp.get_time(), {}
    if eff == AI then
        if seek_epoch and not cur.poll then start_poll(seek_epoch, false) end
        seek_epoch = nil
        return
    end
    seek_epoch = nil
    if not healing then return end
    if heal_timer then heal_timer:kill() end
    heal_timer = mp.add_timeout(0.4, function()
        heal_timer = nil
        if healing and eff ~= 1 and eff ~= AI then healing = false; append_interp('heal') end
    end)
end)
mp.observe_property('pause', 'bool', function(_, paused)
    if paused ~= false or not heal_on_unpause then return end
    heal_on_unpause = false
    if eff ~= 1 and eff ~= AI then remove('tvinterp'); append_interp('heal') end
end)
mp.register_event('file-loaded', function()
    cancel(); healing = false; steps_this_file = 0
    mp.set_property_number('panscan', stretch and 1 or 0)
    eff = interp   -- a selected ai is retried per file, whatever the last file fell back to
    rebuild('enter')
    apply_scale(false)
end)
-- Report/recover real filter failures instead of claiming a failed filter is still on.
-- warn level too, for GPU fault text (only acted on when it matches GPU_FAULT below).
-- Fault strings, not library names: a TensorRT/CUDA notice at warn level is not a fault (2026-12-16c).
local GPU_FAULT = {'vkQueueSubmit failed', 'vkWaitForFences failed', 'DEVICE_LOST', 'device lost',
                   'CUDA error', 'CUDA_ERROR', 'cudaError', 'out of memory', 'illegal memory access',
                   'NVRM: Xid'}
mp.enable_messages('warn')
mp.register_event('log-message', function(e)
    if recovering then return end
    local text = e.text or ''
    local vfmsg = e.prefix == 'vapoursynth' or e.prefix == 'vf' or e.prefix == 'lavfi'
    local gpu = false
    for _, p in ipairs(GPU_FAULT) do if text:find(p, 1, true) then gpu = true; break end end
    if e.level ~= 'error' and e.level ~= 'fatal' and not (gpu and vfmsg) then return end
    if not vfmsg then return end
    if mp.get_time() < ignore_vf_errors_until then return end
    if eff == AI then
        ai_fault((gpu and 'GPU error: ' or 'filter error: ') .. text:gsub('%s+$', ''):sub(1, 60))
        return
    end
    if eff == 1 and not denoise then return end
    recovering=true; interp=1; eff=1; denoise=false; healing=false; heal_on_unpause=false
    remove('tvinterp'); remove('tvdn')
    cur.ud, cur.status = nil, nil
    osd('Playback filter failed; restored native video. Check player log.')
    recovering=false
end)
