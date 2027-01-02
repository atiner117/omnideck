// Typed Tauri IPC layer — the single source of truth for the Rust↔JS contract.
// The types are GENERATED from the Rust structs by ts-rs into ./bindings/ (a field rename on
// the Rust side fails the build here instead of silently becoming `undefined`). Regenerate:
//   cd src-tauri && TS_RS_EXPORT_DIR=$PWD/../src/lib/bindings cargo test export_bindings
// CI fails if the committed bindings drift from the Rust structs.
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn, type EventCallback } from "@tauri-apps/api/event";

// ---- types (generated — see ./bindings/) ----
import type { App } from "./bindings/App";
import type { Appearance } from "./bindings/Appearance";
import type { Capability } from "./bindings/Capability";
import type { Config } from "./bindings/Config";
import type { Enhancement } from "./bindings/Enhancement";
import type { Game } from "./bindings/Game";
import type { GamepadEvent } from "./bindings/GamepadEvent";
import type { Gpu } from "./bindings/Gpu";
import type { KeyboardPicture } from "./bindings/KeyboardPicture";
import type { Library } from "./bindings/Library";
import type { LibrarySummary } from "./bindings/LibrarySummary";
import type { LiveApp } from "./bindings/LiveApp";
import type { MediaInfo } from "./bindings/MediaInfo";
import type { MediaItem } from "./bindings/MediaItem";
import type { MediaLibrary } from "./bindings/MediaLibrary";
import type { MediaSections } from "./bindings/MediaSections";
import type { PadStyle } from "./bindings/PadStyle";
import type { Settings } from "./bindings/Settings";
import type { SleepTimerStatus } from "./bindings/SleepTimerStatus";
import type { Tier } from "./bindings/Tier";
import type { UpdateInfo } from "./bindings/UpdateInfo";
export type { App, Appearance, Capability, Config, Enhancement, Game, GamepadEvent, Gpu, Library, LibrarySummary, LiveApp, MediaInfo, MediaItem, MediaLibrary, MediaSections, PadStyle, Settings, SleepTimerStatus, Tier, UpdateInfo };

// ---- command wrappers (typed returns; reject on backend Err — callers decide UX) ----
export const getCapability = () => invoke<Capability>("get_capability");
export const getLibrary = () => invoke<Library>("get_library");
export const getConfig = () => invoke<Config>("get_config");
export const getApps = () => invoke<App[]>("get_apps");
export const getCatalog = () => invoke<App[]>("get_catalog");
export const getArt = (path: string) => invoke<string | null>("get_art", { path });
/** Downscaled, cached copy of the custom wallpaper; resolves to an on-disk path for an omnideck:// URL (null → caller falls back to getArt). */
export const bgImage = (path: string) => invoke<string | null>("bg_image", { path });
export const gridArt = (appid: string) => invoke<string | null>("grid_art", { appid });
/** SteamGridDB box art for an imported non-Steam game, by exact title match (backend-resolved). */
export const gridArtFor = (gameId: string) => invoke<string | null>("grid_art_for", { id: gameId });
export const appIcon = (url: string) => invoke<string | null>("app_icon", { url });
export const mediaNowPlaying = () => invoke<MediaInfo[]>("media_now_playing");
export const mediaControl = (action: string, bus: string) => invoke<void>("media_control", { action, bus });
// `id` correlates a Now Playing entry with its exit event (the frontend passes the tile id).
export const launchGame = (appid: string, name: string, id?: string) =>
  invoke<void>("launch_game", { appid, name, id });
/** Launch an imported (non-Steam) game by its tile id; the backend resolves the argv itself. */
export const launchLibraryGame = (gameId: string, name: string, launchId?: string) =>
  invoke<void>("launch_library_game", { id: gameId, name, launchId });
// After a change of a tile's enhancement: the backend reads that from the file. No other save, or an app
// waits for the disk: each start saves "last used", and while Steam downloads that can take many seconds.
export const launchCommand = (exec: string[], name: string, id?: string) =>
  lastEnhancement.then(() => invoke<void>("launch_command", { exec, name, id }));
