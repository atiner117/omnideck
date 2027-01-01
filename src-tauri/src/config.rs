// OmniDeck — user config ("config is king").
// A hand-editable TOML at ~/.config/omnideck/config.toml drives the app/media
// tiles, grid columns, and sort order. Generated with sensible detected defaults
// on first run; never overwritten afterward (a parse error falls back to defaults
// in memory without clobbering the user's file, and a save edits only the keys it
// changes — config_edit.rs).
use crate::apps;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

/// The search engines with a fixed address (SEARCH_MODES in settings-defs.ts has the same).
const SEARCH_ENGINES: [(&str, &str); 4] = [
    ("duckduckgo", "https://duckduckgo.com/?q="),
    ("google", "https://www.google.com/search?q="),
    ("brave", "https://search.brave.com/search?q="),
    ("bing", "https://www.bing.com/search?q="),
];

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct Settings {
    pub grid_columns: usize,
    pub sort: String, // "alpha" | "recent"
    pub show_runtimes: bool,
    pub accent: String, // hex, e.g. "#4cc2ff"
    pub theme: String, // UI theme: "omnidark" | "oled" | "light" | "high-contrast" | "crt" | "deck"
    pub steamgriddb_key: String, // optional; fills in missing box art
    pub onboarded: bool, // false -> show the first-run wizard
    pub ui_scale: String, // legacy; size is now the smooth ui_scale_custom multiplier
    pub ui_scale_custom: f64, // UI size multiplier
    pub bg_blur: f64, // background cover-art blur in px (0 = sharp)
    pub bg_brightness: f64, // background cover-art brightness (0.3–1.0)
    pub search_provider: String, // web-search URL prefix for the global search (e.g. a SearXNG instance)
    pub search_mode: String, // "duckduckgo" | "google" | "brave" | "bing" | "searxng" | "custom"
    pub sound: bool, // subtle navigation/confirm sounds
    pub sound_volume: f64, // navigation sound volume multiplier (0.0–1.0)
    pub dashboard_recents: usize, // recently-played items shown on Home (0 = off)
    pub recents_show: String, // "games" | "apps" | "both"
    pub background_default: String, // base background: "color" | "image"
    pub background_color: String, // hex used when background_default = "color"
    pub background_image: String, // file path used when background_default = "image"
    pub game_backgrounds: bool, // overlay the focused game's cover art
    pub app_backgrounds: bool, // overlay a color wash from the focused app's icon
    pub live_wallpaper: String, // animated background: "off" | "waves" (PSP-style ribbon) | "waves-plain" (only where no image, art or color wash is shown)
    pub ambient: bool, // synthesized ambient background music (subtle, off by default)
    pub ambient_volume: f64, // ambient music volume multiplier (0.0–1.0)
    // Parental controls (pin.rs). Deterrence, not access control — see pin.rs header.
    pub pin_hash: String, // argon2 PHC hash of the parental PIN; empty = no lock. Only set_pin writes it; masked over IPC (see Config::has_pin).
    pub locked_categories: Vec<String>, // category ids the UI gates behind the PIN. Only set_locked_categories writes it (PIN-verified).
    // Privacy: both outbound lookups below are OFF unless the user turns them on (see the
    // README "Privacy" section). A config file that predates a field gets the default here.
    pub check_updates: bool, // opt-in for an automatic GitHub release check (update.rs). Nothing calls the check yet — this records the choice
    pub fetch_remote_icons: bool, // fetch web-tile favicons (icons.rs: DuckDuckGo, then the site's own /favicon.ico)
    pub overscan_pct: f64, // TV safe-area inset per edge, percent of the screen (0–10; 0 = off)
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            grid_columns: 6,
            sort: "alpha".into(),
            show_runtimes: false,
            accent: "#4cc2ff".into(),
            theme: "omnidark".into(),
            steamgriddb_key: String::new(),
            // Default TRUE so an existing config (missing this field) does NOT re-trigger
            // the wizard; a freshly generated config overrides this to false (see defaults()).
            onboarded: true,
            ui_scale: "medium".into(),
            ui_scale_custom: 1.6,
            bg_blur: 0.0,
            bg_brightness: 0.82,
            search_provider: "https://duckduckgo.com/?q=".into(),
            search_mode: "duckduckgo".into(),
            sound: true,
            sound_volume: 0.5,
            dashboard_recents: 8,
            recents_show: "both".into(),
            background_default: "color".into(),
            background_color: "#05070b".into(),
            background_image: String::new(),
            game_backgrounds: true,
            app_backgrounds: true,
            live_wallpaper: "waves".into(),
            ambient: false,
            ambient_volume: 0.35,
            pin_hash: String::new(),
            locked_categories: Vec::new(),
            // Off by default so a fresh install makes no network call the user didn't ask
            // for. A config.toml that already says `check_updates = true` keeps it.
            check_updates: false,
            fetch_remote_icons: false,
            overscan_pct: 0.0,
        }
    }
}

/// `[screensaver]` — OLED burn-in protection (roadmap Appendix C #1). The gamepad thread
/// (gamepad.rs) emits a single `idle` event after `idle_dim_secs` without pad input and
/// `active` on the next input; the frontend owns the staged presentation (dim at
/// `idle_dim_secs`, Ken-Burns pan at `ken_burns_secs`, true black at `blank_secs`) and
/// honors `enabled` — the backend always emits the transitions.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct ScreensaverConfig {
    pub enabled: bool,       // default true (frontend overlay gate)
    pub idle_dim_secs: u64,  // stage a: dim the whole UI
    pub ken_burns_secs: u64, // stage b: slow pan/zoom on cover art, hide the rails/clock
    pub blank_secs: u64,     // stage c: true black + small moving clock
    /// Idle power save (default true): from `blank_secs` on, pause every UI animation so the
    /// GPU can leave its top power state, and — when `[display] vrr_games_only` hasn't already
    /// — turn gamescope's adaptive sync off until the next input (power_save.rs). Independent
    /// of `enabled`.
    pub power_save: bool,
}

/// Manual impl (not derived): `enabled` must default ON — the derive would pick `false`,
/// silently disabling burn-in protection for every config that doesn't mention it.
impl Default for ScreensaverConfig {
    fn default() -> Self {
        Self { enabled: true, idle_dim_secs: 60, ken_burns_secs: 180, blank_secs: 600, power_save: true }
    }
}

impl ScreensaverConfig {
    /// Same posture as Settings::normalize — clamp hand-edited numerics into sane ranges
    /// and keep the stages monotonic (dim <= ken-burns <= blank) so the frontend never
    /// sees a later stage scheduled before an earlier one.
    pub fn normalize(&mut self) {
        const MAX_SECS: u64 = 86_400; // a day — effectively "never" without overflow risk
        self.idle_dim_secs = self.idle_dim_secs.clamp(5, MAX_SECS);
        self.ken_burns_secs = self.ken_burns_secs.clamp(self.idle_dim_secs, MAX_SECS);
        self.blank_secs = self.blank_secs.clamp(self.ken_burns_secs, MAX_SECS);
    }
}

/// `[display]` — how OmniDeck drives the session's output (power_save.rs).
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct DisplayConfig {
    /// Adaptive sync only while a game is in front (default true). In a gamescope session
    /// started with `--adaptive-sync`, VRR is turned off for the deck, Big Picture and
    /// non-game apps and back on for games: at a high refresh rate VRR alone holds the GPU
    /// memory clock at max (couch box: ~119 W vs ~49 W on an idle deck). False leaves VRR as
    /// gamescope was started. Read at startup; a relaunch applies a change.
    pub vrr_games_only: bool,
}

impl Default for DisplayConfig {
    fn default() -> Self {
        Self { vrr_games_only: true }
    }
}

/// Valid `settings.theme` ids. Must match the registry in src/lib/themes/themes.ts and the
/// `[data-theme]` blocks in src/lib/themes/themes.css (enforced by theme_ids_match_frontend).
/// First entry is the default.
const THEME_IDS: &[&str] = &["omnidark", "oled", "light", "high-contrast", "crt", "deck"];

/// `[appearance]` — presentation options that sit above the per-widget `[settings]` knobs
/// (library layout now; theme/accent are planned to join it). Additive: an existing
/// config.toml without the section deserializes to the defaults below.
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct Appearance {
    /// Library presentation: "rail" (XMB cascade, default) | "grid" (large poster grid)
    /// | "grid-compact" (denser grid) | "list" (rows with details).
    pub layout: String,
}

impl Default for Appearance {
    fn default() -> Self {
        Self { layout: "rail".into() }
    }
}

impl Appearance {
    /// Reset an unknown hand-edited layout to the default so the UI's render switch and
    /// the 2D nav math never see an unexpected value.
    fn normalize(&mut self) {
        if !matches!(self.layout.as_str(), "rail" | "grid" | "grid-compact" | "list") {
            self.layout = "rail".into();
        }
    }
}

/// True for a `#rrggbb` hex color — the only form the UI emits and CSS needs.
fn is_hex6(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 7 && b[0] == b'#' && b[1..].iter().all(u8::is_ascii_hexdigit)
}

