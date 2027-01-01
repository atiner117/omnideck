// OmniDeck — auto-generated, display-aware mpv playback profiles (media direct-play).
//
// Renders an embedded profile set (mpv.conf + input.conf + VapourSynth .vpy filters)
// into ~/.config/omnideck/mpv-profiles/ and hands media_play the --include path, so
// interpolation/denoise/tone-mapping work out of the box on any host with mpv built
// against VapourSynth. Policy v1, kept honest to measurements on a 14700K + RTX 3070
// driving 1440p @ 165 Hz:
//   * BASIC interpolation (MVTools BlockFPS) targets the full display rate up to 1080p. A larger
//     source gets less work per picture and a pixel-rate budget of cpu_threads × 38 Mpx/s, at most
//     800 (4K at 144 Hz becomes 72); below 2× the source rate it passes through.
//   * ULTRA (FlowFPS, optical flow) targets display/2 above 100 Hz — full-rate FlowFPS
//     starves the CPU over a long movie and audio walks away from video — AND stays
//     inside a pixel-rate budget of cpu_threads × 12 Mpx/s (src_px × target_fps): a 60 Hz
//     display never trips the halving, but a 4K source targeting 60 measured 13.5 of 16
//     cores on a 7800X3D with easy synthetic motion (2026-07-08 two-host bench) — real
//     film desyncs there. Under-budget targets pass; over-budget ones are lowered, and
//     below 2× the source rate the .vpy passes through instead.
//   * The GPU side (upscale, tone-map, deband, present at display rate) is cheap by
//     comparison — mpv.conf `profile=high-quality` + `vo=gpu-next` own it.
// Policy v2 adds an opt-in GPU mode (F4 `ai`, interpolate-rife.vpy): RIFE v4.6 via TensorRT
// when the vsmlrt plugin AND a pre-built engine exist, else RIFE ncnn/Vulkan, else the BASIC
// CPU path, else passthrough. Capability is detected at runtime inside the .vpy (and the Lua
// preflight), never here on the play path: no config knob and no ts-rs type changes. Only
// `report()` probes the plugins (`interp_plugins`). The numbers were measured
// with packaging/interp-bench.
// The display rate itself reaches the .vpy scripts at runtime via mpv's injected
// `display_fps`, made deterministic by the `--display-fps-override` media_play passes
// from the session's RandR mode — the profiles never bake a refresh rate in.
use std::path::{Path, PathBuf};

/// What the profile set is generated FOR — recorded in every rendered header so a
/// support bundle (or the user) can see what OmniDeck detected, and so the set is
/// re-rendered when the hardware story changes.
pub struct Tier {
    pub display: Option<crate::gpu::DisplayMode>,
    pub cpu_threads: usize,
    pub gpu: String,
    pub usable: bool, // a real (non-lavapipe) GPU — software render can't feed gpu-next
    /// Explicit refresh rate (Hz) from `[media_server] display_fps`; 0 = none. Overrides the
    /// baked hint so daily desktop use (no session RandR) still targets the real panel rate.
    pub display_fps_override: f64,
    /// Forced audio samplerate (Hz) from `[media_server] audio_samplerate`; 0 = leave native.
    pub audio_samplerate: u32,
    /// mpv has the VapourSynth filter. Without it only interpolation and denoise are missing.
    pub vapoursynth: bool,
}

/// Build the tier from an already-resolved display mode plus the two config knobs. The caller
/// passes the mode it already probed (media_play needs it for `--display-fps-override` anyway)
/// so playback doesn't open a second X11/RandR connection for the same answer.
pub fn probe_tier(
    display: Option<crate::gpu::DisplayMode>,
    display_fps_override: f64,
    audio_samplerate: u32,
) -> Tier {
    let cap = crate::capability::probe();
    let gpu = cap
        .gpus
        .first()
        .map(|g| format!("{} ({})", g.vendor, g.driver))
        .unwrap_or_else(|| "none".into());
    Tier {
        display,
        cpu_threads: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0),
        gpu,
        usable: cap.has_real_gpu,
        display_fps_override,
        audio_samplerate,
        vapoursynth: vapoursynth_available(),
    }
}

/// The refresh rate to bake into the profiles: the explicit config override wins, else the
/// detected session mode, else 0 (unknown). Floored at 30 to match the `.vpy` consumers.
fn effective_hz(t: &Tier) -> f64 {
    if t.display_fps_override > 30.0 {
        return t.display_fps_override;
    }
    t.display.map(|(_, _, hz)| hz).filter(|hz| *hz > 30.0).unwrap_or(0.0)
}

