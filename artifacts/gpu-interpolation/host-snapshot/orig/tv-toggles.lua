-- r2d2 independent playback toggles; never changes the display without two presses.
local mp = require 'mp'
local utils = require 'mp.utils'
local home = os.getenv('HOME')
-- Fixed path: the script is loaded through a symlink in scripts/, so its own directory is wrong.
local root = home .. '/.config/jellyfin-mpv-shim/tv-profiles'
local mode_file = home .. '/.config/omnideck/display-mode'
local helper = home .. '/.local/bin/omnideck-display'
-- Andrew's startup defaults: Smooth, crop-to-fill, high GPU scaling.
local interp, denoise, stretch, upscale = 2, false, true, 1
local qualities = {'off', 'smooth', 'ultra'}
local scales = {'ewa_lanczossharp', 'spline36', 'bilinear'}
local pending_mode, pending_at, healing = nil, 0, false
local recovering = false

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
local function remove(label)
    for _, vf in ipairs(mp.get_property_native('vf', {})) do
        if vf.label == label then mp.commandv('vf', 'remove', '@' .. label); return end
    end
end
local function append_interp()
    if interp > 1 then
        mp.commandv('vf', 'append', '@tvinterp:vapoursynth=file=' .. root .. '/tv-interpolate.vpy:user-data=' .. qualities[interp] .. '-' .. mode())
    end
end
local function rebuild()
    remove('tvinterp'); remove('tvdn')
    if denoise then
        mp.commandv('vf', 'append', '@tvdn:lavfi=[hqdn3d=1.5:1.5:3:3]')
    end
    append_interp()
end
local function status()
    local fps = mp.get_property_number('estimated-vf-fps', 0)
    osd(string.format('TV %s | interpolation %s (%.2f fps)\nDenoise %s | scale %s | deband %s | crop %s\nF7 4K144  F8 4K60  F10 1080p144  F11 1080p288',
        mode(), qualities[interp], fps, denoise and 'hqdn3d (light)' or 'off', scales[upscale],
        mp.get_property_bool('deband') and 'on' or 'off', stretch and 'on' or 'off'))
end
local function reset()
    cancel(); healing = false
    interp, denoise, stretch, upscale = 1, false, false, 1
    -- Reset is explicitly "native video", including any old unlabeled preset filter.
    mp.set_property_native('vf', {})
    mp.set_property_number('panscan', 0)
    mp.set_property('scale', scales[upscale])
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
bind('F1', 'reset', reset)
bind('F2', 'stretch', function() cancel(); stretch=not stretch; mp.set_property_number('panscan', stretch and 1 or 0); status() end)
bind('F3', 'denoise', function() cancel(); denoise=not denoise; rebuild(); status() end)
bind('F4', 'interp', function() cancel(); interp=interp%3+1; rebuild(); status() end)
bind('F5', 'scale', function() cancel(); upscale=upscale%3+1; mp.set_property('scale',scales[upscale]); status() end)
bind('F6', 'deband', function() cancel(); mp.set_property_bool('deband',not mp.get_property_bool('deband')); status() end)
bind('F9', 'status', function() cancel(); status() end)
-- Display modes (two presses within 5 s; restarts the session).
bind('F7', '4k144', function() request_mode('4k144') end)
bind('F8', '4k60', function() request_mode('4k60') end)
bind('F10', '1080p144', function() request_mode('1080p144') end)
bind('F11', '1080p288', function() request_mode('1080p288') end)
mp.register_event('seek', function()
    if interp > 1 then healing=true; remove('tvinterp') end
end)
mp.register_event('playback-restart', function()
    if healing then healing=false; append_interp() end
end)
mp.register_event('file-loaded', function()
    cancel(); healing=false
    mp.set_property_number('panscan', stretch and 1 or 0)
    rebuild()
end)
-- Report/recover real filter failures instead of claiming a failed filter is still on.
mp.enable_messages('error')
mp.register_event('log-message', function(e)
    if recovering or (interp == 1 and not denoise) then return end
    if e.prefix == 'vapoursynth' or e.prefix == 'vf' or e.prefix == 'lavfi' then
        recovering=true; interp=1; denoise=false; healing=false
        remove('tvinterp'); remove('tvdn')
        osd('Playback filter failed; restored native video. Check player log.')
        recovering=false
    end
end)