impl Settings {
    /// Sanitize the hand-editable fields on load so a bad value in config.toml can't break the
    /// UI or inject anything. Numerics are clamped; colors/URLs/enums that don't match are reset
    /// to a safe default (the colors flow straight into CSS on `<main>`; `search_provider` into a
    /// browser launch — also defended at the use-site, this is belt-and-suspenders).
    fn normalize(&mut self) {
        let usual = Settings::default();
        // `nan` is a number in TOML, and `clamp` lets it through.
        let within = |v: &mut f64, lo, hi, usual| *v = if v.is_nan() { usual } else { v.clamp(lo, hi) };
        within(&mut self.ui_scale_custom, 0.8, 3.5, usual.ui_scale_custom);
        within(&mut self.bg_blur, 0.0, 24.0, usual.bg_blur);
        within(&mut self.bg_brightness, 0.3, 1.0, usual.bg_brightness);
        within(&mut self.sound_volume, 0.0, 1.0, usual.sound_volume);
        self.grid_columns = self.grid_columns.clamp(1, 12);
        self.dashboard_recents = self.dashboard_recents.min(50);

        if !is_hex6(&self.accent) {
            self.accent = "#4cc2ff".into();
        }
        // Theme ids mirror src/lib/themes/themes.ts (the CSS defines a [data-theme] block per id);
        // the theme_ids_match_frontend test keeps the three files honest. The id lands in a
        // `data-theme` ATTRIBUTE rather than a CSS value, but whitelist it on the same posture as
        // accent — the frontend clamps too, and a bad value would otherwise render unstyled.
        if !THEME_IDS.contains(&self.theme.as_str()) {
            self.theme = "omnidark".into();
        }
        if !is_hex6(&self.background_color) {
            self.background_color = "#05070b".into();
        }
        // A non-empty provider must be an http(s) URL; clear anything else (empty = "not set",
        // and the UI/launch path falls back to DuckDuckGo).
        if !self.search_provider.is_empty()
            && !self.search_provider.starts_with("https://")
            && !self.search_provider.starts_with("http://")
        {
            self.search_provider.clear();
        }
        if !matches!(self.sort.as_str(), "alpha" | "recent") {
            self.sort = "alpha".into();
        }
        // Only the address is used for a search, so the two have to agree. DuckDuckGo is what a file
        // has that says nothing (0.1.0 had no mode, later versions saved it next to an own address),
        // so there the address decides. Any other engine was chosen.
        if !matches!(self.search_mode.as_str(), "google" | "brave" | "bing" | "searxng" | "custom") {
            let known = SEARCH_ENGINES.iter().find(|(_, url)| *url == self.search_provider);
            let unknown = if self.search_provider.is_empty() { "duckduckgo" } else { "custom" };
            self.search_mode = known.map_or(unknown, |(mode, _)| mode).into();
        }
        if let Some((_, url)) = SEARCH_ENGINES.iter().find(|(mode, _)| *mode == self.search_mode) {
            self.search_provider = (*url).into();
        }
        if !matches!(self.recents_show.as_str(), "both" | "games" | "apps") {
            self.recents_show = "both".into();
        }
        if !matches!(self.background_default.as_str(), "color" | "image") {
            self.background_default = "color".into();
        }
        if !matches!(self.live_wallpaper.as_str(), "off" | "waves" | "waves-plain") {
            self.live_wallpaper = "waves".into();
        }
        within(&mut self.ambient_volume, 0.0, 1.0, usual.ambient_volume);
        within(&mut self.overscan_pct, 0.0, 10.0, usual.overscan_pct);
    }
}

/// `[launch_overrides.<tile-id>]` — per-tile launch tuning (roadmap parking-lot item:
/// "per-game launch options"), hand-editable ("config is king"):
///
/// ```toml
/// [launch_overrides.retroarch]
/// env = { MANGOHUD = "1" }
/// args = ["--verbose"]
/// ```
///
/// The key is the tile's `id` in `[[apps]]`; an imported game's has its store in front and
/// needs quotes (`"lutris:12"`).
///
/// `env` is applied to the spawned process, `args` are appended to the tile's argv —
/// custom launchers and catalog apps only (launch_command). Steam titles don't go through
/// our spawn (`steam://rungameid` hands off to the running client), so per-game overrides
/// for them belong in Steam's own Launch Options. Threat model: a hand-edited config can
/// already put arbitrary argv in a custom launcher's `exec`, so env/args add no capability
/// it didn't have; browser (BROWSER-token) tiles still pass the same URL-only argv guard,
/// override args included.
#[derive(Clone, Serialize, Deserialize, Default)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct LaunchOverride {
    /// Extra environment for the spawned process (e.g. MANGOHUD=1, WINEESYNC=1).
    pub env: std::collections::BTreeMap<String, String>,
    /// Extra argv appended after the tile's own exec args.
    pub args: Vec<String>,
}

impl Config {
    /// Defend against what a hand-edited file can hold: values out of range, and entries that are
    /// there twice. The dashboard's lists need every tile once and stop drawing otherwise.
    fn normalize(&mut self) {
        self.settings.normalize();
        self.appearance.normalize();
        self.media_server.normalize();
        self.screensaver.normalize();
        self.remote.normalize();
        for ov in self.launch_overrides.values_mut() {
            ov.normalize();
        }
        self.input.normalize();
        apps::normalize(&mut self.apps);
        for list in [&mut self.favorites, &mut self.recent_apps] {
            let mut seen = std::collections::HashSet::new();
            list.retain(|id| seen.insert(id.clone()));
        }
    }

    /// The `[launch_overrides]` entry for a tile. `id` may be a per-launch key
    /// (`<tile id>#<seq>`, src/lib/launchId.ts).
    pub fn launch_override(&self, id: &str) -> Option<&LaunchOverride> {
        self.launch_overrides.get(id.split('#').next().unwrap_or(id))
    }
}

impl LaunchOverride {
    /// Drop entries `Command::env` can't represent (empty key, '=' or NUL in the key,
    /// NUL in the value) instead of failing the whole launch at spawn time.
    fn normalize(&mut self) {
        self.env.retain(|k, v| !k.is_empty() && !k.contains(['=', '\0']) && !v.contains('\0'));
        self.args.retain(|a| !a.contains('\0'));
    }
}

/// `[input]` — controller/hotkey tuning (parking-lot item, NOTES-DEEPDIVE-ROADMAP.md #6).
/// Read once at startup by the gamepad and hotkey threads — changes need a relaunch (both
/// threads park in blocking waits; re-reading per event would be config I/O at 125 Hz).
#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct InputConfig {
    /// Guide-button long-hold threshold in ms: hold this long to open the task overview
    /// (short press switches Home / last app). Clamped 200–5000 to distinguish taps.
    pub guide_hold_ms: u64,
    /// Grab Ctrl+Alt+Home/Insert/End inside the gamescope session (keyboard escape hatch —
    /// hotkey.rs). False = no global grabs, for users whose media keyboard needs the chord.
    pub session_hotkeys: bool,
}

impl Default for InputConfig {
    fn default() -> Self {
        Self { guide_hold_ms: 800, session_hotkeys: true }
    }
}

impl InputConfig {
    fn normalize(&mut self) {
        self.guide_hold_ms = self.guide_hold_ms.clamp(200, 5000);
    }
}

/// Current config.toml schema version. Bump when a field is removed/renamed/reshaped (added
/// fields don't need it — `#[serde(default)]` migrates those), and branch on the file's
/// `config_version` in `load_or_create` to migrate old shapes. No migrations exist yet;
/// this field is the hook so version-1 files are identifiable when the first one lands.
pub const CONFIG_VERSION: u32 = 1;

#[derive(Clone, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
#[serde(default)]
pub struct Config {
    /// Schema version of this file (see `CONFIG_VERSION`). First field: TOML needs plain
    /// values emitted before tables. Absent in pre-versioning files — those deserialize to
    /// the current version, correct while every shape change so far has been additive.
    pub config_version: u32,
    pub settings: Settings,
    /// `[appearance]` — library layout (and, later, theme). Additive with defaults.
    #[serde(default)]
    pub appearance: Appearance,
    /// `[launch_overrides]` — per-tile env/args tuning, keyed by tile id. Absent from the
    /// generated default config (empty map serializes to nothing) — purely opt-in.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub launch_overrides: std::collections::BTreeMap<String, LaunchOverride>,
    /// `[input]` — guide-button hold threshold + session hotkey toggle.
    #[serde(default)]
    pub input: InputConfig,
    /// `[media_server]` — Jellyfin browse/play integration (media_server.rs). Empty =
    /// unconfigured; the jellyfin-mpv-shim pairing is adopted as a fallback at runtime.
    #[serde(default)]
    pub media_server: crate::media_server::MediaServerConfig,
    /// `[screensaver]` — OLED burn-in protection timings (gamepad.rs idle events +
    /// frontend overlay).
    #[serde(default)]
    pub screensaver: ScreensaverConfig,
    /// `[display]` — VRR policy (power_save.rs).
    #[serde(default)]
    pub display: DisplayConfig,
    /// `[remote]` — phone-as-remote LAN HTTP server (remote.rs). Off by default; the
    /// token is generated on first enable and masked over IPC like media_server.token.
    #[serde(default)]
    pub remote: crate::remote::RemoteConfig,
    pub apps: Vec<apps::App>,
    /// Favorited tile ids (shown on the Home category).
    pub favorites: Vec<String>,
    /// Recently-launched app ids, most-recent-first (Home "recent apps").
    #[serde(default)]
    pub recent_apps: Vec<String>,
    /// Echoed back so the UI can show the user where to edit. Sent over IPC (non-empty)
    /// but never written into the TOML file (empty when serializing the on-disk default).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub config_path: String,
    /// Set when config.toml exists but couldn't be parsed/read, so the UI can warn the user
    /// ("syntax error — using defaults") instead of silently reverting. Never written to disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional = nullable))] // absent over IPC when None
    pub config_error: Option<String>,
    /// Whether a parental PIN is set. IPC-only (set by `get_config`, never written to disk):
    /// the webview needs presence, not the hash — `settings.pin_hash` is masked over IPC
    /// like `media_server.token`, since a 4–6 digit PIN is offline-crackable from its hash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional = nullable))] // absent over IPC unless get_config sets it
    pub has_pin: Option<bool>,
    /// Whether a SteamGridDB API key is set. IPC-only, like `has_pin`: the key itself is
    /// masked over IPC (only the backend calls SteamGridDB), and `save_settings` keeps the
    /// stored key when the webview sends its masked copy back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional = nullable))]
    pub has_steamgriddb_key: Option<bool>,
}

