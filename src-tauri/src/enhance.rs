// OmniDeck — optional per-PWA streaming enhancement.
//
// A web tile that opts in runs inside its OWN nested gamescope: the browser gets a 1080p
// screen, and gamescope upscales that to the display with NIS, FSR or SGSR. Nothing outside
// that one process group changes: the session's gamescope, other apps and the display mode
// are never touched.
//
// Anything missing (gamescope, the filter, a GPU, a display above 1080p) is a `Skip`: the tile
// launches the normal way and the UI says why.
use crate::apps::{self, App};
use crate::capability::Gpu;
use serde::{Deserialize, Deserializer, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// The size of the browser's nested screen: the most the streaming sites serve a Linux browser.
const SOURCE: (u32, u32) = (1920, 1080);

/// A tile's saved choice (`enhancement` in its `[[apps]]` entry). Absent means off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(rename_all = "lowercase")]
pub enum Enhancement {
    #[default]
    Off,
    Auto,
    Nis,
    Fsr,
    Sgsr,
}

/// Lenient on purpose: a typo in a hand-edited config must cost this one option, not make the
/// whole config.toml unparseable (which would drop the user to defaults).
impl<'de> Deserialize<'de> for Enhancement {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match String::deserialize(d)?.to_ascii_lowercase().as_str() {
            "auto" => Self::Auto,
            "nis" => Self::Nis,
            "fsr" => Self::Fsr,
            "sgsr" => Self::Sgsr,
            _ => Self::Off,
        })
    }
}

/// The enhancement that applies to `tile`. Only browser tiles qualify, and not the ones in the
/// games category (cloud gaming): an extra compositor adds latency there.
pub fn for_tile(tile: &App, is_game: bool) -> Enhancement {
    if is_game || tile.exec.first().is_none_or(|c| c != "BROWSER") {
        return Enhancement::Off;
    }
    tile.enhancement.unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    Nis,
    Fsr,
    Sgsr,
}

impl Filter {
    /// gamescope's `-F` value.
    fn flag(self) -> &'static str {
        match self {
            Self::Nis => "nis",
            Self::Fsr => "fsr",
            Self::Sgsr => "sgsr",
        }
    }
}

/// How the nested gamescope presents its own window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Backend {
    /// An X11 window in the gamescope session. The switcher, watchdog and navpad all manage
    /// windows through the session's Xwayland, so this one must be there too.
    SessionX11,
    DesktopX11,
    DesktopWayland,
}

/// Why a tile that asked for enhancement launches normally instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Skip {
    NoGamescope,
    NoGpu,
    NoFilter(Enhancement),
    NoBackend,
    UnknownDisplay,
    NotNeeded(u32, u32),
    Browser,
    Profile,
    GamescopeFailed,
}

impl Skip {
    /// Why, in words for the UI: the info sheet shows it before a launch, the toast after one.
    pub fn reason(&self) -> String {
        match self {
            Self::NoGamescope => "gamescope isn't installed".into(),
            Self::NoGpu => "no usable GPU found".into(),
            Self::NoFilter(Enhancement::Auto) => "this gamescope has no upscaling filter".into(),
            Self::NoFilter(mode) => {
                format!("this gamescope has no {} filter", format!("{mode:?}").to_uppercase())
            }
            Self::NoBackend => "gamescope can't open a window here".into(),
            Self::UnknownDisplay => "couldn't read the display resolution".into(),
            Self::NotNeeded(w, h) => format!("a {w}x{h} display needs no upscaling"),
            Self::Browser => "it needs a Chromium-family browser".into(),
            Self::Profile => "couldn't create its browser profile".into(),
            Self::GamescopeFailed => "gamescope stopped right after it started".into(),
        }
    }
}

/// What the installed gamescope can do, read from its `--help`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Support {
    filters: Vec<Filter>,
    sdl: bool,
    wayland: bool,
}