// ---- saving to config.toml ----
// Each call says what CHANGED, never "here is my copy": the user may have edited the file since
// we read it. One at a time, because the backend may run two commands in either order, and
// "star" then "unstar" must not end up starred.
let lastSave: Promise<unknown> = Promise.resolve();
let lastEnhancement: Promise<unknown> = Promise.resolve();
function save<T>(command: string, args: Record<string, unknown>): Promise<T> {
  const saved = lastSave.then(() => invoke<T>(command, args));
  lastSave = saved.catch(() => {});
  return saved;
}
/** Resolves once every config write sent so far has finished, failed ones included. */
export const writesSettled = (): Promise<void> => lastSave.then(() => {});
export const saveSettings = (patch: Partial<Settings>) => save<void>("save_settings", { patch });
export const saveAppearance = (appearance: Appearance) => save<void>("save_appearance", { appearance });
/** Add or remove a tile; resolves to the tiles now in the file, hand-made ones included. */
export const addApp = (app: App) => save<App[]>("add_app", { app });
export const removeApp = (id: string) => save<App[]>("remove_app", { id });
/** Set a web tile's streaming enhancement; resolves to the tiles now in the file. */
export const setEnhancement = (id: string, mode: Enhancement) => {
  const saved = save<App[]>("set_enhancement", { id, mode });
  lastEnhancement = saved.catch(() => {});
  return saved;
};
/** Why a tile set to `mode` would open without enhancement on this machine, or null. */
export const enhancementBlocker = (mode: Enhancement) => invoke<string | null>("enhancement_blocker", { mode });
export const setFavorite = (id: string, on: boolean) => save<void>("set_favorite", { id, on });
export const addRecentApp = (id: string) => save<void>("add_recent_app", { id });
export const gameProperties = (appid: string) => invoke<void>("game_properties", { appid });
/** Write a sanitized TOML backup of config.toml to `dest`; resolves to the path written.
 *  Credentials (server and remote token, SteamGridDB key, PIN hash) are excluded unless opted in. */
export const backupConfig = (dest: string, includeCredentials = false) =>
  invoke<string>("backup_config", { dest, includeCredentials });
/** Restore config.toml from a backup file (normalized like a hand-edit); resolves to the
 *  freshly loaded config so the caller can re-render without a restart. */
export const restoreConfig = (src: string) => invoke<Config>("restore_config", { src });
export const powerAction = (action: string) => invoke<void>("power_action", { action });
export const closeCurrentApp = () => invoke<boolean>("close_current_app");
export type SwitchResult = "home" | "app" | "nothing" | "unchanged";
/** Bring a launched app forward without closing it. With a launch id, shows THAT app's
 *  group (deck-card semantics); without one, toggle Home / last foreground owned app.
 *  The result tells the UI whether it actually returned to the dashboard. */
export const switchApp = (id?: string) => invoke<SwitchResult>("switch_app", { id: id ?? null });
export const inGamescopeSession = () => invoke<boolean>("in_gamescope_session");
/** Idle power save (power_save.rs): `true` marks the deck idle, `false` active. With
 *  `[display] vrr_games_only` (default) VRR is already off whenever no game is in front; without
 *  it, this is what turns VRR off on an idle deck. Resolves whether VRR is now off because of us. */
export const setPowerSave = (on: boolean) => invoke<boolean>("set_power_save", { on });
export const quit = () => invoke<void>("quit");
/** Check GitHub for a newer release. Cached for the process lifetime; `force` bypasses the
 *  cache (manual "Check now"). Gate the automatic boot-time call on `settings.check_updates`. */
export const checkUpdate = (force = false) => invoke<UpdateInfo>("check_update", { force });

// ---- deck switcher (iOS-style app cards — switcher.rs / watchdog.rs) ----
// LiveApp is generated (./bindings/LiveApp) and re-exported above — no hand-written twin.
/** Open the deck: hides all apps so the overlay shows, returns the live-app cards. */
export const deckOpen = () => invoke<LiveApp[]>("deck_open");
/** Re-fetch the live-app cards without changing window state. */
export const deckList = () => invoke<LiveApp[]>("deck_list");
/** What has a card on Home: started and not over, also a game that still loads. For a page that is loaded again. */
export const openCards = () => invoke<LiveApp[]>("open_cards");
/** What a card stands for: an app, or one window of a browser that several web tiles share. */
export const cardKey = (a: LiveApp) => `${a.group}:${a.window ?? ""}`;
/** Bring a card's app to the front. */
export const deckShow = (group: number, window?: number | null) => invoke<void>("deck_show", { group, window });
/** Close a card's app (its Close / Select). */
export const deckClose = (group: number, window?: number | null) => invoke<void>("deck_close", { group, window });
/** Choose Home explicitly; unlike cancel, do not restore the pre-open foreground app. */
export const deckHome = () => invoke<void>("deck_home");
/** Deck dismissed without picking a card — restore what deck_open hid (re-show + thaw). */
export const deckCancel = () => invoke<boolean>("deck_cancel");

// ---- media server (Jellyfin browse/play — media_server.rs) ----
export const mediaAvailable = () => invoke<boolean>("media_available");
export const mediaSections = () => invoke<MediaSections>("media_sections");
export const mediaBrowse = (parent: string) => invoke<MediaItem[]>("media_browse", { parent });
/** Fetch+cache an item's poster; resolves to the on-disk path for an omnideck:// URL. */
export const mediaPoster = (id: string) => invoke<string | null>("media_poster", { id });
/** Disk-cached local path for any artwork URL under the configured media server (backdrops,
 *  episode thumbs, …). Rejected (null) for URLs outside the server — see commands::get_artwork. */