/// Manual impl (not derived): the container-level `#[serde(default)]` fills missing fields
/// from this, and `config_version` must default to the CURRENT version, not the derive's 0.
impl Default for Config {
    fn default() -> Self {
        Self {
            config_version: CONFIG_VERSION,
            settings: Settings::default(),
            appearance: Default::default(),
            media_server: Default::default(),
            screensaver: Default::default(),
            display: Default::default(),
            remote: Default::default(),
            launch_overrides: Default::default(),
            input: Default::default(),
            apps: Vec::new(),
            favorites: Vec::new(),
            recent_apps: Vec::new(),
            config_path: String::new(),
            config_error: None,
            has_pin: None,
            has_steamgriddb_key: None,
        }
    }
}

/// The XDG config base: $XDG_CONFIG_HOME (when absolute), else ~/.config. Shared with
/// callers that peek at OTHER apps' config (e.g. jellyfin-mpv-shim's server address).
pub fn config_base() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
}

fn config_path() -> Option<PathBuf> {
    Some(config_base()?.join("omnideck/config.toml"))
}

fn defaults() -> Config {
    Config {
        config_version: CONFIG_VERSION,
        settings: Settings {
            onboarded: false, // a fresh install runs the onboarding wizard
            ..Default::default()
        },
        appearance: Default::default(),
        media_server: Default::default(),
        screensaver: Default::default(),
        display: Default::default(),
        remote: Default::default(),
        launch_overrides: Default::default(),
        input: Default::default(),
        apps: apps::list(),
        favorites: Vec::new(),
        recent_apps: Vec::new(),
        config_path: String::new(),
        config_error: None,
        has_pin: None,
        has_steamgriddb_key: None,
    }
}

/// Defaults for when an existing config.toml can't be parsed/read: same as `defaults()`, but the
/// user clearly already had a config, so keep them out of the onboarding wizard and flag the error.
fn error_defaults(msg: String) -> Config {
    let mut c = defaults();
    c.settings.onboarded = true;
    c.config_error = Some(msg);
    c
}

pub fn load_or_create() -> Config {
    match config_path() {
        Some(p) => load_from(&p).0,
        None => defaults(),
    }
}

/// "TOML parse error at line N, column M", and why. Never the error's own text: it quotes the
/// line, which can be the one with a token, and the log is what goes into a bug report.
fn parse_problem(e: &toml::de::Error) -> String {
    let text = e.to_string();
    let mut why = e.message().replace('\n', ", ");
    // "invalid type: integer `987654`, expected a string": the value can be the token as well.
    if let (true, Some(from), Some(to)) = (why.starts_with("invalid "), why.find(['`', '"']), why.rfind(", expected ")) {
        if from < to { why.replace_range(from..to, "(not shown)"); }
    }
    format!("{}: {why}", text.lines().next().unwrap_or("parse error"))
}

/// The config in `path` and the text it was read from (empty if it could not be read).
fn load_from(path: &Path) -> (Config, String) {
    let path_str = path.to_string_lossy().into_owned();

    // A link whose target is missing (a dotfiles folder that is not mounted yet) is not a first
    // run: the defaults would replace the link, and the real file would never be read again.
    if fs::symlink_metadata(path).is_ok() {
        let read = fs::read_to_string(path);
        let mut cfg = match &read {
            Ok(text) => match toml::from_str::<Config>(text) {
                Ok(c) => c,
                Err(e) => {
                    // Don't clobber the user's file; report the error so the UI can warn instead
                    // of looking like it ignored their edit.
                    let problem = parse_problem(&e);
                    tracing::warn!("config.toml: {problem} — using defaults");
                    error_defaults(format!("config.toml: {problem} — using defaults until fixed"))
                }
            },
            Err(e) => {
                tracing::warn!("could not read config.toml: {e} — using defaults");
                error_defaults(format!("Couldn't read config.toml ({e}) — using defaults"))
            }
        };
        cfg.normalize();
        cfg.config_path = path_str;
        return (cfg, read.unwrap_or_default());
    }

    // First run: write a default config the user can edit (atomically — a crash mid-write
    // must not leave a truncated TOML the load path then refuses to overwrite).
    let mut cfg = defaults();
    let text = toml::to_string_pretty(&cfg).unwrap_or_default();
    if !text.is_empty() {
        let _ = write_atomic_with(path, text.as_bytes(), WriteMode::Private);
    }
    cfg.config_path = path_str;
    (cfg, text)
}

/// Serializes the whole load→mutate→write sequence. Settings, favorites, apps, and recents
/// are separate IPC calls that each read and replace the file; without this, two
/// concurrent saves could both read the same old state and the later completion would drop
/// the other's change. Also covers the first-run/default write path via `mutate_and_save`.
static SAVE_LOCK: Mutex<()> = Mutex::new(());
/// Per-process counter so concurrent atomic writes get distinct temp names.
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// How the final file's permission bits are chosen, and whether a symlinked destination is
/// followed. The two axes travel together because they are the same question — "is this a
/// user-owned cache file, or a secret-bearing file named over IPC?".
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum WriteMode {
    /// Follow a symlinked destination (dotfiles-managed configs are commonly a link into a
    /// git checkout) and keep whatever mode the destination already had.
    Preserve,
    /// Owner-only, always: whatever mode the destination had, group/other bits are stripped
    /// before the swap. `config.toml` holds the media-server token, the phone-remote token
    /// and the SteamGridDB key, so a config that predates the 0600 default is TIGHTENED on
    /// the next save rather than preserved at 0644. Still follows symlinks — see `Sealed`
    /// for the IPC-facing policy.
    Private,
    /// `Private`, and the destination is NOT followed: the rename replaces a symlink at
    /// `path` instead of writing through it. This is the backup-IPC policy — the caller
    /// chose the path, so a pre-planted link must not redirect the write past the gate
    /// in `commands::valid_backup_path`.
    Sealed,
}

impl WriteMode {
    fn follows_symlinks(self) -> bool {
        self != WriteMode::Sealed
    }
    /// Final mode for a destination that already exists with `existing` bits.
    fn resolve(self, existing: u32) -> u32 {
        match self {
            WriteMode::Preserve => existing,
            // Keep the owner's own choice (0400 stays 0400) but never leave a secret
            // readable by group/other.
            WriteMode::Private | WriteMode::Sealed => existing & !0o077,
        }
    }
}

/// Create the staging file for an atomic write, owner-only **from the instant it exists**.
///
/// This is the whole fix for "credentials are briefly world-readable": the mode is an argument
/// to `open(2)`, not a later `chmod`, so there is no window at all — where create → write →
/// fsync → chmod left `config.toml`'s tokens at umask 0644 for the entire write, and a chmod
/// afterwards cannot revoke a descriptor another local user opened during it. `create_new`
/// (`O_EXCL`) is the other half: the temp name is predictable, so we must fail rather than
/// adopt a file someone else planted there.
///
/// Note the mode survives any sane umask — umask only ever clears bits, and 0600 has none a
/// normal one would clear — so callers get 0600 or an error, never something wider.
fn create_temp_private(tmp: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(tmp)
}

/// Write `bytes` to `path` atomically with the default `Preserve` policy — see
/// [`write_atomic_with`]. Used for the cache/profile files that hold nothing secret.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    write_atomic_with(path, bytes, WriteMode::Preserve)
}