/// Parse `gamescope --help`. The filter list sits in parentheses on the `-F, --filter` line and
/// each compiled-in backend has a `name => description` line. An older release without either
/// comes out as "supports nothing", which is a normal launch.
fn parse_support(help: &str) -> Support {
    let listed: Vec<&str> = help
        .lines()
        .find(|l| l.contains("--filter"))
        .and_then(|l| l.split_once('('))
        .map(|(_, l)| l.trim_end_matches([')', ' ']).split(',').map(str::trim).collect())
        .unwrap_or_default();
    let backend = |name: &str| {
        help.contains("--backend")
            && help.lines().any(|l| l.split_once("=>").is_some_and(|(n, _)| n.trim() == name))
    };
    Support {
        filters: [Filter::Nis, Filter::Fsr, Filter::Sgsr]
            .into_iter()
            .filter(|f| listed.contains(&f.flag()))
            .collect(),
        sdl: backend("sdl"),
        wayland: backend("wayland"),
    }
}

/// The installed gamescope's support, cached once it has answered. `None`: not installed, or it
/// didn't answer in time.
fn installed_support() -> Option<Support> {
    static CACHE: std::sync::OnceLock<Support> = std::sync::OnceLock::new();
    if let Some(s) = CACHE.get() {
        return Some(s.clone());
    }
    if !apps::has_bin("gamescope") {
        return None;
    }
    // gamescope prints its help to stderr; the helper captures stdout only.
    let mut cmd = Command::new("sh");
    cmd.args(["-c", "exec gamescope --help 2>&1"]);
    let out = crate::proc::output_with_timeout(cmd, Duration::from_secs(3))?;
    let support = parse_support(&String::from_utf8_lossy(&out.stdout));
    Some(CACHE.get_or_init(|| support).clone())
}

/// Auto's pick for this GPU: each vendor's own upscaler. That is a compatibility-minded rule of
/// thumb, NOT a measured quality ranking; every one of these shaders runs on any vendor's GPU.
///
/// With several GPUs, NVIDIA goes first because it is the discrete one on a PC, and gamescope
/// prefers a discrete device. A card bound to vfio-pci (VM passthrough) or to no driver can't
/// be the one compositing, so it doesn't count. Intel has no filter of its own in gamescope and
/// takes FSR, as does anything unknown.
fn preferred(gpus: &[Gpu], adreno: bool) -> Filter {
    let has = |vendor_id: &str| {
        gpus.iter().any(|g| {
            g.vendor_id == vendor_id && !matches!(g.driver.as_str(), "none" | "vfio-pci")
        })
    };
    if has("0x10de") {
        Filter::Nis
    } else if has("0x1002") {
        Filter::Fsr
    } else if adreno {
        Filter::Sgsr
    } else {
        Filter::Fsr
    }
}

/// The filter to run. Auto falls through to another filter when its pick is missing; an
/// explicit choice is never swapped for a different one.
fn choose(mode: Enhancement, auto: Filter, available: &[Filter]) -> Option<Filter> {
    let wanted = match mode {
        Enhancement::Off => vec![],
        Enhancement::Auto => vec![auto, Filter::Fsr, Filter::Nis, Filter::Sgsr],
        Enhancement::Nis => vec![Filter::Nis],
        Enhancement::Fsr => vec![Filter::Fsr],
        Enhancement::Sgsr => vec![Filter::Sgsr],
    };
    wanted.into_iter().find(|f| available.contains(f))
}

/// Qualcomm GPUs aren't PCI devices, so the capability probe can't list them.
fn has_adreno() -> bool {
    std::fs::read_dir("/sys/class/drm").into_iter().flatten().flatten().any(|e| {
        std::fs::read_link(e.path().join("device/driver"))
            .ok()
            .and_then(|d| d.file_name().map(|n| n.to_string_lossy().starts_with("msm")))
            .unwrap_or(false)
    })
}

fn pick_backend(in_session: bool, x11: bool, wayland: bool, s: &Support) -> Option<Backend> {
    if in_session {
        return (x11 && s.sdl).then_some(Backend::SessionX11);
    }
    // Always explicit: gamescope's own auto-detection falls back to taking over the display
    // (DRM) when it sees no desktop.
    if wayland && s.wayland {
        Some(Backend::DesktopWayland)
    } else if x11 && s.sdl {
        Some(Backend::DesktopX11)
    } else {
        None
    }
}