fn tier_info(t: &Tier) -> String {
    let disp = match (t.display, effective_hz(t)) {
        // Override present: show it, keep the detected geometry if we have it.
        (Some((w, h, _)), hz) if t.display_fps_override > 30.0 => format!("{w}x{h} @ {hz:.1} Hz (config)"),
        (None, hz) if hz > 30.0 => format!("{hz:.1} Hz (config)"),
        (Some((w, h, hz)), _) => format!("{w}x{h} @ {hz:.1} Hz"),
        (None, _) => "unknown (not in session; profiles use mpv's own display_fps)".into(),
    };
    let audio = if t.audio_samplerate > 0 {
        format!(" | audio {} Hz", t.audio_samplerate)
    } else {
        String::new()
    };
    let filters = if t.vapoursynth { "" } else { " | mpv without VapourSynth: no interpolation, no denoise" };
    format!("generated for: display {disp} | cpu threads {} | gpu {}{audio}{filters}", t.cpu_threads, t.gpu)
}

/// mpv built with the VapourSynth filter? A definitive answer (the probe actually ran) is
/// cached for the process lifetime; a spawn failure/timeout is NOT — an always-on launcher
/// that cached one transient failure would silently skip auto-profiles until restart.
/// Bounded: a wedged mpv (stalled NFS binary) must not hang the play path forever.
pub fn vapoursynth_available() -> bool {
    static AVAILABLE: std::sync::Mutex<Option<bool>> = std::sync::Mutex::new(None);
    let mut cached = crate::sync::lock_or_recover(&AVAILABLE, "media_profiles.vs_available");
    if let Some(v) = *cached {
        return v;
    }
    let mut cmd = std::process::Command::new("mpv");
    cmd.args(["--no-config", "--vf=help"]);
    match crate::proc::output_with_timeout(cmd, std::time::Duration::from_secs(5)) {
        Some(o) if o.status.success() => {
            let v = String::from_utf8_lossy(&o.stdout).contains("vapoursynth");
            *cached = Some(v);
            v
        }
        _ => false, // transient — retry on the next play
    }
}

/// Optional GPU interpolation backends the system VapourSynth loads: RIFE ncnn/Vulkan
/// (`core.rife`) and TensorRT (`core.trt` plus an importable `vsmlrt`). Report-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InterpPlugins {
    pub rife: bool,
    pub trt: bool,
}

/// One line per probe answer (`rife=1` / `trt=0`); None unless both keys are present.
fn parse_interp_plugins(stdout: &str) -> Option<InterpPlugins> {
    let mut rife = None;
    let mut trt = None;
    for tok in stdout.split_whitespace() {
        match tok.split_once('=') {
            Some(("rife", v)) => rife = Some(v == "1"),
            Some(("trt", v)) => trt = Some(v == "1"),
            _ => {}
        }
    }
    Some(InterpPlugins { rife: rife?, trt: trt? })
}

/// Which GPU interpolation plugins `python3` + VapourSynth can load. Same caching contract as
/// [`vapoursynth_available`]: a definitive answer is cached for the process, a spawn failure or
/// timeout is not (None). Creating a VapourSynth core autoloads every plugin, TensorRT's libs
/// included (0.1 s on a warm RTX 3090 host, far more on a cold disk or a wedged driver) — so ONLY
/// `report()` / the CLI call this. The play path never does: interpolate-rife.vpy detects the
/// same plugins itself when it runs.
pub fn interp_plugins() -> Option<InterpPlugins> {
    static PLUGINS: std::sync::Mutex<Option<InterpPlugins>> = std::sync::Mutex::new(None);
    let mut cached = crate::sync::lock_or_recover(&PLUGINS, "media_profiles.interp_plugins");
    if let Some(v) = *cached {
        return Some(v);
    }
    let mut cmd = std::process::Command::new("python3");
    cmd.args(["-c", INTERP_PROBE]);
    let o = crate::proc::output_with_timeout(cmd, std::time::Duration::from_secs(5))?;
    let v = probe_answer(o.status.code(), &String::from_utf8_lossy(&o.stdout))?;
    *cached = Some(v);
    Some(v)
}

/// The probe's answer from its exit code (None = killed by a signal) and stdout. Only a normal
/// exit is definitive: a python3 without the vapoursynth module exits non-zero ("no plugins"),
/// but a crash while VapourSynth autoloads its plugins (the TensorRT segfault class) says nothing
/// about them and must not be cached as "no".
fn probe_answer(code: Option<i32>, stdout: &str) -> Option<InterpPlugins> {
    match code? {
        0 => parse_interp_plugins(stdout),
        _ => Some(InterpPlugins { rife: false, trt: false }),
    }
}

/// Where interpolate-rife.vpy looks for pre-built TensorRT engines (same order as the script:
/// OMNIDECK_TRT_ENGINE_DIR > $XDG_CACHE_HOME/omnideck-trt > ~/.cache/omnideck-trt).
fn trt_engine_dir() -> Option<PathBuf> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    env("OMNIDECK_TRT_ENGINE_DIR")
        .or_else(|| env("XDG_CACHE_HOME").map(|c| c.join("omnideck-trt")))
        .or_else(|| env("HOME").map(|h| h.join(".cache/omnideck-trt")))
}