/// Write `bytes` to `path` atomically: fully write a unique temp sibling, fsync it, then
/// rename over the destination (rename is atomic within a filesystem). A crash, power loss,
/// I/O error, or full disk during the write leaves the PREVIOUS file intact rather than a
/// half-written one — which matters here because the load path deliberately refuses to
/// overwrite an unparseable config, so one truncated write would otherwise wedge all future
/// saves until the user repaired the file by hand.
///
/// Rename-replace has two sharp edges the plain `fs::write` it replaced didn't, both handled
/// here: a symlinked destination is resolved first unless `mode` is `Sealed` (writing through
/// to the TARGET, since renaming over the link would sever a dotfiles-managed config), and
/// the destination's permissions carry across the swap instead of coming back at the process
/// umask.
///
/// The temp file is created with `O_EXCL` at 0600 **before any byte is written**, so a
/// secret-bearing file is never briefly world-readable on disk. The earlier
/// create → write → fsync → chmod order left `config.toml`'s tokens at umask 0644 for the
/// whole write under a normal umask, and a later chmod cannot revoke a descriptor another
/// local user already opened in that window.
pub(crate) fn write_atomic_with(path: &Path, bytes: &[u8], mode: WriteMode) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let dest = if mode.follows_symlinks() {
        fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    } else {
        path.to_path_buf()
    };
    let parent = dest
        .parent()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "path has no parent"))?;
    fs::create_dir_all(parent)?;
    let stem = dest.file_name().and_then(|n| n.to_str()).unwrap_or("config");
    let tmp = parent.join(format!(
        ".{stem}.tmp-{}-{}",
        std::process::id(),
        TMP_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    // Scope the file so it's closed before the rename.
    let write = (|| {
        let mut f = create_temp_private(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all() // contents durable before we swap it in
    })();
    if let Err(e) = write {
        let _ = fs::remove_file(&tmp); // don't leave the partial temp behind
        return Err(e);
    }

    // The temp is already 0600; this only widens it back to a mode the destination chose
    // (Preserve), or narrows it further (an owner-only 0400). `symlink_metadata` — a symlink
    // has no meaningful mode of its own, and under Sealed we are replacing the link itself.
    let want = fs::symlink_metadata(&dest)
        .ok()
        .filter(|m| m.file_type().is_file())
        .map(|m| mode.resolve(m.permissions().mode() & 0o7777));
    if let Some(want) = want {
        if let Err(e) = fs::set_permissions(&tmp, fs::Permissions::from_mode(want)) {
            // Failing OPEN would leave a secret at a mode the caller did not ask for, so this
            // is not a `let _ =`. Widening back to a cache file's 0644 is not worth failing a
            // save over, but a Private/Sealed write must not silently land wrong.
            if mode == WriteMode::Preserve {
                tracing::warn!("write_atomic: could not restore mode on {}: {e}", dest.display());
            } else {
                let _ = fs::remove_file(&tmp);
                return Err(e);
            }
        }
    }
    fs::rename(&tmp, &dest)?;
    // Best-effort: fsync the directory so the rename itself survives power loss.
    if let Ok(dir) = fs::File::open(parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}

/// Shared save path: read the file as it is NOW, apply `mutate`, and write only what that
/// changed into the file's own text (config_edit.rs). Hand edits made since we started, comments,
/// unknown keys and values `normalize` rejected all stay. For that to hold, `mutate` must make
/// one change ("star this tile") and never bring in a copy of a section someone read earlier.
///
/// Refuses to write while the file is in the parse/read-error state — otherwise any save (recent
/// apps fire automatically on every launch) would replace the user's config with the in-memory
/// defaults, exactly the clobber the load path promises not to do. Returns the new config.
fn mutate_and_save(mutate: impl FnOnce(&mut Config) -> Result<(), String>) -> Result<Config, String> {
    let cfg = save_to(&config_path().ok_or("no config path")?, mutate)?;
    // The media-server resolution caches the config it saw; drop it so a `[media_server]`
    // edited into config.toml (or a future in-app editor) takes effect on the next probe
    // instead of requiring a restart. Cheap: re-resolution is lazy, on the next server() call.
    crate::media_server::invalidate();
    Ok(cfg)
}

fn save_to(
    path: &Path,
    mutate: impl FnOnce(&mut Config) -> Result<(), String>,
) -> Result<Config, String> {
    // Hold the lock across the whole read-modify-write so concurrent saves serialize instead
    // of clobbering each other. Poison-tolerant: a panic in another saver must not wedge saves.
    let _guard = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (before, text) = load_from(path);
    if let Some(err) = &before.config_error {
        return Err(format!("not saving over a broken config.toml — {err}"));
    }
    let mut after = before.clone();
    mutate(&mut after)?;
    let text = crate::config_edit::apply(&text, &before, &after)?;
    // Private: every save tightens a pre-0600 config.toml back to owner-only.
    write_atomic_with(path, text.as_bytes(), WriteMode::Private).map_err(|e| e.to_string())?;
    Ok(after)
}

/// Settings the page may not change, whatever it sends:
/// - `pin_hash` is only written by `save_pin_hash` (via the `set_pin` command, which
///   verifies the current PIN first);
/// - `locked_categories` is only written by `save_locked_categories` (via the
///   `set_locked_categories` command, PIN-verified when a PIN is set) — otherwise a plain
///   settings save could empty the locked list and unlock everything without the PIN;
/// - `steamgriddb_key` is set by hand; the page only ever holds a masked copy.
const NOT_FROM_THE_PAGE: [&str; 3] = ["pin_hash", "locked_categories", "steamgriddb_key"];

/// Persist the settings in `patch`, and no others.
pub fn save_settings(patch: serde_json::Map<String, serde_json::Value>) -> Result<(), String> {
    mutate_and_save(|cfg| patch_settings(cfg, patch)).map(drop)
}

fn patch_settings(
    cfg: &mut Config,
    patch: serde_json::Map<String, serde_json::Value>,
) -> Result<(), String> {
    let mut all = toml::Table::try_from(&cfg.settings).map_err(|e| e.to_string())?;
    for (key, value) in patch {
        if NOT_FROM_THE_PAGE.contains(&key.as_str()) {
            continue;
        }
        let slot = all.get_mut(&key).ok_or(format!("no setting is called {key}"))?;
        *slot = toml::Value::try_from(value).map_err(|e| format!("{key}: {e}"))?;
    }
    cfg.settings = all.try_into().map_err(|e| format!("settings: {e}"))?;
    cfg.settings.normalize();
    Ok(())
}

/// Persist new appearance options (library layout), preserving everything else.
pub fn save_appearance(appearance: Appearance) -> Result<(), String> {
    mutate_and_save(|cfg| {
        cfg.appearance = appearance;
        cfg.appearance.normalize();
        Ok(())
    })
    .map(drop)
}

/// Persist a new PIN hash (empty = lock removed). Only pin.rs::set_pin calls this,
/// after verifying the current PIN.
pub fn save_pin_hash(pin_hash: String) -> Result<(), String> {
    mutate_and_save(|cfg| {
        cfg.settings.pin_hash = pin_hash;
        Ok(())
    })
    .map(drop)
}

/// Persist the PIN-locked category ids. Only pin.rs::set_locked_categories calls this,
/// after verifying the PIN (when one is set).
pub fn save_locked_categories(locked_categories: Vec<String>) -> Result<(), String> {
    mutate_and_save(|cfg| {
        cfg.settings.locked_categories = locked_categories;
        Ok(())
    })
    .map(drop)
}

/// Add a tile and return the list as it now is in the file. The page chose the id from the list
/// it has, so it can meet a tile added by hand since: the same command is the same tile, and
/// anything else gets an id of its own.
pub fn add_app(app: apps::App) -> Result<Vec<apps::App>, String> {
    mutate_and_save(|cfg| {
        push_app(&mut cfg.apps, app);
        Ok(())
    })
    .map(|cfg| cfg.apps)
}

fn push_app(list: &mut Vec<apps::App>, mut app: apps::App) {
    let base = app.id.clone();
    let mut n = 2;
    while let Some(same) = list.iter().find(|a| a.id == app.id) {
        if same.exec == app.exec {
            return;
        }
        app.id = format!("{base}-{n}");
        n += 1;
    }
    list.push(app);
}

/// Remove a tile and return the list as it now is in the file.
pub fn remove_app(id: &str) -> Result<Vec<apps::App>, String> {
    mutate_and_save(|cfg| {
        cfg.apps.retain(|a| a.id != id);
        Ok(())
    })
    .map(|cfg| cfg.apps)
}

/// Set a web tile's streaming enhancement and return the list as it now is in the file.
pub fn set_enhancement(id: &str, mode: crate::enhance::Enhancement) -> Result<Vec<apps::App>, String> {
    mutate_and_save(|cfg| {
        if let Some(app) = cfg.apps.iter_mut().find(|a| a.id == id) {
            app.enhancement = Some(mode);
        }
        Ok(())
    })
    .map(|cfg| cfg.apps)
}

/// Star or unstar one tile (the Home ⭐ toggle).
pub fn set_favorite(id: String, on: bool) -> Result<(), String> {
    mutate_and_save(|cfg| {
        cfg.favorites.retain(|f| on || *f != id);
        if on && !cfg.favorites.contains(&id) {
            cfg.favorites.push(id);
        }
        Ok(())
    })
    .map(drop)
}

/// Put an app at the front of the recently launched ones (Home "recent apps").
pub fn add_recent_app(id: String) -> Result<(), String> {
    const KEEP: usize = 20;
    mutate_and_save(|cfg| {
        cfg.recent_apps.retain(|r| *r != id);
        cfg.recent_apps.insert(0, id);
        cfg.recent_apps.truncate(KEEP);
        Ok(())
    })
    .map(drop)
}

/// Persist a change to the `[remote]` table (phone-remote enable/token — remote.rs).
pub fn update_remote(f: impl FnOnce(&mut crate::remote::RemoteConfig)) -> Result<(), String> {
    mutate_and_save(|cfg| {
        f(&mut cfg.remote);
        Ok(())
    })
    .map(drop)
}

// ---- Backup / restore (roadmap #5) ----
//
// config.toml accumulates curated state (custom launchers, favorites, recents, media-server
// pairing). Backup is a sanitized TOML snapshot the user can carry between machines; restore
// funnels the file through the same `normalize()` gates as a hand-edited config, so a crafted
// backup can't inject anything a hand-edit couldn't.

/// Prepare an in-memory config for writing to a backup file: strip the IPC-only fields and,
/// unless the user opts in, blank the credential-shaped fields (the threat model is "the user
/// emails themselves the zip" — see NOTES-DEEPDIVE-ROADMAP.md #5).
fn sanitize_for_backup(mut cfg: Config, include_credentials: bool) -> Config {
    cfg.config_path = String::new();
    cfg.config_error = None;
    if !include_credentials {
        cfg.media_server.token = String::new();
        cfg.settings.steamgriddb_key = String::new();
        cfg.remote.token = String::new();
        // Only a hash, but of a few digits: whoever has the file can try them all.
        cfg.settings.pin_hash = String::new();
    }
    cfg
}

/// A backup without credentials (the default) leaves them empty: keep those of this machine. The
/// PIN too, or restoring such a backup would remove it.
fn keep_credentials(cfg: &mut Config, current: Config) {
    let keep = |new: &mut String, now: String| if new.is_empty() { *new = now };
    keep(&mut cfg.media_server.token, current.media_server.token);
    keep(&mut cfg.settings.steamgriddb_key, current.settings.steamgriddb_key);
    keep(&mut cfg.remote.token, current.remote.token);
    keep(&mut cfg.settings.pin_hash, current.settings.pin_hash);
}

/// The credentials in the text of a config.toml that does not parse: OmniDeck writes each on a line of
/// its own.
fn credentials_in(text: &str) -> Config {
    let (mut cfg, mut section) = (Config::default(), "");
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') { section = line.split('#').next().unwrap_or(line).trim_end(); }
        let Ok(line) = line.parse::<toml::Table>() else { continue };
        for (key, value) in line.iter().filter_map(|(k, v)| Some((k.as_str(), v.as_str()?))) {
            let to = match (section, key) {
                ("[settings]", "steamgriddb_key") => &mut cfg.settings.steamgriddb_key,
                ("[settings]", "pin_hash") => &mut cfg.settings.pin_hash,
                ("[media_server]", "token") => &mut cfg.media_server.token,
                ("[remote]", "token") => &mut cfg.remote.token,
                _ => continue,
            };
            *to = value.to_string();
        }
    }
    cfg
}

/// Read `src` as UTF-8 **without following a final symlink** (`O_NOFOLLOW`), and only if it
/// is a regular file. This is the read half of the backup-IPC symlink policy: the pathname
/// gate in `commands::valid_backup_path` can only judge the spelling of a path, so a visible
/// `backup.toml` symlink pointing at a hidden non-TOML file used to sail through it and be
/// read anyway — turning restore's parse error into a content oracle for arbitrary files.
/// Enforcing at `open(2)` also removes the check-then-open race: there is no window in which
/// the path could be swapped for a link, because the kernel refuses the link itself.
fn read_no_follow(src: &Path) -> std::io::Result<String> {
    use std::io::Read as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut f = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(src)
        .map_err(|e| {
            // ELOOP is what O_NOFOLLOW reports for "the final component is a symlink"; say
            // so, rather than leaking the kernel's "too many levels of symbolic links".
            if e.raw_os_error() == Some(libc::ELOOP) {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "backup path is a symlink — point it at the real file",
                )
            } else {
                e
            }
        })?;
    if !f.metadata()?.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "backup path is not a regular file",
        ));
    }
    let mut s = String::new();
    f.read_to_string(&mut s)?;
    Ok(s)
}