/// A decided enhanced launch: everything about the nested gamescope except the browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    filter: Filter,
    output: (u32, u32),
    backend: Backend,
}

/// Decide whether and how to enhance on this machine. `display` is the real output size.
pub fn plan(mode: Enhancement, display: Option<(u32, u32)>) -> Result<Plan, Skip> {
    let support = installed_support().ok_or(Skip::NoGamescope)?;
    let cap = crate::capability::probe();
    let adreno = has_adreno();
    if !cap.has_real_gpu && !adreno {
        return Err(Skip::NoGpu);
    }
    let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    let backend =
        pick_backend(crate::session::in_session(), set("DISPLAY"), set("WAYLAND_DISPLAY"), &support);
    decide(mode, preferred(&cap.gpus, adreno), &support, backend, display)
}

fn decide(
    mode: Enhancement,
    auto: Filter,
    support: &Support,
    backend: Option<Backend>,
    display: Option<(u32, u32)>,
) -> Result<Plan, Skip> {
    let filter = choose(mode, auto, &support.filters).ok_or(Skip::NoFilter(mode))?;
    let backend = backend.ok_or(Skip::NoBackend)?;
    let output = display.ok_or(Skip::UnknownDisplay)?;
    // Aspect is preserved, so the smaller ratio is the scale: both sides must be larger.
    if output.0 <= SOURCE.0 || output.1 <= SOURCE.1 {
        return Err(Skip::NotNeeded(output.0, output.1));
    }
    Ok(Plan { filter, output, backend })
}

impl Plan {
    /// The full argv. `urls` are the tile's arguments, already past the URL-only browser guard;
    /// everything else here is fixed by OmniDeck.
    pub fn argv(&self, browser: &str, profile: &Path, urls: &[String]) -> Vec<String> {
        let backend = if self.backend == Backend::DesktopWayland { "wayland" } else { "sdl" };
        let mut v: Vec<String> = ["gamescope", "--backend", backend, "-f", "-S", "fit", "-F"]
            .map(String::from)
            .into();
        v.push(self.filter.flag().into());
        for (flag, n) in
            [("-W", self.output.0), ("-H", self.output.1), ("-w", SOURCE.0), ("-h", SOURCE.1)]
        {
            v.extend([flag.to_string(), n.to_string()]);
        }
        v.extend(["--".into(), browser.into()]);
        // Same window flags as a normal session launch: the nested screen is X11, 1:1, and the
        // page should fill it. The profile is new, so skip the browser's first-run pages.
        v.extend(
            [
                "--start-fullscreen",
                "--ozone-platform=x11",
                "--force-device-scale-factor=1",
                "--no-first-run",
                "--no-default-browser-check",
            ]
            .map(String::from),
        );
        v.push(profile_arg(profile));
        v.extend(urls.iter().cloned());
        v
    }

    /// The environment the nested gamescope must not, or must, inherit. Call this last.
    ///
    /// gamescope's Vulkan layer is for the programs INSIDE a gamescope. A session exports the
    /// variable that turns it on; in the nested gamescope itself the layer hooks the swapchain of
    /// gamescope's own window and stops with a "Gamescope WSI Layer Error" box.
    ///
    /// In a session, also pin gamescope's window to the session's Xwayland even when a parent
    /// compositor's Wayland socket leaked in. gamescope clears the SDL variables for its child.
    pub fn apply_env(&self, cmd: &mut Command) {
        cmd.env_remove("ENABLE_GAMESCOPE_WSI");
        if self.backend == Backend::SessionX11 {
            cmd.env("SDL_VIDEODRIVER", "x11")
                .env("SDL_VIDEO_DRIVER", "x11")
                .env_remove("WAYLAND_DISPLAY");
        }
    }
}

fn profile_arg(profile: &Path) -> String {
    format!("--user-data-dir={}", profile.display())
}