/// Pre-built engines (`*.engine`) in `dir`; 0 when it does not exist. Without one, `ai` never
/// uses TensorRT even when the plugin loads.
fn count_trt_engines(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .filter(|e| e.file_name().to_string_lossy().ends_with(".engine"))
                .count()
        })
        .unwrap_or(0)
}

const INTERP_PROBE: &str = "import importlib.util, vapoursynth as vs\n\
c = vs.core\n\
print('rife=%d' % hasattr(c, 'rife'))\n\
print('trt=%d' % (hasattr(c, 'trt') and importlib.util.find_spec('vsmlrt') is not None))\n";

fn yes_no(b: bool) -> &'static str {
    if b {
        "yes"
    } else {
        "no"
    }
}

/// The report lines for the GPU interpolation plugins (shared by `report()` and `doctor`).
pub fn interp_plugins_lines() -> [String; 2] {
    match interp_plugins() {
        Some(p) => {
            let trt = if p.trt {
                match trt_engine_dir() {
                    Some(dir) => format!(
                        "yes ({} pre-built engines in {})",
                        count_trt_engines(&dir),
                        dir.display()
                    ),
                    None => "yes (engine dir unknown)".into(),
                }
            } else {
                "no".into()
            };
            [format!("rife (ncnn) plugin: {}", yes_no(p.rife)), format!("trt (vsmlrt) plugin: {trt}")]
        }
        None => ["rife (ncnn) plugin: unknown (probe failed)".into(), "trt (vsmlrt) plugin: unknown".into()],
    }
}

const TEMPLATES: &[(&str, &str)] = &[
    ("mpv.conf", include_str!("../profiles/mpv.conf")),
    ("input.conf", include_str!("../profiles/input.conf")),
    ("omnideck-toggles.lua", include_str!("../profiles/omnideck-toggles.lua")),
    ("interpolate-basic.vpy", include_str!("../profiles/interpolate-basic.vpy")),
    ("interpolate-ultra.vpy", include_str!("../profiles/interpolate-ultra.vpy")),
    ("interpolate-rife.vpy", include_str!("../profiles/interpolate-rife.vpy")),
    ("denoise.vpy", include_str!("../profiles/denoise.vpy")),
];

/// Files starting with this marker belong to OmniDeck and are rewritten freely; a file
/// whose header was removed is user-owned and never touched again. Lua uses `--` comments,
/// so the marker is accepted behind either comment leader.
const GENERATED_HEADER: &str = "# omnideck-generated";

fn is_generated(content: &str) -> bool {
    content.starts_with(GENERATED_HEADER) || content.starts_with("-- # omnideck-generated")
}

fn render(template: &str, dir: &Path, tier: &Tier) -> String {
    // The .vpy scripts can't be handed the panel rate at runtime: mpv's vapoursynth
    // filter injects display_fps from the VO only (0 at init; --display-fps-override is
    // NOT forwarded — measured on mpv 0.40). So the session's RandR rate is baked here,
    // 0.0 when unknown (desktop) — the scripts then use mpv's value or their 60 fallback.
    // Floor at 30, matching the `.vpy` consumers: a rate they'd reject as "unknown" (<=30)
    // must not be baked as if it were real, or mpv paces at it while interpolation targets 60.
    let hint = effective_hz(tier);
    // Ultra's sustainability budget: src_pixels × target_fps the CPU can be trusted to
    // FlowFPS through real film. 12 Mpx/s per thread, anchored to an i7-14700K's known-good
    // (1080p→82.5 on 28t) and known-desync (1080p→165) real-world data points; 0
    // (unknown thread count) disables the cap in the script.
    let budget_px = tier.cpu_threads as f64 * 12_000_000.0;
    // The same for the cheaper BASIC path, used above 1080p only. Measured on a 14700K with film-like
    // motion: 4K to 72 Hz runs at 1.25 of real time on 16 threads and 1.34 on 28, 4K to 144 Hz at 0.79.
    let smooth_px = (tier.cpu_threads as f64 * 38_000_000.0).min(800_000_000.0);
    // Optional forced-samplerate directive; empty (no line) when 0, so the DAC's native rate
    // is left bit-perfect for everyone who doesn't opt in.
    let audio_line = if tier.audio_samplerate > 0 {
        format!("audio-samplerate={}", tier.audio_samplerate)
    } else {
        String::new()
    };
    template
        .replace("{{PROFILE_DIR}}", &dir.to_string_lossy())
        .replace("{{TIER_INFO}}", &tier_info(tier))
        .replace("{{DISPLAY_FPS_HINT}}", &format!("{hint:.3}"))
        .replace("{{ULTRA_BUDGET_PX}}", &format!("{budget_px:.0}"))
        .replace("{{SMOOTH_BUDGET_PX}}", &format!("{smooth_px:.0}"))
        .replace("{{AUDIO_SAMPLERATE_LINE}}", &audio_line)
        .replace("{{HWDEC}}", if tier.vapoursynth { "auto-copy" } else { "auto-safe" })
        .replace("{{VAPOURSYNTH}}", yes_no(tier.vapoursynth))
}