export const getArtwork = (url: string) => invoke<string | null>("get_artwork", { url });
/** Starts playback; resolves to the per-LAUNCH exit key — use it as the Now Playing card id
 *  so a replay of the same item can't share (and later clear) another instance's card.
 *  `startSecs` resumes from the item's Jellyfin position (mpv `--start=`). */
export const mediaPlay = (id: string, name: string, startSecs?: number) =>
  invoke<string>("media_play", { id, name, startSecs: startSecs ?? null });
/** Set an item's server-side watched flag. Marking watched also clears its resume point
 *  server-side (Jellyfin's own behaviour), so un-marking restores the ✓, not the position. */
export const mediaSetPlayed = (id: string, played: boolean) =>
  invoke<void>("media_set_played", { id, played });

// ---- sleep timer (sleep_timer.rs — pause playback in N minutes) ----
/** Arm the sleep timer (re-setting REPLACES a running one); resolves to the initial status.
 *  Deliberately not persisted across restarts. */
export const setSleepTimer = (minutes: number) =>
  invoke<SleepTimerStatus>("set_sleep_timer", { minutes });
/** Cancel the sleep timer; resolves false when none was armed (idempotent). */
export const cancelSleepTimer = () => invoke<boolean>("cancel_sleep_timer");
/** Remaining/total seconds of the armed timer, or null. Call once at mount (before the
 *  tick listener attaches), then rely on `sleep-timer-tick` events. */
export const getSleepTimer = () => invoke<SleepTimerStatus | null>("get_sleep_timer");

/** Put an error of the page into OmniDeck's log. */
export const pageError = (message: string) => invoke<void>("page_error", { message });

// ---- events ----
/** A launched app/game exited — payload is the launch id (the tile id) we passed at launch. */
/** An episode was watched to its end: the one after it. */
export const onMediaNext = (cb: EventCallback<MediaItem>): Promise<UnlistenFn> => listen<MediaItem>("media-next", cb);
export const onAppExited = (cb: EventCallback<string>): Promise<UnlistenFn> => listen<string>("app-exited", cb);
/** A started program was gone before anything of it was seen; the payload says it in words. */
export const onStartFailed = (cb: EventCallback<string>): Promise<UnlistenFn> => listen<string>("start-failed", cb);
/** A film the player could not open; the payload is its name. */
export const onPlayFailed = (cb: EventCallback<string>): Promise<UnlistenFn> => listen<string>("play-failed", cb);
/** A Steam game that comes up long after its launch was given up: an update came first. */
export const onAppCameLate = (cb: EventCallback<LiveApp>): Promise<UnlistenFn> => listen<LiveApp>("app-came-late", cb);
/** Something about a launch the user should know (an enhanced tile that opened normally). */
export const onLaunchNote = (cb: EventCallback<string>): Promise<UnlistenFn> => listen<string>("launch-note", cb);
export const onGamepad = (cb: EventCallback<GamepadEvent>): Promise<UnlistenFn> =>
  listen<GamepadEvent>("gamepad-event", cb);
/** Whose button names the hints use; null until a pad has been seen. Read it through $lib/pad.svelte. */
export const padStyle = () => invoke<PadStyle | null>("pad_style");
export const onPadStyle = (cb: EventCallback<PadStyle>): Promise<UnlistenFn> => listen<PadStyle>("pad-style", cb);
/** MPRIS state changed (track/status/player) — pushed by the backend watcher, no polling. */
export const onMediaChanged = (cb: EventCallback<MediaInfo[]>): Promise<UnlistenFn> =>
  listen<MediaInfo[]>("media-changed", cb);
/** Guide button tapped (or Ctrl+Alt+Home) — toggle Home / last owned app. */
export const onGuideTap = (cb: EventCallback<null>): Promise<UnlistenFn> => listen<null>("guide-tap", cb);
/** Guide held past threshold (or overview shortcut) — open the task overview. */
export const onGuideHold = (cb: EventCallback<null>): Promise<UnlistenFn> => listen<null>("guide-hold", cb);
export const onKeyboardDraw = (cb: EventCallback<KeyboardPicture>): Promise<UnlistenFn> => listen<KeyboardPicture>("keyboard-draw", cb);
export const keyboardPictures = (layer: number, plain: string, lit: string) => invoke<void>("keyboard_pictures", { layer, plain, lit });
/** Sleep timer countdown: remaining seconds, emitted once a second over the final minute. */
export const onSleepTimerTick = (cb: EventCallback<number>): Promise<UnlistenFn> =>
  listen<number>("sleep-timer-tick", cb);
/** Sleep timer expired and playback was paused — payload is how many players were paused. */
export const onSleepTimerFired = (cb: EventCallback<number>): Promise<UnlistenFn> =>
  listen<number>("sleep-timer-fired", cb);