/// Parse + sanitize backup text. Every field goes through the same `normalize()` pass as a
/// hand-edited config.toml, so restore is exactly as safe as editing the file by hand.
fn parse_backup(text: &str) -> Result<Config, String> {
    let mut cfg: Config =
        toml::from_str(text).map_err(|e| format!("not a valid OmniDeck backup: {}", parse_problem(&e)))?;
    cfg.normalize();
    cfg.config_path = String::new();
    cfg.config_error = None;
    Ok(cfg)
}

/// Write a backup of the current config.toml to `dest`. Refuses while the on-disk config is in
/// the parse-error state (the in-memory defaults are NOT the user's config — backing them up
/// would launder the broken state into a "good" backup). Returns the path written.
pub fn backup_to(dest: &std::path::Path, include_credentials: bool) -> Result<String, String> {
    if !dest.is_absolute() {
        return Err("backup destination must be an absolute path".into());
    }
    let mut cfg = load_or_create();
    if let Some(err) = cfg.config_error.take() {
        return Err(format!("not backing up a broken config.toml — {err}"));
    }
    let cfg = sanitize_for_backup(cfg, include_credentials);
    let text = toml::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
    // Sealed: creates the parent dir, never leaves a truncated backup, writes owner-only
    // (an `include_credentials` backup is a plaintext token file), and — the part the path
    // gate cannot do on its own — replaces a symlink at `dest` instead of writing THROUGH
    // it. `commands::valid_backup_path` rejects the link case up front with a better
    // message; this is the enforcement that survives a link planted after that check.
    write_atomic_with(dest, text.as_bytes(), WriteMode::Sealed).map_err(|e| e.to_string())?;
    Ok(dest.to_string_lossy().into_owned())
}

/// Replace config.toml with the (sanitized) contents of a backup file, then return the freshly
/// loaded config so the UI can re-render. Unlike `mutate_and_save` this intentionally works
/// while the current config is broken — restoring a backup is exactly how the user fixes that.
/// Credential fields left empty in the backup (the default) keep their current on-disk values,
/// so a sanitized backup never wipes a working pairing.
pub fn restore_from(src: &std::path::Path) -> Result<Config, String> {
    let text = read_no_follow(src).map_err(|e| format!("couldn't read backup: {e}"))?;
    let mut cfg = parse_backup(&text)?;

    // Serialize with every other config write: an auto-save (recents fire on launch) racing
    // the restore must not interleave with it. Poison-tolerant like mutate_and_save.
    let _guard = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());

    // Keep current credentials when the backup carries none (sanitized backups blank them).
    let path = config_path().ok_or("no config path")?;
    let (current, text) = load_from(&path);
    keep_credentials(&mut cfg, if current.config_error.is_none() { current } else { credentials_in(&text) });

    let out = toml::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
    // Atomic replace: a crash mid-restore must not leave a truncated config.toml that the
    // load path then refuses to overwrite (the exact clobber-protection deadlock). Private,
    // because the merge above can fold the live tokens back in.
    write_atomic_with(&path, out.as_bytes(), WriteMode::Private).map_err(|e| e.to_string())?;
    // A restored backup can change [media_server] — drop the cached resolution like
    // mutate_and_save does, so the new pairing takes effect without a restart.
    crate::media_server::invalidate();
    Ok(load_or_create())
}