/// Render the profile set for this hardware into ~/.config/omnideck/mpv-profiles/,
/// returning the mpv.conf path to `--include`. Idempotent and cheap: files are only
/// written when their rendered content changed, and user-owned files are skipped.
pub fn ensure_profiles(tier: &Tier) -> Option<PathBuf> {
    if !tier.usable {
        tracing::info!("mpv-profiles: no usable GPU — skipping auto-profiles");
        return None;
    }
    let dir = crate::config::config_base()?.join("omnideck/mpv-profiles");
    std::fs::create_dir_all(&dir).ok()?;
    for (name, template) in TEMPLATES {
        let path = dir.join(name);
        let content = render(template, &dir, tier);
        match std::fs::read_to_string(&path) {
            // Empty is never "user-owned": it's the corpse of an interrupted write — repair
            // it rather than honoring a blank file as a deliberate opt-out forever.
            Ok(cur) if !is_generated(&cur) && !cur.trim().is_empty() => {
                tracing::debug!("mpv-profiles: {name} is user-owned (header removed), keeping it");
                continue;
            }
            Ok(cur) if cur == content => continue,
            Ok(_) => {}                                    // ours and stale — rewrite below
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {} // missing — (re)create
            Err(e) => {
                // Any other read error (permissions, non-UTF-8 content a user pasted after
                // stripping the header, transient I/O): the file may be user-owned, and the
                // contract is "OmniDeck never touches it". Skip rather than clobber it.
                tracing::warn!("mpv-profiles: can't read {name} ({e}) — not overwriting");
                continue;
            }
        }
        // Atomic (temp + rename), same contract as config.toml: a crash mid-write must not
        // leave a truncated header-less file, which the user-owned check above would then
        // refuse to repair on every future boot while media_play keeps --include-ing it.
        if let Err(e) = crate::config::write_atomic(&path, content.as_bytes()) {
            tracing::warn!("mpv-profiles: writing {name} failed: {e}");
            return None;
        }
    }
    Some(dir.join("mpv.conf"))
}

/// The `--include=` path for media_play's auto-profile launch, or None when the host
/// can't run the set (no real GPU, no writable config dir). Takes the
/// display mode the caller already resolved, so playback doesn't re-probe RandR here.
pub fn auto_include(
    display: Option<crate::gpu::DisplayMode>,
    display_fps_override: f64,
    audio_samplerate: u32,
) -> Option<PathBuf> {
    let tier = probe_tier(display, display_fps_override, audio_samplerate);
    if !tier.vapoursynth {
        tracing::info!("mpv-profiles: this mpv has no VapourSynth filter — no interpolation and no denoise");
    }
    ensure_profiles(&tier)
}