/// A tile id as one safe file name. Everything but `[A-Za-z0-9_-]` is %-encoded, so `..` and
/// `/` can't escape the directory and two ids can't share a profile.
fn profile_name(tile: &str) -> Option<String> {
    let name: String = tile
        .bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'-' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    (!name.is_empty() && name.len() <= 200).then_some(name)
}

/// The tile's own browser profile directory. Chromium hands a launch to whichever process
/// already owns the profile, so with the user's normal profile the page would open in their
/// running browser, outside the nested gamescope, and OmniDeck would lose track of it. One
/// profile per tile keeps every enhanced app in its own process group. OmniDeck only names and
/// creates the directory; it never reads what the browser stores there.
pub fn profile_dir(tile: &str) -> Option<PathBuf> {
    Some(apps::data_dir()?.join("pwa-profiles").join(profile_name(tile)?))
}

/// Create the profile directory owner-only: it will hold the site's login.
pub fn create_profile(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)
}

fn cmdline_uses_profile(cmdline: &[u8], profile: &Path) -> bool {
    let want = profile_arg(profile);
    cmdline.split(|b| *b == 0).any(|a| a == want.as_bytes())
}

/// Is `group` an enhanced tile? Its leader is the nested gamescope, whose argv carries one of our
/// per-tile profiles. Such a group shares nothing with the browser the normal web tiles run in.
pub fn is_enhanced(group: u32) -> bool {
    let Some(profiles) = apps::data_dir().map(|d| d.join("pwa-profiles")) else { return false };
    std::fs::read(format!("/proc/{group}/cmdline"))
        .is_ok_and(|c| cmdline_is_enhanced(&c, &profiles))
}

fn cmdline_is_enhanced(cmdline: &[u8], profiles: &Path) -> bool {
    let want = format!("{}/", profile_arg(profiles));
    cmdline.split(|b| *b == 0).any(|a| a.starts_with(want.as_bytes()))
}