pub fn report(cfg: &Config) -> String {
    let mut s = String::from("OmniDeck config\n");
    s.push_str(&format!("  path:    {}\n", cfg.config_path));
    s.push_str(&format!("  columns: {}\n", cfg.settings.grid_columns));
    s.push_str(&format!("  sort:    {}\n", cfg.settings.sort));
    s.push_str(&format!("  runtimes:{}\n", cfg.settings.show_runtimes));
    s.push_str(&format!("  apps:    {}\n", cfg.apps.len()));
    for a in &cfg.apps {
        s.push_str(&format!("    - {} {}  ({})\n", a.icon, a.name, a.exec.join(" ")));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::{create_temp_private, defaults, load_from, patch_settings, push_app, save_to, parse_backup, read_no_follow, sanitize_for_backup, write_atomic, write_atomic_with, Appearance, Config, InputConfig, LaunchOverride, ScreensaverConfig, Settings, WriteMode, CONFIG_VERSION, SEARCH_ENGINES, THEME_IDS};
    use std::os::unix::fs::PermissionsExt as _;

    /// A fresh scratch directory per test — cargo runs these in parallel THREADS, so a name
    /// keyed only on the pid would have them clobbering each other.
    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("omnideck-cfgtest-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn mode_of(p: &std::path::Path) -> u32 {
        std::fs::metadata(p).unwrap().permissions().mode() & 0o7777
    }

    fn patch(json: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
        json.as_object().unwrap().clone()
    }

    /// A hand-kept file: comments everywhere, a key we do not know, and values we refuse.
    const HAND_MADE: &str = r##"# my couch box
config_version = 1
favorites = [
    "steam:413150", # Stardew Valley
    # the kids' ones
    "steam:1245620",
]
future_key = "from a newer build"

[settings]
grid_columns = 9     # fits the TCL
theme = "omnidrak"   # typo, still to be found
accent = "#b14cff"

[media_server]
url = "jelly.lan:8096"
mpv_args = ["-fs", "--mute=yes"]

# --- streaming ---

[[apps]]
id = "netflix"
name = "Netflix"
icon = "N"
exec = ["brave", "--app=https://netflix.com"] # not the default browser
accent = "#e50914"
"##;

    /// LC-3: what one app launch did to that file was remove every comment, `future_key`,
    /// `omnidrak`, the url and `-fs`.
    #[test]
    fn a_save_changes_its_own_keys_and_nothing_else() {
        let dir = scratch("save-keeps");
        let path = dir.join("config.toml");
        std::fs::write(&path, HAND_MADE).unwrap();
        save_to(&path, |c| {
            c.recent_apps.insert(0, "netflix".into());
            Ok(())
        })
        .unwrap();
        let first = std::fs::read_to_string(&path).unwrap();
        assert_eq!(first.replace("recent_apps = [\"netflix\"]\n", ""), HAND_MADE);
        assert_ne!(first, HAND_MADE);

        save_to(&path, |c| patch_settings(c, patch(serde_json::json!({ "grid_columns": 7 })))).unwrap();
        let second = std::fs::read_to_string(&path).unwrap();
        assert_eq!(second, first.replace("grid_columns = 9 ", "grid_columns = 7 "));
        assert_eq!(mode_of(&path), 0o600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_typo_on_the_token_line_keeps_the_token_out_of_the_log() {
        for line in ["\"0123abcdSECRET", "0123abcdSECRET", "SECRET", "'SECRET\"", "\"SECRET\" x"] {
            let text = format!("[media_server]\ntoken = {line}\n");
            let problem = super::parse_problem(&toml::from_str::<Config>(&text).err().expect(line));
            assert!(problem.contains("line 2") && !problem.contains("SECRET"), "{problem}");
        }
        // A value of the wrong kind is quoted by the error itself.
        for line in ["token = 7654321", "token = 7654321.5", "display_fps = \"7654321\"", "display_fps = \"a, expected 7654321\""] {
            let text = format!("[media_server]\n{line}\n");
            let problem = super::parse_problem(&toml::from_str::<Config>(&text).err().expect(line));
            assert!(problem.contains("line 2") && problem.contains("expected") && !problem.contains("7654321"), "{problem}");
        }
    }

    #[test]
    fn entries_that_are_there_twice_are_told_apart_or_dropped() {
        let mut cfg: Config = toml::from_str(
            r#"
favorites = ["one", "steam:1", "one"]
recent_apps = ["two", "two", "one"]
[[apps]]
id = "one"
name = "First"
exec = ["a"]
category = "Games "
[[apps]]
id = "one"
name = "Second"
exec = ["b"]
"#,
        )
        .unwrap();
        cfg.normalize();
        assert_eq!((cfg.favorites, cfg.recent_apps), (vec!["one".into(), "steam:1".into()], vec!["two".to_string(), "one".into()]));
        assert_eq!(cfg.apps.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["one", "one-2"]);
        assert_eq!(cfg.apps[0].category, "games");
    }

    /// The folder a linked config lives in is not mounted yet when the session starts.
    #[test]
    fn a_link_to_a_missing_config_is_reported_and_kept() {
        let dir = scratch("dangling-link");
        let (path, real) = (dir.join("config.toml"), dir.join("dotfiles.toml"));
        std::os::unix::fs::symlink(&real, &path).unwrap();
        let cfg = load_from(&path).0;
        assert!(cfg.config_error.is_some() && cfg.settings.onboarded, "no first-run wizard");
        assert!(!real.exists() && std::fs::symlink_metadata(&path).unwrap().file_type().is_symlink());

        std::fs::write(&real, HAND_MADE).unwrap();
        assert!(load_from(&path).0.config_error.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// LC-1 and LC-2: the page read the config at start (here: it was broken, so it holds the
    /// defaults), the file was edited since, and then something is starred, added and set.
    #[test]
    fn a_save_does_not_undo_what_was_edited_by_hand_since_the_page_read_it() {
        let dir = scratch("save-stale-page");
        let path = dir.join("config.toml");
        std::fs::write(&path, "[settings\ngrid_columns = 9").unwrap();
        let page = load_from(&path).0;
        assert!(page.config_error.is_some());
        let refused = save_to(&path, |c| patch_settings(c, patch(serde_json::json!({ "sort": "recent" }))));
        assert!(refused.err().unwrap().contains("broken config.toml"));

        std::fs::write(&path, HAND_MADE).unwrap();
        save_to(&path, |c| patch_settings(c, patch(serde_json::json!({ "sort": "recent" })))).unwrap();
        let mut tile = page.apps.first().cloned().unwrap_or(load_from(&path).0.apps.remove(0));
        tile.id = "netflix".into(); // the page does not know that this id is taken
        tile.exec = vec!["other".into()];
        save_to(&path, |c| {
            c.favorites.push("steam:1".into());
            push_app(&mut c.apps, tile.clone());
            push_app(&mut c.apps, tile.clone()); // pressed twice
            Ok(())
        })
        .unwrap();

        let now = load_from(&path).0;
        assert_eq!((now.settings.grid_columns, now.settings.sort.as_str()), (9, "recent"));
        assert_eq!(now.settings.accent, "#b14cff");
        assert_eq!(now.favorites, ["steam:413150", "steam:1245620", "steam:1"]);
        assert_eq!(now.apps.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["netflix", "netflix-2"]);
        assert_eq!(now.apps[0].exec[0], "brave");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_settings_patch_is_checked_and_cannot_reach_the_guarded_keys() {
        let mut c = Config::default();
        c.settings.pin_hash = "hash".into();
        c.settings.locked_categories = vec!["games".into()];
        c.settings.steamgriddb_key = "key".into();
        let all = serde_json::json!({
            "pin_hash": "", "locked_categories": [], "steamgriddb_key": "",
            "ui_scale_custom": 2, "bg_blur": 99.5, "sound": false
        });
        patch_settings(&mut c, patch(all)).unwrap();
        assert_eq!((c.settings.pin_hash.as_str(), c.settings.steamgriddb_key.as_str()), ("hash", "key"));
        assert_eq!(c.settings.locked_categories, ["games"]);
        assert_eq!((c.settings.ui_scale_custom, c.settings.bg_blur, c.settings.sound), (2.0, 24.0, false));
        assert!(patch_settings(&mut c, patch(serde_json::json!({ "sound": "loud" }))).is_err());
        assert!(patch_settings(&mut c, patch(serde_json::json!({ "colour": "x" }))).is_err());
    }

    #[test]
    fn appearance_normalize_resets_unknown_layout() {
        let mut a = Appearance { layout: "mosaic".into() };
        a.normalize();
        assert_eq!(a.layout, "rail");
        for ok in ["rail", "grid", "grid-compact", "list"] {
            let mut a = Appearance { layout: ok.into() };
            a.normalize();
            assert_eq!(a.layout, ok);
        }
    }

    #[test]
    fn write_atomic_creates_overwrites_and_leaves_no_temp() {
        let dir = std::env::temp_dir().join(format!("omnideck-cfgtest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("config.toml");

        // Fresh write (dir doesn't exist yet — write_atomic must create it).
        write_atomic(&path, b"first").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"first");

        // Overwrite with different-length content: no truncation artifacts, full replace.
        write_atomic(&path, b"second-and-longer").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second-and-longer");

        // The temp sibling was renamed away, not left behind — only config.toml remains.
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(leftovers, vec!["config.toml".to_string()], "stray temp file left: {leftovers:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Regression (review 2026-09-10, finding 3): the staging file must be owner-only BEFORE
    /// it can hold a byte of the media-server / phone-remote / SteamGridDB secrets. The old
    /// order was `File::create` (0666 & ~umask = 0644 normally) → write → fsync → chmod 0600,
    /// which published the credentials to any local user for the length of the write; a chmod
    /// afterwards cannot revoke a descriptor opened in that window. Asserting on creation is
    /// the deterministic form of that check — there is no window to race, so nothing to time.
    #[test]
    fn temp_staging_file_is_owner_only_at_creation() {
        let dir = scratch("tempmode");
        let tmp = dir.join(".config.toml.tmp-0");

        let f = create_temp_private(&tmp).unwrap();
        assert_eq!(mode_of(&tmp), 0o600, "staging file was readable by group/other");
        drop(f);

        // O_EXCL: the temp name is predictable, so a pre-existing file must be refused rather
        // than adopted (and written into with our secrets).
        assert!(create_temp_private(&tmp).is_err(), "second create_new should fail on O_EXCL");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Regression (finding 3, second half): a config.toml that predates the 0600 default was
    /// left at 0644 forever, because the writer copied the destination's existing mode onto
    /// the replacement. `Private` tightens it on the next save; `Preserve` (cache art, mpv
    /// profiles — nothing secret) still keeps whatever the file had.
    #[test]
    fn private_write_tightens_an_existing_world_readable_file() {
        let dir = scratch("tighten");

        let secret = dir.join("config.toml");
        std::fs::write(&secret, b"token = \"old\"").unwrap();
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_atomic_with(&secret, b"token = \"new\"", WriteMode::Private).unwrap();
        assert_eq!(mode_of(&secret), 0o600, "existing 0644 config was not tightened");
        assert_eq!(std::fs::read(&secret).unwrap(), b"token = \"new\"");

        // An owner-only mode the user chose themselves is narrower, not wider — keep it.
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o400)).unwrap();
        write_atomic_with(&secret, b"token = \"third\"", WriteMode::Private).unwrap();
        assert_eq!(mode_of(&secret), 0o400, "owner's stricter mode was widened");

        let cache = dir.join("art.json");
        std::fs::write(&cache, b"{}").unwrap();
        std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_atomic(&cache, b"{\"a\":1}").unwrap();
        assert_eq!(mode_of(&cache), 0o644, "Preserve must not tighten non-secret files");

        // A brand-new file has no mode to inherit and must land private either way.
        let fresh = dir.join("fresh.toml");
        write_atomic_with(&fresh, b"x = 1", WriteMode::Private).unwrap();
        assert_eq!(mode_of(&fresh), 0o600);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Regression (finding 2, write half): the backup path gate judges a pathname, but the
    /// writer resolved symlinks and wrote THROUGH them — so a visible `backup.toml` link
    /// aimed at a hidden non-TOML file passed the gate and then overwrote the target anyway.
    /// `Sealed` replaces the link; `Preserve` still follows it, because a dotfiles-managed
    /// config.toml is commonly a symlink into a git checkout and must not be severed.
    #[test]
    fn sealed_write_replaces_a_symlink_instead_of_writing_through_it() {
        let dir = scratch("symlink-write");
        let target = dir.join("private-target");
        std::fs::write(&target, b"SECRET").unwrap();

        let link = dir.join("backup.toml");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        write_atomic_with(&link, b"backup = true", WriteMode::Sealed).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"SECRET", "wrote through the symlink");
        assert_eq!(std::fs::read(&link).unwrap(), b"backup = true");
        assert!(!std::fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
        assert_eq!(mode_of(&link), 0o600, "a backup can hold credentials — must be owner-only");

        // The dotfiles case the follow behavior exists for.
        let real = dir.join("real-config.toml");
        std::fs::write(&real, b"old").unwrap();
        let managed = dir.join("linked-config.toml");
        std::os::unix::fs::symlink(&real, &managed).unwrap();
        write_atomic_with(&managed, b"new", WriteMode::Preserve).unwrap();
        assert_eq!(std::fs::read(&real).unwrap(), b"new", "Preserve should write through");
        assert!(std::fs::symlink_metadata(&managed).unwrap().file_type().is_symlink());

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Regression (finding 2, read half): restore read through a symlink, so a `backup.toml`
    /// pointing at `~/.ssh/id_ed25519` turned the TOML parse error into a content oracle for
    /// files the gate was written to keep out of reach. Refused at `open(2)` with O_NOFOLLOW,
    /// which also leaves no check-then-open window to swap a link into.
    #[test]
    fn read_no_follow_refuses_a_symlinked_backup() {
        let dir = scratch("symlink-read");
        let secret = dir.join("id_ed25519");
        std::fs::write(&secret, b"PRIVATE KEY").unwrap();

        let link = dir.join("backup.toml");
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        let err = read_no_follow(&link).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "symlinked backup was read");

        // A real file still reads normally.
        let plain = dir.join("plain.toml");
        std::fs::write(&plain, b"grid_columns = 5").unwrap();
        assert_eq!(read_no_follow(&plain).unwrap(), "grid_columns = 5");

        // A directory is not a backup either.
        assert!(read_no_follow(&dir).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn launch_override_normalize_drops_unspawnable_entries() {
        let mut ov = LaunchOverride::default();
        ov.env.insert("MANGOHUD".into(), "1".into());
        ov.env.insert("".into(), "x".into()); // empty key
        ov.env.insert("A=B".into(), "x".into()); // '=' in key
        ov.env.insert("NULKEY\0".into(), "x".into()); // NUL in key
        ov.env.insert("NULVAL".into(), "x\0y".into()); // NUL in value
        ov.args = vec!["--verbose".into(), "bad\0arg".into()];
        ov.normalize();
        assert_eq!(ov.env.len(), 1);
        assert_eq!(ov.env.get("MANGOHUD").map(String::as_str), Some("1"));
        assert_eq!(ov.args, vec!["--verbose".to_string()]);
    }

    #[test]
    fn launch_overrides_parse_from_toml() {
        let text = r#"
[launch_overrides.retroarch]
env = { MANGOHUD = "1" }
args = ["--verbose"]
"#;
        let cfg: super::Config = toml::from_str(text).unwrap();
        assert!(cfg.launch_override("retroarch").is_some() && cfg.launch_override("retro#1").is_none());
        let ov = cfg.launch_override("retroarch#7").expect("found by the id of one launch");
        assert_eq!(ov.env.get("MANGOHUD").map(String::as_str), Some("1"));
        assert_eq!(ov.args, vec!["--verbose".to_string()]);
        // Empty map stays out of the serialized default config (opt-in table).
        let out = toml::to_string_pretty(&super::Config::default()).unwrap();
        assert!(!out.contains("launch_overrides"), "{out}");
    }

    #[test]
    fn backup_strips_credentials_by_default() {
        let mut cfg = Config::default();
        cfg.settings.steamgriddb_key = "sgdb-secret".into();
        cfg.media_server.token = "jf-secret".into();
        cfg.remote.token = "remotesecret".into();
        cfg.settings.pin_hash = "$argon2id$hash".into();
        cfg.config_path = "/home/x/.config/omnideck/config.toml".into();
        cfg.config_error = Some("boom".into());

        let clean = sanitize_for_backup(cfg.clone(), false);
        assert_eq!(clean.settings.steamgriddb_key, "");
        assert_eq!(clean.media_server.token, "");
        assert_eq!(clean.remote.token, "");
        assert_eq!(clean.settings.pin_hash, "");
        assert_eq!(clean.config_path, "");
        assert!(clean.config_error.is_none());

        let keep = sanitize_for_backup(cfg, true);
        assert_eq!(keep.settings.steamgriddb_key, "sgdb-secret");
        assert_eq!(keep.media_server.token, "jf-secret");
        assert_eq!(keep.remote.token, "remotesecret");
        assert_eq!(keep.settings.pin_hash, "$argon2id$hash");
        assert_eq!(keep.config_path, ""); // IPC-only fields always stripped
    }

    #[test]
    fn a_backup_without_credentials_keeps_those_of_this_machine() {
        let with = |s: &str| {
            let mut cfg = Config::default();
            cfg.settings.steamgriddb_key = format!("{s} key");
            cfg.settings.pin_hash = format!("{s} pin");
            cfg.media_server.token = format!("{s} server");
            cfg.remote.token = format!("{s} remote");
            cfg
        };
        let secrets = |c: &Config| [&c.settings.steamgriddb_key, &c.settings.pin_hash, &c.media_server.token, &c.remote.token].map(String::clone);
        for (include, from) in [(false, "this"), (true, "backup")] {
            let mut restored = sanitize_for_backup(with("backup"), include);
            super::keep_credentials(&mut restored, with("this"));
            assert_eq!(secrets(&restored), secrets(&with(from)));
        }
    }

    #[test]
    fn backup_roundtrips_through_parse() {
        let mut cfg = Config::default();
        cfg.settings.grid_columns = 8;
        cfg.favorites = vec!["steam:123".into()];
        cfg.recent_apps = vec!["app:firefox".into()];
        let text = toml::to_string_pretty(&sanitize_for_backup(cfg, false)).unwrap();
        let back = parse_backup(&text).unwrap();
        assert_eq!(back.settings.grid_columns, 8);
        assert_eq!(back.favorites, vec!["steam:123".to_string()]);
        assert_eq!(back.recent_apps, vec!["app:firefox".to_string()]);
    }

    /// `nan` is a number in TOML, and no limit holds it: the page got a scale that is no length.
    #[test]
    fn what_is_no_number_is_the_default() {
        let cfg = parse_backup("[settings]\nui_scale_custom = nan\nbg_blur = nan\nbg_brightness = -nan\nsound_volume = nan\nambient_volume = nan\noverscan_pct = nan\n").unwrap();
        let (is, want) = (cfg.settings, Settings::default());
        let all = |s: &Settings| [s.ui_scale_custom, s.bg_blur, s.bg_brightness, s.sound_volume, s.ambient_volume, s.overscan_pct];
        assert_eq!(all(&is), all(&want));
    }

    /// A backup is what repairs a broken file, and that one still has the pairings and the PIN in it.
    #[test]
    fn restoring_over_a_broken_file_keeps_its_credentials() {
        let good = "[settings]\nsteamgriddb_key = \"k1\"\npin_hash = \"$argon2id$v=19$a,b\"\n[media_server]\ntoken = 't2'\n[remote]\nenabled = true\ntoken = \"t3\" # phone\n[launch_overrides.x.env]\ntoken = \"no\"\n";
        for broken in [format!("{good}[screensaver]\nidle_dim_secs = \"soon\"\n"), format!("{good}[settings]\n"), format!("grid = = 6\n{good}"),
            format!("grid = = 6\n{}", good.replace("]\n", "] # mine\n"))] {
            assert!(toml::from_str::<Config>(&broken).is_err(), "{broken}");
            let mut cfg = Config::default();
            super::keep_credentials(&mut cfg, super::credentials_in(&broken));
            assert_eq!([cfg.settings.steamgriddb_key, cfg.settings.pin_hash, cfg.media_server.token, cfg.remote.token], ["k1", "$argon2id$v=19$a,b", "t2", "t3"]);
        }
    }

    #[test]
    fn restore_normalizes_hostile_backup() {
        // A crafted backup goes through the same normalize() gates as a hand-edited config.
        let text = r##"
[settings]
accent = "red; background:url(http://evil)"
search_provider = "javascript:alert(1)"
ui_scale_custom = 99.0
grid_columns = 0
"##;
        let cfg = parse_backup(text).unwrap();
        assert_eq!(cfg.settings.accent, "#4cc2ff");
        assert_eq!(cfg.settings.search_provider, "https://duckduckgo.com/?q=");
        assert_eq!(cfg.settings.ui_scale_custom, 3.5);
        assert_eq!(cfg.settings.grid_columns, 1);
    }

    #[test]
    fn an_app_without_an_id_does_not_reject_the_config() {
        let text = "[settings]\ngrid_columns = 4\n[[apps]]\nname = \"My App\"\nicon = \"x\"\nexec = [\"true\"]\naccent = \"#fff\"\n";
        let cfg = parse_backup(text).unwrap();
        assert_eq!(cfg.settings.grid_columns, 4);
        assert_eq!(cfg.apps[0].id, "my-app");
    }

    /// The README's example is what people copy, so it has to load as written.
    #[test]
    fn the_readme_example_is_a_valid_config() {
        let readme = include_str!("../../README.md");
        let example = readme.split("```toml\n").nth(1).unwrap().split("```").next().unwrap();
        let cfg: Config = toml::from_str(example).unwrap();
        assert_eq!(cfg.settings.grid_columns, 6);
        assert_eq!(cfg.apps[0].id, "big-picture");
    }

    #[test]
    fn restore_rejects_garbage_with_first_line() {
        let err = match parse_backup("this is { not toml") {
            Ok(_) => panic!("garbage should not parse"),
            Err(e) => e,
        };
        assert!(err.starts_with("not a valid OmniDeck backup:"), "{err}");
        assert_eq!(err.lines().count(), 1, "error should be toast-sized: {err}");
    }

    #[test]
    fn input_config_clamps_hold_threshold() {
        let mut i = InputConfig { guide_hold_ms: 50, ..Default::default() };
        i.normalize();
        assert_eq!(i.guide_hold_ms, 200); // a tap must never read as a "close" hold

        let mut i = InputConfig { guide_hold_ms: 60_000, ..Default::default() };
        i.normalize();
        assert_eq!(i.guide_hold_ms, 5000);

        let mut i = InputConfig::default();
        i.normalize();
        assert_eq!(i.guide_hold_ms, 800); // default untouched
        assert!(i.session_hotkeys);
    }

    #[test]
    fn outbound_lookups_default_off_and_existing_choices_survive() {
        // Fresh defaults (Default and the first-run defaults()) make no optional network call.
        for s in [Settings::default(), defaults().settings] {
            assert!(!s.check_updates, "the update check must be opt-in");
            assert!(!s.fetch_remote_icons, "favicon fetching must be opt-in");
        }
        // A config written before these fields existed (or with them absent) reads as off.
        let c: Config = toml::from_str("[settings]\ngrid_columns = 5\n").unwrap();
        assert!(!c.settings.check_updates);
        assert!(!c.settings.fetch_remote_icons);
        assert_eq!(c.settings.grid_columns, 5);
        // A user who explicitly opted in keeps the choice across the default flip.
        let c: Config =
            toml::from_str("[settings]\ncheck_updates = true\nfetch_remote_icons = true\n").unwrap();
        assert!(c.settings.check_updates);
        assert!(c.settings.fetch_remote_icons);
        // And the field round-trips through the on-disk format.
        let text = toml::to_string_pretty(&c).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert!(back.settings.fetch_remote_icons && back.settings.check_updates);
    }

    #[test]
    fn config_version_defaults_to_current_and_serializes_first() {
        // Pre-versioning files (no config_version key) read as the current version.
        let c: Config = toml::from_str("").unwrap();
        assert_eq!(c.config_version, CONFIG_VERSION);
        assert_eq!(Config::default().config_version, CONFIG_VERSION);
        // And it must serialize as a plain value BEFORE any [table] — toml errors otherwise.
        let text = toml::to_string_pretty(&Config::default()).unwrap();
        assert!(text.starts_with(&format!("config_version = {CONFIG_VERSION}")), "{text}");
    }

    /// Drop `/* … */` comments so the theme scans below read SELECTORS only. themes.css
    /// documents its own mechanism, so prose there legitimately mentions `data-theme` —
    /// without this, a doc comment would fail CI as if it declared an unknown theme.
    fn strip_css_comments(css: &str) -> String {
        let mut out = String::with_capacity(css.len());
        let mut rest = css;
        while let Some(start) = rest.find("/*") {
            out.push_str(&rest[..start]);
            match rest[start + 2..].find("*/") {
                Some(end) => rest = &rest[start + 2 + end + 2..],
                None => return out, // unterminated comment: everything after is prose
            }
        }
        out.push_str(rest);
        out
    }

    /// The theme whitelist here, the TS registry, and the CSS blocks describe the same set of
    /// themes from three files; a partial edit ships a theme that silently resets to the default
    /// (normalize) or renders unstyled (CSS). Cross-check them so CI catches the drift.
    #[test]
    fn theme_ids_match_frontend() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../src/lib/themes");
        let ts = std::fs::read_to_string(format!("{root}/themes.ts")).expect("read themes.ts");
        let css = strip_css_comments(
            &std::fs::read_to_string(format!("{root}/themes.css")).expect("read themes.css"),
        );

        // themes.ts registry: every entry `{ id: "<id>"` must be whitelisted here, and vice versa.
        let ts_ids: Vec<&str> = ts
            .match_indices("{ id: \"")
            .map(|(i, pat)| {
                let rest = &ts[i + pat.len()..];
                &rest[..rest.find('"').expect("unterminated id string")]
            })
            .collect();
        assert_eq!(
            ts_ids, THEME_IDS,
            "themes.ts THEMES registry and config.rs THEME_IDS must list the same ids in order"
        );
        assert!(
            ts.contains(&format!("DEFAULT_THEME: ThemeId = \"{}\"", THEME_IDS[0])),
            "themes.ts DEFAULT_THEME must be \"{}\"",
            THEME_IDS[0]
        );

        // themes.css: every non-default id needs a `[data-theme="<id>"]` block (the default IS
        // the base token block in +page.svelte), and no block may reference an unknown id.
        for id in &THEME_IDS[1..] {
            assert!(
                css.contains(&format!("[data-theme=\"{id}\"]")),
                "themes.css is missing a [data-theme=\"{id}\"] block"
            );
        }
        for (i, pat) in css.match_indices("data-theme=\"") {
            let rest = &css[i + pat.len()..];
            let id = &rest[..rest.find('"').expect("unterminated data-theme selector")];
            assert!(
                THEME_IDS.contains(&id),
                "themes.css styles unknown theme id {id:?} — add it to THEME_IDS and themes.ts"
            );
        }
    }

    /// Every theme must override the full token vocabulary declared in +page.svelte's base
    /// `:global(:root)` block. A token the base defines but a theme forgets keeps its OmniDark
    /// value — invisible on the dark themes, unreadable on Light (dark navy text on paper).
    #[test]
    fn every_theme_overrides_every_base_token() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../src");
        let page = std::fs::read_to_string(format!("{dir}/routes/+page.svelte")).expect("read page");
        let css = strip_css_comments(
            &std::fs::read_to_string(format!("{dir}/lib/themes/themes.css")).expect("read css"),
        );

        // Base vocabulary = the `--foo:` declarations inside the `:global(:root) { … }` block.
        let start = page.find(":global(:root) {").expect("base token block in +page.svelte");
        let block = &page[start..start + page[start..].find('}').expect("unterminated token block")];
        let tokens: Vec<&str> = block
            .match_indices("--")
            .map(|(i, _)| {
                let rest = &block[i..];
                &rest[..rest.find(':').expect("token without a value")]
            })
            .collect();
        assert!(tokens.len() >= 8, "expected the full token vocabulary, got {tokens:?}");

        // OmniDark IS the base block, so it has no theme block to check.
        for id in &THEME_IDS[1..] {
            let s = css.find(&format!("[data-theme=\"{id}\"] {{")).expect("theme block");
            let body = &css[s..s + css[s..].find('}').expect("unterminated theme block")];
            for t in &tokens {
                assert!(
                    body.contains(&format!("{t}:")),
                    "theme {id:?} does not override {t} — it would inherit the OmniDark value"
                );
            }
        }
    }

    /// `search_mode = "google"` alone searched with DuckDuckGo, and an own address from 0.1.0,
    /// which had no mode, was called DuckDuckGo in Settings and lost with the next press there.
    #[test]
    fn search_mode_and_address_agree() {
        let read = |lines: &str| {
            let mut s = toml::from_str::<Config>(&format!("[settings]\n{lines}")).unwrap().settings;
            s.normalize();
            (s.search_mode, s.search_provider)
        };
        let pair = |mode: &str, url: &str| (mode.to_string(), url.to_string());
        let (ddg, google, own) = ("https://duckduckgo.com/?q=", "https://www.google.com/search?q=", "https://searx.example/search?q=");
        assert_eq!(read(""), pair("duckduckgo", ddg));
        assert_eq!(read("search_mode = \"google\""), pair("google", google));
        assert_eq!(read(&format!("search_provider = \"{google}\"")), pair("google", google));
        assert_eq!(read(&format!("search_provider = \"{own}\"")), pair("custom", own));
        assert_eq!(read(&format!("search_mode = \"duckduckgo\"\nsearch_provider = \"{own}\"")), pair("custom", own));
        assert_eq!(read(&format!("search_mode = \"searxng\"\nsearch_provider = \"{own}\"")), pair("searxng", own));
        let ts = include_str!("../../src/lib/settings-defs.ts");
        for (mode, url) in SEARCH_ENGINES {
            assert!(ts.contains(&format!("mode: \"{mode}\"")) && ts.contains(&format!("url: \"{url}\"")), "{mode}");
        }
    }

    #[test]
    fn normalize_clamps_out_of_range() {
        let mut s = Settings {
            ui_scale_custom: 99.0,
            bg_brightness: -1.0,
            sound_volume: 5.0,
            grid_columns: 0,
            dashboard_recents: 999,
            overscan_pct: 99.0,
            ..Default::default()
        };
        s.normalize();
        assert_eq!(s.ui_scale_custom, 3.5);
        assert_eq!(s.bg_brightness, 0.3);
        assert_eq!(s.sound_volume, 1.0);
        assert_eq!(s.grid_columns, 1);
        assert_eq!(s.dashboard_recents, 50);
        assert_eq!(s.overscan_pct, 10.0);
    }

    #[test]
    fn normalize_sanitizes_bad_strings() {
        let mut s = Settings {
            accent: "red; background:url(http://evil)".into(), // CSS-injection attempt
            theme: "haxor\" ] { evil }".into(), // attribute-selector escape attempt
            background_color: "#zzz".into(),
            search_provider: "javascript:alert(1)".into(), // non-http scheme
            sort: "bogus".into(),
            search_mode: "hax".into(),
            recents_show: "nope".into(),
            background_default: "weird".into(),
            live_wallpaper: "aurora".into(),
            ..Default::default()
        };
        s.normalize();
        assert_eq!(s.accent, "#4cc2ff");
        assert_eq!(s.theme, "omnidark");
        assert_eq!(s.background_color, "#05070b");
        assert_eq!(s.search_provider, "https://duckduckgo.com/?q=");
        assert_eq!(s.sort, "alpha");
        assert_eq!(s.search_mode, "duckduckgo");
        assert_eq!(s.recents_show, "both");
        assert_eq!(s.background_default, "color");
        assert_eq!(s.live_wallpaper, "waves");
    }

    #[test]
    fn normalize_keeps_valid_strings() {
        let mut s = Settings {
            accent: "#AABBCC".into(),
            theme: "high-contrast".into(),
            background_color: "#000000".into(),
            search_provider: "https://searx.example/search?q=".into(),
            sort: "recent".into(),
            search_mode: "searxng".into(),
            live_wallpaper: "waves-plain".into(),
            ..Default::default()
        };
        s.normalize();
        assert_eq!(s.accent, "#AABBCC");
        assert_eq!(s.theme, "high-contrast");
        assert_eq!(s.background_color, "#000000");
        assert_eq!(s.search_provider, "https://searx.example/search?q=");
        assert_eq!(s.sort, "recent");
        assert_eq!(s.search_mode, "searxng");
        assert_eq!(s.live_wallpaper, "waves-plain");
    }

    #[test]
    fn screensaver_defaults_enabled_with_staged_timings() {
        let ss = ScreensaverConfig::default();
        assert!(ss.enabled);
        assert_eq!(ss.idle_dim_secs, 60);
        assert_eq!(ss.ken_burns_secs, 180);
        assert_eq!(ss.blank_secs, 600);
        // An empty `[screensaver]` table (or a missing one) must land on the same defaults —
        // in particular `enabled` must be true, not the bool-derive false.
        let ss: ScreensaverConfig = toml::from_str("").unwrap();
        assert!(ss.enabled);
        assert_eq!(ss.blank_secs, 600);
        // Power save is on by default too, and an existing table without the key keeps it on.
        assert!(ss.power_save);
        let ss: ScreensaverConfig = toml::from_str("enabled = false").unwrap();
        assert!(ss.power_save);
    }

    #[test]
    fn screensaver_normalize_clamps_and_orders_stages() {
        // Too-small / overflowing values clamp into range.
        let mut ss = ScreensaverConfig { idle_dim_secs: 0, ken_burns_secs: 0, blank_secs: u64::MAX, ..Default::default() };
        ss.normalize();
        assert_eq!(ss.idle_dim_secs, 5);
        assert_eq!(ss.ken_burns_secs, 5); // floored to idle_dim
        assert_eq!(ss.blank_secs, 86_400);

        // Stages hand-edited out of order are re-floored to stay monotonic.
        let mut ss = ScreensaverConfig { idle_dim_secs: 300, ken_burns_secs: 30, blank_secs: 60, ..Default::default() };
        ss.normalize();
        assert_eq!(ss.idle_dim_secs, 300);
        assert_eq!(ss.ken_burns_secs, 300);
        assert_eq!(ss.blank_secs, 300);

        // In-range, ordered values pass through untouched.
        let mut ss = ScreensaverConfig { idle_dim_secs: 30, ken_burns_secs: 120, blank_secs: 300, enabled: false, power_save: true };
        ss.normalize();
        assert_eq!((ss.idle_dim_secs, ss.ken_burns_secs, ss.blank_secs), (30, 120, 300));
        assert!(!ss.enabled); // normalize never touches the toggle
    }
}