/// Human-readable report for the `omnideck mpvprofiles` CLI.
pub fn report() -> String {
    let ms = crate::config::load_or_create().media_server;
    let tier = probe_tier(crate::gpu::session_display_mode(), ms.display_fps, ms.audio_samplerate);
    let mut s = String::from("OmniDeck mpv profile set\n");
    s.push_str(&format!("  vapoursynth mpv: {}\n", vapoursynth_available()));
    for line in interp_plugins_lines() {
        s.push_str(&format!("  {line}\n"));
    }
    s.push_str(&format!("  {}\n", tier_info(&tier)));
    match ensure_profiles(&tier) {
        Some(conf) => {
            s.push_str(&format!("  rendered:        {}\n", conf.parent().unwrap_or(&conf).display()));
            s.push_str("  mpv usage:       mpv --include=");
            s.push_str(&conf.to_string_lossy());
            s.push_str(" <file>\n");
        }
        None => s.push_str("  rendered:        NO (no usable GPU or config dir)\n"),
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tier_165() -> Tier {
        Tier {
            display: Some((2560, 1440, 165.0)),
            cpu_threads: 28,
            gpu: "NVIDIA (nvidia)".into(),
            usable: true,
            display_fps_override: 0.0,
            audio_samplerate: 0,
            vapoursynth: true,
        }
    }

    #[test]
    fn render_bakes_dir_tier_and_rate_and_keeps_header() {
        let dir = Path::new("/cfg/omnideck/mpv-profiles");
        let tier = tier_165();
        for (name, template) in TEMPLATES {
            let out = render(template, dir, &tier);
            assert!(is_generated(&out), "{name}: generated header missing");
            assert!(!out.contains("{{"), "{name}: unrendered placeholder");
            assert!(out.contains("2560x1440 @ 165.0 Hz"), "{name}: tier info missing");
            // Nothing host-personal may leak from the template source.
            assert!(!out.contains("/home/"), "{name}: hardcoded home path");
        }
        let conf = render(TEMPLATES[0].1, dir, &tier);
        // input-conf would REPLACE the user's own ~/.config/mpv/input.conf (script bindings
        // don't need it); soxr fails audio init closed on FFmpeg builds without libsoxr.
        // Check DIRECTIVES (uncommented lines) — the conf's comments explain both bans.
        let directive = |opt: &str| conf.lines().any(|l| l.trim_start().starts_with(opt));
        assert!(!directive("input-conf="), "mpv.conf must not override the user's input.conf");
        assert!(!directive("af="), "mpv.conf must not pin an af chain (soxr fails closed)");
        // The toggle script owns the filter dimensions (no preset combo-profiles anymore);
        // it must be loaded by the conf and know where the .vpy files live.
        assert!(conf.contains("scripts-append=/cfg/omnideck/mpv-profiles/omnideck-toggles.lua"));
        let lua = render(
            TEMPLATES.iter().find(|(n, _)| *n == "omnideck-toggles.lua").unwrap().1,
            dir,
            &tier,
        );
        assert!(lua.contains("VPY = \"/cfg/omnideck/mpv-profiles\""), "lua: vpy dir not baked");
        assert!(lua.contains("interpolate-ultra.vpy"), "lua: ultra path missing");
        // The session rate is baked into the interpolation scripts (mpv does not forward
        // --display-fps-override into VapourSynth) — and 0.0 when there is no session.
        for vpy in ["interpolate-basic.vpy", "interpolate-ultra.vpy"] {
            let t = TEMPLATES.iter().find(|(n, _)| *n == vpy).unwrap().1;
            assert!(render(t, dir, &tier).contains("float(\"165.000\")"), "{vpy}: hint not baked");
            let no_display = Tier {
                display: None,
                cpu_threads: 8,
                gpu: "x".into(),
                usable: true,
                display_fps_override: 0.0,
                audio_samplerate: 0,
                vapoursynth: true,
            };
            assert!(render(t, dir, &no_display).contains("float(\"0.000\")"));
        }
    }

    /// An mpv without VapourSynth got no profile at all: no HDR tone mapping, no better scaling.
    /// Only what needs the filter may go, and hardware decoding need not copy for it then.
    #[test]
    fn without_vapoursynth_only_the_filters_are_missing() {
        let dir = Path::new("/cfg/omnideck/mpv-profiles");
        let conf = |vapoursynth| render(template("mpv.conf"), dir, &Tier { vapoursynth, ..tier_165() });
        let lines = |conf: String| conf.lines().filter(|l| !l.starts_with('#')).map(str::to_string).collect::<Vec<_>>();
        let (with, without) = (lines(conf(true)), lines(conf(false)));
        let differ: Vec<_> = with.iter().zip(&without).filter(|(a, b)| a != b).collect();
        assert_eq!(with.len(), without.len());
        assert_eq!(differ, [(&"hwdec=auto-copy".to_string(), &"hwdec=auto-safe".to_string())]);
        assert!(without.contains(&"vo=gpu-next".to_string()) && without.contains(&"profile=high-quality".to_string()));
    }

    #[test]
    fn ultra_profile_halves_only_above_100hz() {
        // The policy lives in the .vpy (rate resolved at runtime); pin the template
        // text so a rework can't silently drop the sustainability cap.
        let ultra = TEMPLATES
            .iter()
            .find(|(n, _)| *n == "interpolate-ultra.vpy")
            .unwrap()
            .1;
        assert!(ultra.contains("dfps / 2 if dfps > 100 else dfps"));
        // Cap #2 (2026-07-08 two-host bench): the pixel-rate budget and its 2×-source
        // floor — a 60 Hz display never trips the halving, but a 4K source can max the
        // CPU anyway. Baked as threads × 12 Mpx/s (28t → 336M), 0 disables.
        assert!(ultra.contains("w * h * target > budget"), "ultra: pixel budget dropped");
        assert!(ultra.contains("target < 2 * src_fps"), "ultra: 2x-source floor dropped");
        let dir = Path::new("/cfg/omnideck/mpv-profiles");
        assert!(render(ultra, dir, &tier_165()).contains("float(\"336000000\")"));
        let unknown_cpu = Tier {
            display: None,
            cpu_threads: 0,
            gpu: "x".into(),
            usable: true,
            display_fps_override: 0.0,
            audio_samplerate: 0,
            vapoursynth: true,
        };
        assert!(render(ultra, dir, &unknown_cpu).contains("float(\"0\")"));
        let basic = TEMPLATES
            .iter()
            .find(|(n, _)| *n == "interpolate-basic.vpy")
            .unwrap()
            .1;
        assert!(!basic.contains("/ 2"), "basic must keep the full display target");
    }

    /// What the two CPU scripts decide, run in plain python3 with a stand-in for VapourSynth that
    /// notes the calls: the output rate for a source, display and CPU, or none (the film as it is).
    #[test]
    fn cpu_interpolation_policy() {
        let Some(py) = interpreter(&["python3"]) else {
            return;
        };
        const CHECK: &str = r##"
import os, sys, types
os.environ.pop("OMNIDECK_DISPLAY_FPS", None)
class Clip:
    def __init__(self, w, h): self.width, self.height, self.fps = w, h, None
    def set_output(self): pass
def run(src, w, h, fps, hz):
    seen = {}
    def assume(c, fpsnum, fpsden): c.fps = types.SimpleNamespace(numerator=fpsnum, denominator=fpsden); return c
    def rate(c, *a, num, den, **k): seen["hz"] = round(num / den, 2); return c
    def analyse(s, **k): seen["overlap"] = k["overlap"]
    def sup(c, pel, sharp): seen["pel"] = pel
    ns = types.SimpleNamespace
    core = ns(clear_cache=lambda: seen.update(cleared="hz" in seen), std=ns(AssumeFPS=assume),
              resize=ns(Bicubic=lambda c, width, height: Clip(width, height)),
              mv=ns(Super=sup, Analyse=analyse, BlockFPS=rate, FlowFPS=rate))
    sys.modules["vapoursynth"] = ns(core=core)
    exec(src, {"video_in": Clip(w, h), "container_fps": fps, "display_fps": hz})
    assert not seen or src is rife or seen["cleared"], "mpv's black stand-ins are kept"
    return seen and (seen["hz"], seen["pel"], seen["overlap"])
smooth, ultra, smooth8, smooth_unknown, rife = sys.argv[1:]
# the GPU script's own CPU path, as a script of its own
rife = ("import vapoursynth as vs\ncore, dfps, source = vs.core, display_fps, container_fps\n"
        + rife[rife.index("def blockfps"):rife.index("# ---- colour props")] + "blockfps(video_in)\n")
film, FHD, QHD, UHD = 23.976, (1920, 1080), (2560, 1440), (3840, 2160)
cases = [
    # up to 1080p: the full display rate, whatever the CPU
    ((smooth, *FHD, film, 288.0), (288.0, 2, 8)), ((smooth8, *FHD, film, 165.0), (165.0, 2, 8)),
    # above: cheaper, and a rate the CPU can hold
    ((smooth, *QHD, film, 165.0), (165.0, 2, 4)), ((smooth, *QHD, film, 240.0), (120.0, 2, 4)),
    ((smooth, *UHD, film, 60.0), (60.0, 1, 4)), ((smooth, *UHD, film, 144.0), (72.0, 1, 4)),
    ((smooth, 3840, 1600, film, 120.0), (120.0, 1, 4)), ((smooth8, *QHD, film, 144.0), (72.0, 2, 4)),
    # less than twice the film's rate would be left, or it is fast already
    ((smooth8, *UHD, film, 60.0), {}), ((smooth, *UHD, 50.0, 144.0), {}), ((smooth, *UHD, 60.0, 144.0), {}),
    ((smooth_unknown, *UHD, film, 144.0), (144.0, 1, 4)),
    # never 17 times or more: mpv aborts
    ((smooth, 640, 480, 15.0, 288.0), (144.0, 2, 8)), ((smooth, 640, 480, 2.0, 165.0), (20.62, 2, 8)),
    ((ultra, 640, 480, 8.0, 288.0), (72.0, 2, 8)), ((ultra, *FHD, film, 144.0), (72.0, 2, 8)),
    ((rife, 640, 480, 15.0, 288.0), (144.0, 2, 8)), ((rife, *FHD, film, 165.0), (165.0, 2, 8)),
]
bad = [(c[1:], want, run(*c)) for c, want in cases if run(*c) != want]
print("cases", len(cases), "bad", bad)
sys.exit(1 if bad else 0)
"##;
        let dir = Path::new("/cfg/omnideck/mpv-profiles");
        let on = |threads| Tier { display: None, cpu_threads: threads, ..tier_165() };
        let smooth = |threads| render(template("interpolate-basic.vpy"), dir, &on(threads));
        run_script_test(
            std::process::Command::new(py)
                .args(["-c", CHECK, &smooth(28), &render(template("interpolate-ultra.vpy"), dir, &on(28))])
                .args([&smooth(8), &smooth(0), template("interpolate-rife.vpy")]),
        );
    }

    fn template(name: &str) -> &'static str {
        TEMPLATES.iter().find(|(n, _)| *n == name).unwrap_or_else(|| panic!("{name} not registered")).1
    }

    /// First interpreter of `names` on PATH. Script-driven tests skip (loudly) without one, unless
    /// OMNIDECK_REQUIRE_SCRIPT_TESTS=1 makes the absence a failure (set it where CI installs them).
    fn interpreter(names: &[&str]) -> Option<PathBuf> {
        let found = std::env::var_os("PATH").and_then(|path| {
            std::env::split_paths(&path)
                .flat_map(|dir| names.iter().map(move |n| dir.join(n)))
                .find(|p| p.is_file())
        });
        if found.is_none() {
            assert!(
                std::env::var("OMNIDECK_REQUIRE_SCRIPT_TESTS").as_deref() != Ok("1"),
                "none of {names:?} on PATH"
            );
            eprintln!("SKIPPED: none of {names:?} on PATH");
        }
        found
    }

    fn run_script_test(cmd: &mut std::process::Command) {
        let out = cmd.output().expect("spawn interpreter");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        println!("{stdout}");
        assert!(out.status.success(), "script test failed:\n{stdout}\n{stderr}");
    }

    /// The rendered toggles script driven through a mock of mpv's Lua API
    /// (tests/lua/toggles_harness.lua): F4 cycles from the selection when ai falls back, a fallback
    /// really swaps the chain to the CPU script, status re-read after seeks, an even picture rate
    /// for every interpolation, opt-in llm-guard, bounded subprocesses, size class from the demuxer.
    #[test]
    fn toggles_behaviour_harness() {
        let Some(lua) = interpreter(&["luajit", "lua5.1", "lua5.2", "lua5.3", "lua5.4", "lua"]) else {
            return;
        };
        let dir = std::env::temp_dir().join(format!("omnideck-toggles-harness-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["omnideck-toggles.lua", "interpolate-rife.vpy"] {
            std::fs::write(dir.join(name), render(template(name), &dir, &tier_165())).unwrap();
        }
        let no_filters = Tier { vapoursynth: false, ..tier_165() };
        std::fs::write(dir.join("no-filters.lua"), render(template("omnideck-toggles.lua"), &dir, &no_filters)).unwrap();
        let harness = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/lua/toggles_harness.lua");
        run_script_test(std::process::Command::new(lua).arg(harness).arg(dir.join("omnideck-toggles.lua")).arg(dir.join("no-filters.lua")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// interpolate-rife.vpy's target policy (clean_ks/pick_k) with its real CAP/HEADROOM constants,
    /// executed in plain python3 (no VapourSynth needed). Expected k values match runs on a real TV
    /// (1080p288: TRT fhd x4, sd x6, ncnn fhd x2).
    #[test]
    fn rife_target_policy() {
        let Some(py) = interpreter(&["python3"]) else {
            return;
        };
        const CHECK: &str = r##"
import ast, re, sys
src = sys.argv[1]
code = src[src.index("def clean_ks"):src.index("# ---- TensorRT")]
CAP = ast.literal_eval(re.search(r"^CAP = (\{.*?\}\})", src, re.S | re.M).group(1))
HEADROOM = float(re.search(r"^HEADROOM = ([0-9.]+)", src, re.M).group(1))
def k(hz, source, eng, cls, extra=None):
    g = {"hz": hz, "source": source, "extra": extra or {}, "HEADROOM": HEADROOM}
    exec(code, g)
    return g["pick_k"](CAP[eng][cls])
cases = [
    ((287.927, 23.976, "trt", "fhd"), 4), ((287.927, 23.976, "trt", "sd"), 6),
    ((287.927, 23.976, "ncnn", "fhd"), 2), ((143.963, 23.976, "trt", "fhd"), 3),
    ((143.963, 23.976, "ncnn", "fhd"), 2), ((60.0, 29.97, "trt", "fhd"), 2),
    ((60.0, 23.976, "trt", "fhd"), None), ((165.0, 23.976, "trt", "fhd"), None),
    ((287.927, 23.976, "trt", "fhd", {"t": "95"}), 3), ((287.927, 23.976, "ncnn", "fhd", {"f": "95.9"}), 4),
]
bad = [(c, want, k(*c)) for c, want in cases if k(*c) != want]
print("cases", len(cases), "bad", bad)
sys.exit(1 if bad else 0)
"##;
        run_script_test(std::process::Command::new(py).args(["-c", CHECK, template("interpolate-rife.vpy")]));
    }

    /// Load-bearing lines that no behaviour test can reach without a GPU: each pins a measured
    /// failure (Xid 13 at gpu_thread >= 2, the TRT re-load segfault, engine builds inside mpv,
    /// the R81 _ColorRange alias) or the colour contract.
    #[test]
    fn rife_template_keeps_measured_guards() {
        let rife = template("interpolate-rife.vpy");
        assert!(rife.contains("NCNN_MODEL, NCNN_GPU_THREAD = 23, 1") && rife.contains("gpu_thread=NCNN_GPU_THREAD"));
        assert!(rife.contains("\npin_trt_libraries()\n") && rife.contains("RTLD_NODELETE"));
        assert!(rife.contains("vsmlrt.convert_model = refuse_build"));
        assert!(!rife.contains("del p") && !rife.contains("range=legacy"));
        assert!(rife.contains("format=src.format.id"), "synthesized frames must return to the source YUV");
        assert!(!rife.contains("get_frame("), "no frame fetch at init (mpv hands a dummy)");
        let tagged = rife.split("def scene_tagged(").nth(1).unwrap().split("\ndef ").next().unwrap();
        assert!(tagged.contains("BlankClip(proxy, length=2) + proxy[2:]"), "mv.Analyse fetches frames 0-1 at init");
        assert!(!rife.contains("write_status(**info)\n"), "no interim status: the Lua could take it for the final one");
        assert!(rife.contains(r#"hasattr(core, "mv")"#), "the CPU path must not raise without MVTools");
        assert!(!rife.contains("transfer="), "no PQ linearization");
        // The Lua preflight parses this line; both sides must agree on the format.
        assert!(rife.contains(r#"NEED_MIB_SPEC = "trt:"#));
        let dir = Path::new("/cfg/omnideck/mpv-profiles");
        assert!(render(rife, dir, &tier_165()).contains("float(\"165.000\")"), "rife: hint not baked");
    }

    #[test]
    fn interp_plugin_probe_parses() {
        assert_eq!(parse_interp_plugins("rife=1\ntrt=0\n"), Some(InterpPlugins { rife: true, trt: false }));
        assert_eq!(parse_interp_plugins("rife=0\ntrt=1"), Some(InterpPlugins { rife: false, trt: true }));
        assert_eq!(parse_interp_plugins("rife=1\n"), None, "a truncated answer is not definitive");
        assert_eq!(parse_interp_plugins(""), None);
        // exit 1 (no vapoursynth module) is a definitive "no"; death by signal is not cached
        let none = InterpPlugins { rife: false, trt: false };
        assert_eq!(probe_answer(Some(1), ""), Some(none));
        assert_eq!(probe_answer(None, "rife=1\ntrt=1\n"), None);
        assert_eq!(probe_answer(Some(0), "rife=1\ntrt=1\n"), Some(InterpPlugins { rife: true, trt: true }));
    }

    #[test]
    fn trt_engines_are_counted_by_extension() {
        let dir = std::env::temp_dir().join(format!("omnideck-trt-count-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["a.onnx.1920x1088_fp16.engine", "a.onnx.1920x1088_fp16.engine.cache", "b.engine.onnx", "c.engine"] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        assert_eq!(count_trt_engines(&dir), 2);
        assert_eq!(count_trt_engines(&dir.join("missing")), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tier_info_without_display_says_so() {
        let t = Tier {
            display: None,
            cpu_threads: 8,
            gpu: "AMD (amdgpu)".into(),
            usable: true,
            display_fps_override: 0.0,
            audio_samplerate: 0,
            vapoursynth: true,
        };
        assert!(tier_info(&t).contains("unknown"));
    }

    #[test]
    fn audio_samplerate_line_present_only_when_set() {
        let dir = Path::new("/cfg/omnideck/mpv-profiles");
        let mut t = tier_165();
        // 0 → no forced-samplerate directive (native rate stays bit-perfect).
        assert!(!render(TEMPLATES[0].1, dir, &t).contains("audio-samplerate"));
        t.audio_samplerate = 96000;
        assert!(render(TEMPLATES[0].1, dir, &t).contains("audio-samplerate=96000"));
    }

    #[test]
    fn display_fps_override_wins_over_detected_and_reaches_the_vpy() {
        let dir = Path::new("/cfg/omnideck/mpv-profiles");
        // Detected panel says 60, but the explicit config override is 165.08 → the .vpy hint
        // must bake the override (this is the daily-desktop / no-session path).
        let mut t = tier_165();
        t.display = Some((2560, 1440, 60.0));
        t.display_fps_override = 165.08;
        let basic = TEMPLATES.iter().find(|(n, _)| *n == "interpolate-basic.vpy").unwrap().1;
        assert!(render(basic, dir, &t).contains("float(\"165.080\")"));
        assert!(tier_info(&t).contains("165.1 Hz (config)"));
        // A sub-30 override is treated as "unknown" and does NOT win over a real detected rate.
        let mut t2 = tier_165(); // detected 165
        t2.display_fps_override = 24.0;
        let basic_out = render(basic, dir, &t2);
        assert!(basic_out.contains("float(\"165.000\")"), "sub-30 override must not clobber the detected rate");
    }
}