/// The live launch already using `profile`. Its group leader is the nested gamescope, whose
/// argv still carries the profile flag. A second launch must go to this one: the new browser
/// would only hand its URL over and quit (or hang, if the switcher has the first one frozen).
pub fn running_instance(profile: &Path) -> Option<crate::watchdog::LiveApp> {
    crate::watchdog::live_apps().into_iter().find(|a| {
        std::fs::read(format!("/proc/{}/cmdline", a.group))
            .is_ok_and(|c| cmdline_uses_profile(&c, profile))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The relevant lines of `gamescope --help`, 3.17.0.
    const HELP: &str = "\
  -S, --scaler                   upscaler type (auto, integer, fit, fill, stretch)
  -F, --filter                   upscaler filter (linear, nearest, fsr, nis, pixel, sgsr)
                                     fsr => AMD FidelityFX Super Resolution 1.0
  --backend                      select rendering backend
                                     auto => autodetect (default)
                                     sdl => use SDL backend
                                     wayland => use Wayland backend
";

    fn gpu(vendor_id: &str, driver: &str) -> Gpu {
        Gpu {
            pci: String::new(),
            vendor: String::new(),
            vendor_id: vendor_id.into(),
            device_id: String::new(),
            driver: driver.into(),
            class: "0x030000".into(),
        }
    }

    fn tile(exec: &[&str], enhancement: Option<Enhancement>) -> App {
        let mut a: App = serde_json::from_value(serde_json::json!({
            "id": "t", "name": "T", "icon": "", "exec": exec, "accent": ""
        }))
        .unwrap();
        a.enhancement = enhancement;
        a
    }

    #[test]
    fn choice_round_trips_and_a_typo_only_turns_it_off() {
        let toml_for = |v: &str| {
            format!("id='n'\nname='N'\nicon=''\nexec=['BROWSER']\naccent=''\nenhancement='{v}'")
        };
        for (text, want) in [
            ("auto", Enhancement::Auto),
            ("nis", Enhancement::Nis),
            ("FSR", Enhancement::Fsr),
            ("sgsr", Enhancement::Sgsr),
            ("off", Enhancement::Off),
            ("dlss", Enhancement::Off),
        ] {
            let a: App = toml::from_str(&toml_for(text)).unwrap();
            assert_eq!(a.enhancement, Some(want), "{text}");
            let back: App = toml::from_str(&toml::to_string(&a).unwrap()).unwrap();
            assert_eq!(back.enhancement, Some(want), "{text}");
        }
        // A config from before the option stays as it was: off, and not written back.
        let old = tile(&["BROWSER"], None);
        assert_eq!(for_tile(&old, false), Enhancement::Off);
        assert!(!toml::to_string(&old).unwrap().contains("enhancement"));
    }

    #[test]
    fn only_non_game_browser_tiles_are_enhanced() {
        let auto = Some(Enhancement::Auto);
        let web = tile(&["BROWSER", "--app=https://www.netflix.com"], auto);
        assert_eq!(for_tile(&web, false), Enhancement::Auto);
        assert_eq!(for_tile(&web, true), Enhancement::Off, "cloud gaming");
        assert_eq!(for_tile(&tile(&["kodi"], auto), false), Enhancement::Off);
        assert_eq!(for_tile(&tile(&[], auto), false), Enhancement::Off);
    }

    #[test]
    fn help_text_reports_filters_and_backends() {
        let s = parse_support(HELP);
        assert_eq!(s.filters, [Filter::Nis, Filter::Fsr, Filter::Sgsr]);
        assert!(s.sdl && s.wayland);

        let older = parse_support(&HELP.replace(", pixel, sgsr", ", pixel").replace("sdl =>", "x =>"));
        assert_eq!(older.filters, [Filter::Nis, Filter::Fsr]);
        assert!(!older.sdl);

        assert_eq!(parse_support("-U, --fsr-upscaling  use FSR"), Support::default());
    }

    #[test]
    fn auto_follows_the_gpu_vendor() {
        let nvidia = gpu("0x10de", "nvidia");
        let amd = gpu("0x1002", "amdgpu");
        let intel = gpu("0x8086", "i915");
        assert_eq!(preferred(&[intel.clone(), nvidia.clone()], false), Filter::Nis);
        assert_eq!(preferred(&[amd.clone(), nvidia], false), Filter::Nis);
        assert_eq!(preferred(std::slice::from_ref(&amd), false), Filter::Fsr);
        assert_eq!(preferred(&[intel], false), Filter::Fsr);
        assert_eq!(preferred(&[], true), Filter::Sgsr);
        assert_eq!(preferred(&[], false), Filter::Fsr);
        // Handed to a VM: not the GPU that composites here.
        assert_eq!(preferred(&[gpu("0x10de", "vfio-pci"), amd], false), Filter::Fsr);
    }

    #[test]
    fn auto_falls_through_but_an_explicit_filter_is_not_swapped() {
        let old = [Filter::Nis, Filter::Fsr];
        assert_eq!(choose(Enhancement::Auto, Filter::Nis, &old), Some(Filter::Nis));
        assert_eq!(choose(Enhancement::Auto, Filter::Sgsr, &old), Some(Filter::Fsr));
        assert_eq!(choose(Enhancement::Auto, Filter::Nis, &[]), None);
        assert_eq!(choose(Enhancement::Sgsr, Filter::Nis, &old), None);
        assert_eq!(choose(Enhancement::Off, Filter::Nis, &old), None);
    }

    #[test]
    fn unsuitable_hosts_skip_instead_of_failing() {
        let s = parse_support(HELP);
        let b = Some(Backend::SessionX11);
        let go = |mode, s: &Support, b, d| decide(mode, Filter::Nis, s, b, d);
        let uhd = Some((3840, 2160));

        assert!(go(Enhancement::Auto, &s, b, uhd).is_ok());
        assert_eq!(
            go(Enhancement::Nis, &Support::default(), b, uhd),
            Err(Skip::NoFilter(Enhancement::Nis))
        );
        assert_eq!(go(Enhancement::Auto, &s, None, uhd), Err(Skip::NoBackend));
        assert_eq!(go(Enhancement::Auto, &s, b, None), Err(Skip::UnknownDisplay));
        // 1080p, 16:10 at 1920 wide, and a 1080-high ultrawide all have a fit scale of 1.
        for (w, h) in [(1280, 720), (1920, 1080), (1920, 1200), (2560, 1080)] {
            assert_eq!(go(Enhancement::Auto, &s, b, Some((w, h))), Err(Skip::NotNeeded(w, h)));
        }
        assert!(go(Enhancement::Auto, &s, b, Some((2560, 1440))).is_ok());
    }

    #[test]
    fn backend_is_always_explicit_and_x11_in_a_session() {
        let s = parse_support(HELP);
        assert_eq!(pick_backend(true, true, true, &s), Some(Backend::SessionX11));
        assert_eq!(pick_backend(false, true, true, &s), Some(Backend::DesktopWayland));
        assert_eq!(pick_backend(false, true, false, &s), Some(Backend::DesktopX11));
        assert_eq!(pick_backend(false, false, false, &s), None);
        let no_sdl = Support { sdl: false, ..s };
        assert_eq!(pick_backend(true, true, true, &no_sdl), None);
    }

    #[test]
    fn argv_nests_a_1080p_browser_at_the_display_size() {
        let p = Plan { filter: Filter::Nis, output: (3840, 2160), backend: Backend::SessionX11 };
        let argv = p.argv("brave", Path::new("/d/netflix"), &["--app=https://www.netflix.com".into()]);
        assert_eq!(
            argv.join(" "),
            "gamescope --backend sdl -f -S fit -F nis -W 3840 -H 2160 -w 1920 -h 1080 -- brave \
             --start-fullscreen --ozone-platform=x11 --force-device-scale-factor=1 --no-first-run \
             --no-default-browser-check --user-data-dir=/d/netflix --app=https://www.netflix.com"
        );
        let cmdline = argv.join("\0");
        assert!(cmdline_is_enhanced(cmdline.as_bytes(), Path::new("/d")));
        assert!(!cmdline_is_enhanced(cmdline.as_bytes(), Path::new("/other")));
        assert!(!cmdline_is_enhanced(b"brave\0--app=https://www.netflix.com", Path::new("/d")));
        assert!(cmdline_uses_profile(cmdline.as_bytes(), Path::new("/d/netflix")));
        assert!(!cmdline_uses_profile(cmdline.as_bytes(), Path::new("/d/net")));

        let mut cmd = Command::new("true");
        p.apply_env(&mut cmd);
        let env: Vec<_> = cmd.get_envs().collect();
        assert!(env.contains(&("ENABLE_GAMESCOPE_WSI".as_ref(), None)));
        assert!(env.contains(&("WAYLAND_DISPLAY".as_ref(), None)));
        assert!(env.contains(&("SDL_VIDEODRIVER".as_ref(), Some("x11".as_ref()))));

        let mut cmd = Command::new("true");
        Plan { backend: Backend::DesktopWayland, ..p }.apply_env(&mut cmd);
        // Nowhere may gamescope's own layer load into the nested gamescope.
        assert_eq!(cmd.get_envs().collect::<Vec<_>>(), [("ENABLE_GAMESCOPE_WSI".as_ref(), None)]);
    }

    #[test]
    fn profile_names_are_contained_and_distinct() {
        assert_eq!(profile_name("netflix").as_deref(), Some("netflix"));
        assert_eq!(profile_name("..").as_deref(), Some("%2E%2E"));
        assert_eq!(profile_name("../x").as_deref(), Some("%2E%2E%2Fx"));
        assert_ne!(profile_name("a/b"), profile_name("a%2Fb"));
        assert_eq!(profile_name(""), None);
        assert_eq!(profile_name(&"x".repeat(201)), None);
    }

    #[test]
    fn profile_directory_is_owner_only() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = std::env::temp_dir().join(format!("omnideck-profile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("pwa-profiles/netflix");
        create_profile(&dir).unwrap();
        create_profile(&dir).unwrap(); // already there: fine
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o077, 0);
        let _ = std::fs::remove_dir_all(&root);
    }
}
