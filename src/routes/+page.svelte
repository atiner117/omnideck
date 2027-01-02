<script lang="ts">
  import { onMount, untrack } from "svelte";
  import * as api from "$lib/backend";
  import { padWake } from "$lib/saver";
  import { pad, followPad } from "$lib/pad.svelte";
  import { hintIcon } from "$lib/padHints";
  import type { App, Game, Config, Capability, MediaInfo, MediaItem, Settings, LiveApp } from "$lib/backend";
  import { clamp, railWindow } from "$lib/nav";
  import { mintLaunchId, baseId } from "$lib/launchId";
  import { HeldKeys, waited } from "$lib/heldKeys";
  import { artUrl } from "$lib/art";
  import { pointerMoved, pointerRests } from "$lib/pointer";
  import { cardActions, launched, nowPlayingCards, overlayCard, type NowCard, type NpAction } from "$lib/npActions";
  import Modal from "$lib/Modal.svelte";
  import NowPlaying from "$lib/NowPlaying.svelte";
  import Wizard from "$lib/Wizard.svelte";
  import HelpModal from "$lib/HelpModal.svelte";
  import Icon from "$lib/Icon.svelte";
  import type { IconName } from "$lib/icons";
  import Waves from "$lib/Waves.svelte";
  import MediaModal from "$lib/MediaModal.svelte";
  import { MediaNav } from "$lib/medianav.svelte";
  import { rowStartSecs, showLabel } from "$lib/mediarow";
  import { takeScan } from "$lib/rescan";
  import SearchModal from "$lib/SearchModal.svelte";
  import DeckSwitcher from "$lib/DeckSwitcher.svelte";
  import { cardKey } from "$lib/backend";
  import CatalogModal from "$lib/CatalogModal.svelte";
  import LauncherForm from "$lib/LauncherForm.svelte";
  import { canEnhance, enhancementLabel, nextEnhancement } from "$lib/enhance";
  import { initSfx, blip, sfxMove, sfxEnter } from "$lib/sfx";
  import OverscanCalibration from "$lib/components/OverscanCalibration.svelte";
  import { ambientApply, ambientStop } from "$lib/ambient";
  import { OSK_ROWS, OSK_FLAT, OSK_COLS } from "$lib/osk";
  import { drawKeyboard } from "$lib/keyboardPicture";
  import { splitArgv } from "$lib/argv";
  import { gameSourceLabel, type Tile } from "$lib/tiles";
  import { SETTING_DEFS, ACCENTS, normalizeNum, wavesConcealed, type SettingDef, type CycleDef, type NumDef, type TextDef } from "$lib/settings-defs";
  import { applyTheme } from "$lib/themes/themes";
  import GridView from "$lib/components/GridView.svelte";
  import ListView from "$lib/components/ListView.svelte";
  import LayoutPicker from "$lib/components/LayoutPicker.svelte";
  import TileMark from "$lib/components/TileMark.svelte";
  import { LAYOUT_MODES, normalizeLayout, isGridLayout, gridColumns, gridMoveRow, gridMoveCol, type LayoutId } from "$lib/components/layouts";

  const CATEGORIES = [
    { id: "dashboard", label: "Home", icon: "home" },
    { id: "games", label: "Games", icon: "games" },
    { id: "video", label: "Movies & TV", icon: "video" },
    { id: "music", label: "Music", icon: "music" },
    { id: "apps", label: "Apps", icon: "apps" },
    { id: "settings", label: "Settings", icon: "settings" },
  ] as const;
  const PRESET: Record<string, number> = { small: 1.3, medium: 1.6, large: 1.9, huge: 2.3 };
  const POWER = [
    { key: "exit", label: "Exit OmniDeck", icon: "exit" },
    { key: "suspend", label: "Suspend", icon: "moon" },
    { key: "reboot", label: "Restart", icon: "restart" },
    { key: "poweroff", label: "Shut down", icon: "power" },
  ] as const;
  const CATORDER: Record<string, number> = { games: 0, video: 1, music: 2, apps: 3 };
  const settingIcons: Partial<Record<string, IconName>> = {
    theme: "contrast", size: "type", custom: "type", layout: "apps", gridcols: "apps",
    accent: "color", bgcolor: "color", overscan: "bounds", livewp: "waves", power: "power",
    recents: "home", search: "search", sound: "music", ambient: "music", help: "help",
  };
  // Display value for a settings row — headers/actions have none, everything else reads its def.
  function settingValue(d: SettingDef): string {
    const s = cfg?.settings;
    if (!s || d.type === "header" || d.type === "action") return "";
    return d.value(s);
  }

  let cap = $state<Capability | null>(null);
  let cfg = $state<Config | null>(null);
  let inSession = $state(false); // true when running as a gamescope session (vs desktop window)
  let accent = $state("#b14cff");
  let clock = $state("");
  // Now Playing: launch-tracked entries (games + non-media apps), each cleared when the
  // backend reports that process/game exited. Media apps are enriched with live MPRIS
  // metadata (song/artist) from the players that the backend pushes.
  type NowEntry = { id: string; kind: string; name: string; category: string };
  let nowList = $state<NowEntry[]>([]);
  let players = $state.raw<MediaInfo[]>([]); // the one that plays first
  let nowCards = $derived(nowPlayingCards(nowList, players));

  // Now Playing transport overlay: the bottom-right card stack is pointer/navpad-clickable, but
  // a controller on the dashboard had no way to reach its prev/play-pause/next/switch/close
  // controls (the global pad router never focused them). This overlay surfaces the primary
  // card's actions as a D-pad/A-navigable row. It's dashboard-contextual (opened by L1 or the
  // `N` key when something's playing), never a global chord — while a launched app is in front
  // the pad drives the app, not this, so common buttons aren't consumed there.
  let npOpen = $state(false);
  let npOpened = $state<NowCard | null>(null); // the card it was opened on
  const npCard = $derived(overlayCard(nowCards, players, npOpen ? npOpened : null));
  let npSel = $state(""); // the focused action's label: a position could turn into another action
  const npActions = $derived.by<NpAction[]>(() => {
    if (!npCard) return [];
    // The same builder the corner card stack renders (NowPlaying.svelte) — one control
    // set, two surfaces. `after` closes the overlay on the terminal actions.
    return cardActions(npCard, {
      inSession,
      onerror: reportError,
      ondismiss: (id) => (nowList = nowList.filter((x) => x.id !== id)),
      after: () => (npOpen = false),
    });
  });
  const npFocus = $derived(npActions.findIndex((a) => a.label === npSel));
  function openNowPlaying() {
    if (!npCard) return;
    holdStop();
    npOpened = npCard;
    npSel = npActions[0]?.label ?? "";
    pointerRests();
    npOpen = true;
  }
  function npMove(d: number) { if (npActions.length) npSel = npActions[clamp(npFocus + d, 0, npActions.length - 1)].label; }
  /** Up/down: the overlay goes to the next card of the stack (a game's, the music's). */
  function npCardMove(d: number) {
    const list = nowCards;
    if (list.length < 2 || !npOpened) return;
    const at = Math.max(0, list.findIndex((c) => c.id === npOpened!.id));
    npOpened = list[(at + d + list.length) % list.length];
    npSel = npActions[0]?.label ?? "";
  }
  // Never closes by itself: the press meant for it would reach the tile behind. When its app has
  // exited it says so, and the next press closes it.
  function npActivate() { if (npActions.length) npActions[npFocus]?.run(); else npOpen = false; }

  let allGames = $state<Game[]>([]);
  let favorites = $state<string[]>([]);
  let recentApps = $state<string[]>([]); // app ids, most-recent-first
  let catSel = $state(1);
  let focusRaw = $state(0); // raw cursor — read via the clamped `focus` $derived below
  let status = $state("Loading…");
  let diagnostics = $state(false);
  let fps = $state(0);
  let fpsAvg = $state(0); // smoothed average
  let fpsLo = $state(9999); // worst frame since reset (the dips)
  let fpsHi = $state(0); // best frame since reset
  function resetFpsStats() { fpsAvg = 0; fpsLo = 9999; fpsHi = 0; }
  // user-facing error channel (separate from the transient `status` launch toast)
  let toastErr = $state("");
  let toastErrTimer: ReturnType<typeof setTimeout> | undefined;
  // The app covers this within a second or two, so it waits until the user is back on Home:
  // 7 s from the first press or Guide tap that reaches us, not from the launch.
  let launchNote = $state("");
  let noteCount = 0; // the same words can come twice; an old timer must not clear the new note
  let noteSeen = false;
  function seeNote() {
    if (!launchNote || noteSeen) return;
    noteSeen = true;
    const mine = noteCount;
    later(() => { if (mine === noteCount) launchNote = ""; }, 7000);
  }
  function reportError(ctx: string, e: unknown) {
    console.warn(`[omnideck] ${ctx}:`, e);
    toastErr = ctx;
    clearTimeout(toastErrTimer);
    toastErrTimer = setTimeout(() => (toastErr = ""), 5000);
  }

  // Durable boot failures (config/library/capability/catalog), keyed by subsystem. Unlike the
  // 5s action toast above, these persist until the subsystem loads — a couch user shouldn't
  // miss "library error" in a toast that's gone before they look up. Retry re-runs the failed
  // loaders (see loadCapability/loadCatalog/loadConfigAndLibrary).
  let bootErrors = $state<Record<string, string>>({});
  function setBootError(key: string, msg: string | null) {
    if (msg) bootErrors = { ...bootErrors, [key]: msg };
    else if (key in bootErrors) { const next = { ...bootErrors }; delete next[key]; bootErrors = next; }
  }

  let art = $state<Record<string, string>>({});
  let logos = $state<Record<string, string>>({});
  let gridBox = $state<Record<string, boolean>>({});
  let heroes = $state<Record<string, string>>({}); // wide hero art for the background
  let appIcons = $state<Record<string, string>>({}); // fetched site icons for web/app tiles
  let iconBg = $state<Record<string, string>>({}); // contrast-aware tile bg per fetched icon
  let iconColor = $state<Record<string, string>>({}); // dominant "r,g,b" per fetched icon (app bg gradient)
  let searchEngineIcon = $state(""); // favicon of the configured web-search provider
  const iconTried = new Set<string>();
  let iconEpoch = $state(0); // bumped when site-icon fetching is enabled → icon effects re-run
  const artFailed = new Set<string>(); // art keys (tile ids) whose local art file 404'd (don't re-request)
  const iconInflight = new Set<string>(); // ids with an in-flight fetch (avoid duplicate IPC calls)
  // native apps with no launch URL but a known site to pull an icon from
  const ICON_DOMAIN: Record<string, string> = {
    jellyfin: "jellyfin.org", "jellyfin-mp": "jellyfin.org",
    moonlight: "moonlight-stream.org", "spotify-app": "spotify.com",
    plexamp: "plex.tv", "plex-app": "plex.tv", kodi: "kodi.tv", lutris: "lutris.net",
    retroarch: "retroarch.com", vlc: "videolan.org", strawberry: "strawberrymusicplayer.org",
  };
  // the system browser's own icon for the generic "Web" tile
  const BROWSER_DOMAIN: Record<string, string> = {
    brave: "brave.com", "brave-browser": "brave.com", chromium: "chromium.org",
    "google-chrome-stable": "google.com", "google-chrome": "google.com",
    "vivaldi-stable": "vivaldi.com", "microsoft-edge": "microsoft.com", firefox: "firefox.com",
  };
  function webUrl(a: App): string | null {
    for (const arg of a.exec) {
      if (arg.startsWith("--app=")) return arg.slice(6);
      if (arg.startsWith("http://") || arg.startsWith("https://")) return arg;
    }
    return null;
  }
  function iconSource(a: App): string | null {
    const u = webUrl(a); if (u) return u;
    if (ICON_DOMAIN[a.id]) return "https://" + ICON_DOMAIN[a.id];
    const bin = a.exec[0];
    if (bin && BROWSER_DOMAIN[bin]) return "https://" + BROWSER_DOMAIN[bin];
    return null;
  }
  async function loadAppIcon(a: App) {
    const coverId = `app:${a.id}`;
    if (a.art_box && !art[coverId] && !artFailed.has(coverId)) {
      const url = artUrl(a.art_box);
      if (url) art = { ...art, [coverId]: url };
    }
    if (appIcons[a.id] || iconTried.has(a.id) || iconInflight.has(a.id)) return;
    const local = a.art_icon || a.art_box;
    if (local) {
      // A missing local icon leaves the existing emoji fallback intact. Decode only the
      // windowed tiles, like favicons; covers and wallpapers stay as file URLs.
      iconInflight.add(a.id);
      const img = new Image();
      img.onload = () => {
        appIcons = { ...appIcons, [a.id]: img.src };
        iconBg = { ...iconBg, [a.id]: a.accent };
        iconTried.add(a.id);
        iconInflight.delete(a.id);
      };
      img.onerror = () => { iconTried.add(a.id); iconInflight.delete(a.id); };
      img.src = artUrl(local);
      return;
    }
    const url = iconSource(a); if (!url) return;
    const epoch = iconEpoch; // which site-icon setting this request was asked under
    let stale = false;
    iconInflight.add(a.id);
    try {
      const d = await api.appIcon(url);
      if (d) { appIcons = { ...appIcons, [a.id]: d }; computeIconBg(a.id, d, a.accent); }
      // got a definitive answer (icon or "none") — don't refetch. Except a "none" from before
      // fetching was turned on: iconTried was cleared since, and the re-run effect skipped
      // this id while it was in flight, so ask again below instead of sticking on "none".
      if (d || epoch === iconEpoch) iconTried.add(a.id); else stale = true;
    } catch {
      // transient (IPC/network) failure: leave un-tried so a later pass can retry the icon
    } finally {
      iconInflight.delete(a.id);
    }
    if (stale) loadAppIcon(a);
  }
  function hexLum(hex: string): number {
    const m = /^#?([0-9a-f]{6})$/i.exec((hex ?? "").trim());
    if (!m) return 0.1;
    const n = parseInt(m[1], 16);
    return (0.2126 * ((n >> 16) & 255) + 0.7152 * ((n >> 8) & 255) + 0.0722 * (n & 255)) / 255;
  }
  // Keep the app's brand accent as the tile background when the icon already reads on it;
  // only fall back to black/white when the icon's luminance is too close to the accent's.
  function computeIconBg(id: string, dataUrl: string, accent: string) {
    const img = new Image();
    img.onload = () => {
      try {
        const n = 24;
        const cv = document.createElement("canvas"); cv.width = n; cv.height = n;
        const ctx = cv.getContext("2d"); if (!ctx) return;
        ctx.drawImage(img, 0, 0, n, n);
        const d = ctx.getImageData(0, 0, n, n).data;
        let r = 0, g = 0, b = 0, a = 0;
        for (let i = 0; i < d.length; i += 4) { const al = d[i + 3] / 255; r += d[i] * al; g += d[i + 1] * al; b += d[i + 2] * al; a += al; }
        const ar = a < 1 ? 90 : Math.round(r / a), ag = a < 1 ? 96 : Math.round(g / a), ab = a < 1 ? 110 : Math.round(b / a);
        const iconLum = a < 1 ? 1 : (0.2126 * r + 0.7152 * g + 0.0722 * b) / a / 255;
        const keepAccent = Math.abs(iconLum - hexLum(accent)) >= 0.12; // enough contrast → keep color
        iconBg = { ...iconBg, [id]: keepAccent ? accent : iconLum > 0.5 ? "#0d0f14" : "#f4f5f8" };
        iconColor = { ...iconColor, [id]: `${ar},${ag},${ab}` }; // dominant color for the app bg gradient
      } catch { /* canvas getImageData can throw on an odd/tainted image — skip the color calc */ }
    };
    img.src = dataUrl;
  }
  let catalog = $state<App[]>([]);
  let sortedCatalog = $derived(
    [...catalog].sort(
      (a, b) =>
        ((CATORDER[a.category ?? "apps"] ?? 9) - (CATORDER[b.category ?? "apps"] ?? 9)) ||
        a.name.localeCompare(b.name),
    ),
  );

  let apps = $derived<App[]>((cfg?.apps ?? []) as App[]);
  let games = $derived(
    allGames
      .filter((g) => g.installed && (cfg?.settings?.show_runtimes ? true : !g.is_tool))
      .sort((a, b) =>
        cfg?.settings?.sort === "recent"
          ? (b.last_played ?? 0) - (a.last_played ?? 0)
          : a.name.toLowerCase().localeCompare(b.name.toLowerCase()),
      ),
  );
  function catOf(a: App): string {
    if (a.category && Object.hasOwn(CATORDER, a.category)) return a.category; // a misspelled one would hide the tile
    const m = catalog.find((c) => c.id === a.id);
    if (m?.category) return m.category;
    if (a.id === "steam-bpm" || a.id === "heroic") return "games";
    if (a.id === "jellyfin") return "video";
    return "apps";
  }
  // One tile per id: a list that holds an id twice draws nothing at all (Svelte's keyed each
  // throws), so a hand-edited config or a library with a game twice left a whole rail empty (FE-19).
  const oncePerId = <T extends { id: string }>(xs: T[]): T[] => { const seen = new Set<string>(); return xs.filter((x) => !seen.has(x.id) && !!seen.add(x.id)); };
  let gameTiles = $derived<Tile[]>(oncePerId(games).map((g) => ({ kind: "game", id: g.id, cat: "games", game: g })));
  // The Media Library puts its own tile in (MEDIA_TILE): one of the user's with that id would be the same key twice.
  let appTiles = $derived<Tile[]>(oncePerId(apps).filter((a) => !(mediaAvail && a.id === "media-library")).map((a) => ({ kind: "app", id: a.id, cat: catOf(a), app: a })));
  let allTiles = $derived<Tile[]>(oncePerId([...gameTiles, ...appTiles]));
  let catId = $derived(CATEGORIES[catSel].id);
  // Home = pinned favorites first, then recents (games by last-played, apps by launch order),
  // filtered by the recents_show setting (games | apps | both), not already pinned.
  let recentTiles = $derived.by<Tile[]>(() => {
    const n = cfg?.settings?.dashboard_recents ?? 8;
    if (!n) return [];
    const show = cfg?.settings?.recents_show ?? "both";
    const recentGames =
      show === "apps" ? [] :
      gameTiles
        .filter((t) => t.kind === "game" && (t.game.last_played ?? 0) > 0 && !favorites.includes(t.id))
        .sort((a, b) => (b.kind === "game" ? b.game.last_played ?? 0 : 0) - (a.kind === "game" ? a.game.last_played ?? 0 : 0));
    const recentAppTiles =
      show === "games" ? [] :
      recentApps
        .map((id) => appTiles.find((t) => t.id === id))
        .filter((t): t is Tile => !!t && !favorites.includes(t.id));
    // interleave apps first (most recently launched) then games, capped
    return [...recentAppTiles, ...recentGames].slice(0, n);
  });
  // Synthetic first tile in Movies & TV when a media server is configured — opens the
  // in-app library browser instead of exec'ing anything (intercepted in launchTile).
  const MEDIA_TILE: Tile = {
    kind: "app", id: "media-library", cat: "video",
    app: { id: "media-library", name: "Media Library", icon: "🎞️", exec: [], accent: "#7b5cff", category: "video" },
  };
  let items = $derived.by<Tile[]>(() => {
    switch (catId) {
      // The Media Library tile is not in allTiles (it is injected into Movies & TV), so a pin on
      // it got a star and was saved, but never showed on Home (XF-15). It counts here too.
      case "dashboard": return [...allTiles, ...(mediaAvail ? [MEDIA_TILE] : [])].filter((t) => favorites.includes(t.id)).concat(recentTiles);
      case "games": return allTiles.filter((t) => t.cat === "games");
      case "video": return [...(mediaAvail ? [MEDIA_TILE] : []), ...appTiles.filter((t) => t.cat === "video")];
      case "music": return appTiles.filter((t) => t.cat === "music");
      case "apps": return appTiles.filter((t) => t.cat === "apps");
      default: return [];
    }
  });
  // hide rows that only apply to a current selection (custom size, bg color/image, custom volume)
  let visibleSettings = $derived(
    SETTING_DEFS.filter((d) => {
      if (d.type === "header") return true; // every section keeps ≥1 unconditional row
      const set = cfg?.settings; if (!set) return true;
      return d.visible?.(set, cfg?.appearance) ?? true;
    }),
  );
  // ---- library view mode (appearance.layout — rail | grid | grid-compact | list) ----
  // Rail stays the inline default; grid/list render via $lib/components. The page keeps
  // owning `focus` + input routing, so every input path (D-pad, stick, keyboard, wheel,
  // hold-repeat) works in every mode through the same moveItem/horiz below.
  let layout = $derived(normalizeLayout(cfg?.appearance?.layout));
  let gcols = $derived(gridColumns(layout, cfg?.settings?.grid_columns));
  let gridNav = $derived(catId !== "settings" && isGridLayout(layout)); // settings stays a column in every mode
  function setLayout(v: LayoutId) {
    if (!cfg) return;
    cfg.appearance.layout = v; // fine-grained mutate, same rationale as patchSettings
    api.saveAppearance($state.snapshot(cfg.appearance)).catch((e) => reportError("Couldn't save layout", e));
  }
  function cycleLayout() {
    const i = LAYOUT_MODES.findIndex((m) => m.id === layout);
    setLayout(LAYOUT_MODES[(i + 1) % LAYOUT_MODES.length].id);
  }
  let itemCount = $derived(catId === "settings" ? visibleSettings.length : items.length);
  // The cursor clamps to the live list length as a $derived (not a write-back $effect): when
  // the list shrinks under it (uninstall, filter change) every read sees the clamped index in
  // the same render pass — no second render, no effect re-entry risk. Writers set focusRaw.
  let focus = $derived(itemCount ? Math.min(focusRaw, itemCount - 1) : 0);
  // FE-5: the cursor follows the TILE when the list under it changes in place (the library scan
  // landing, recents reordering after a launch), so A never opens whatever slid into the slot:
  // Enter on Spotify in Home's recents used to leave the cursor on Netflix. A category switch
  // is not such a change (selectCategory places the cursor itself), and a tile that is gone
  // leaves the clamped index above. Two effects, in this order: re-find, then record.
  let focusedId: string | null = null;
  let focusedCat = "";
  $effect.pre(() => {
    const list = items, cat = catId;
    untrack(() => {
      // The top row stays the top row: that is where every list starts, not a tile anyone
      // picked (at boot the Games rail holds only Big Picture until the library lands).
      if (cat !== focusedCat || cat === "settings" || !focusedId || focus === 0) return;
      const i = list.findIndex((t) => t.id === focusedId);
      if (i >= 0 && i !== focus) focusRaw = i;
    });
  });
  $effect.pre(() => {
    focusedCat = catId;
    focusedId = catId === "settings" ? null : (items[focus]?.id ?? null);
  });
  // ---- windowed (virtualized) item rail ----
  // The rail translates so the focused row sits at the top of the clipped wrap, meaning only
  // ~[focus, focus + viewport-rows] can ever be on screen. Render just that slice — a small
  // margin above (upward-slide transition + the `near` fade) and a generous one below (covers a
  // 4K panel at the smallest UI scale, ~32 visible rows) — and preserve absolute row offsets
  // with a spacer, so each keypress costs O(window), not O(library). Art AND app-icon loading
  // key off the same window: a 1,000-game library no longer fires a fetch per game at mount.
  const WIN_ABOVE = 8, WIN_BELOW = 40;
  // Grid modes show gcols items per row, so the art window scales with the column count
  // (6 rows above / 14 below the focused row — covers a 4K compact grid). The rail keeps
  // the original 8/40 rows. Grid/list render all rows (content-visibility skips
  // offscreen paint); this window only bounds ART loading, same as the rail.
  // List mode scrolls freely (scrollIntoView "nearest"), so unlike the rail the focused row
  // can sit at the BOTTOM of the viewport — e.g. right after wrapping to the last item —
  // with a full screen of rows above it. The rail's 8-above margin would leave those rows
  // artless; match the 4K worst case (~32 visible rows) in both directions instead.
  const LIST_WIN = 32;
  let listNav = $derived(catId !== "settings" && layout === "list");
  let winAbove = $derived(gridNav ? gcols * 6 : listNav ? LIST_WIN : WIN_ABOVE);
  let winBelow = $derived(gridNav ? gcols * 14 : listNav ? Math.max(LIST_WIN, WIN_BELOW) : WIN_BELOW);
  let winRange = $derived(railWindow(items.length, focus, winAbove, winBelow));
  let winLo = $derived(winRange.lo);
  let winItems = $derived(items.slice(winRange.lo, winRange.hi));
  let scaleNum = $derived(
    cfg?.settings?.ui_scale === "custom"
      ? (cfg?.settings?.ui_scale_custom ?? 1.6)
      : (PRESET[cfg?.settings?.ui_scale ?? "medium"] ?? 1.6),
  );
  let settingsEditing = $state(false);
  // Theme: stamp data-theme on <html> whenever the setting changes; the base tokens in this
  // file's :global(:root) block plus src/lib/themes/themes.css do all the color work. Runs
  // with the default before cfg loads, so there is no unthemed flash.
  $effect(() => applyTheme(cfg?.settings?.theme));
  // Page background: an explicitly chosen background_color still wins; the stock default now
  // follows the theme's --surface-deep token instead, so OLED/Light/CRT/Deck recolor the page
  // without the user having to clear their background setting first.
  let pageBg = $derived.by(() => {
    const c = cfg?.settings?.background_color ?? "#05070b";
    return c === "#05070b" ? "var(--surface-deep)" : c;
  });

  // Background = a base (solid color or a custom image) plus an optional overlay: the
  // focused game's wide hero art, or a dominant-color gradient from the focused app's icon.
  let bgDefault = $derived<string>(cfg?.settings?.background_default ?? "color");
  let bgImageUrl = $state(""); // custom base image (data URL)
  // Debounce which item drives the background: swapping a fullscreen image on every
  // keypress while cycling fast is what tanked fps, so only update once focus settles.
  let settledFocus = $state(0);
  let bgTimer: ReturnType<typeof setTimeout> | undefined;
  $effect(() => {
    const f = focus; catSel; // track focus + category
    clearTimeout(bgTimer);
    bgTimer = setTimeout(() => { settledFocus = f; }, 150);
  });
  let overlay = $derived.by<{ kind: "art"; url: string } | { kind: "wash"; color: string } | null>(() => {
    if (catId === "settings") return null;
    const t = items[settledFocus];
    if (t?.kind === "game" && (cfg?.settings?.game_backgrounds ?? true)) {
      const u = heroes[t.game.id]; return u ? { kind: "art", url: u } : null;
    }
    if (t?.kind === "app") {
      const enabled = t.cat === "games"
        ? (cfg?.settings?.game_backgrounds ?? true)
        : (cfg?.settings?.app_backgrounds ?? true);
      if (!enabled) return null;
      const hero = t.app.art_hero && artUrl(t.app.art_hero);
      if (hero) return { kind: "art", url: hero };
      const c = iconColor[t.app.id]; return c ? { kind: "wash", color: c } : null;
    }
    return null;
  });
  let baseImageShown = $derived(bgDefault === "image" && !!bgImageUrl);
  let hasImagery = $derived(!!overlay || baseImageShown);
  let liveWallpaper = $derived(cfg?.settings?.live_wallpaper);

  // ---- synthesized navigation sounds (moved to $lib/sfx — reads the live settings) ----
  initSfx(() => ({ on: !!cfg?.settings?.sound, volume: cfg?.settings?.sound_volume ?? 0.6 }));

  function tileName(t: Tile) { return t.kind === "app" ? t.app.name : t.game.name; }
  function tileSource(tile: Tile) {
    if (tile.kind === "game") return gameSourceLabel(tile.game);
    if (tile.id === "media-library") return "Browse library";
    if (tile.id.startsWith("lutris:") || tile.app.exec[0] === "lutris") return "Lutris";
    if (tile.app.exec[0] === "BROWSER") return "Web app";
    if (tile.app.exec[0] === "flatpak") return "Flatpak";
    return "Application";
  }
  function slide(node: HTMLElement, index: number) {
    return {
      update(next: number) {
        node.classList.toggle("jump", Math.abs(next - index) > 2);
        index = next;
      },
    };
  }
  let lastNav = -Infinity;
  function navGate(repeat = true) {
    const now = performance.now();
    if (repeat && now - lastNav < 100) return false;
    lastNav = now;
    return true;
  }

  // Gamepad hold-to-repeat: gilrs emits one button_pressed per press (no auto-repeat like
  // the keyboard). Run the action once, then repeat while the direction is held.
  let heldCode = "";
  let heldDelay: ReturnType<typeof setTimeout> | undefined;
  /** Stick axes whose push woke the screen, and when (see the pad listener). */
  const stickWoke = new Map<string, { last: number; at: number }>();
  function holdStop() { clearTimeout(heldDelay); heldCode = ""; }
  function holdStart(code: string, fn: () => void) {
    holdStop();
    heldCode = code;
    const step = (delay: number) => {
      fn();
      if (heldCode === code) heldDelay = setTimeout(() => step(110), delay);
    };
    step(350);
  }
  // One-shot timers tracked so onMount cleanup can cancel any still pending — avoids reactive
  // state writes after the component is gone (matters under HMR / any future routing).
  const pendingTimers = new Set<ReturnType<typeof setTimeout>>();
  function later(fn: () => void, ms: number) {
    const t = setTimeout(() => { pendingTimers.delete(t); fn(); }, ms);
    pendingTimers.add(t);
    return t;
  }
  // The manifest's art path can go stale (Steam moved/GC'd its librarycache): drop the 404'd
  // URL so the styled name-tile fallback shows, and tombstone the id so loadArt doesn't loop.
  function artError(key: string) {
    artFailed.add(key);
    const rest = { ...art };
    delete rest[key];
    art = rest;
  }

  async function loadArt(g: Game) {
    // Keyed by the tile id (`steam:<appid>`, `lutris:<id>`): appids are only unique within Steam.
    const k = g.id;
    if (!art[k] && !artFailed.has(k)) {
      const p = g.art_box || g.art_header || g.art_hero;
      if (p) art = { ...art, [k]: artUrl(p) }; // local art: serve the file directly (no IPC)
    }
    // SteamGridDB fills a missing box: by appid for Steam, by exact title for other sources.
    // The key itself never reaches the webview — only whether one is set.
    if (!g.art_box && !gridBox[k] && cfg?.has_steamgriddb_key) {
      gridBox = { ...gridBox, [k]: true }; // one attempt per session, hit or miss
      try {
        const path = g.source === "steam" ? await api.gridArt(g.appid) : await api.gridArtFor(g.id);
        if (path) art = { ...art, [k]: artUrl(path) };
      } catch { /* SteamGridDB best-effort (no key / network) */ }
    }
    if (g.art_hero && !heroes[k]) heroes = { ...heroes, [k]: artUrl(g.art_hero) }; // hero bg: serve directly
  }

  // ---- navigation (XMB: left/right = category, up/down = item) ----
  // Entry focus for the current category: settings starts past its leading section header.
  const positions = new Map<string, string>();
  function selectCategory(index: number, reset = false) {
    if (items[focus]) positions.set(catId, items[focus].id);
    settingsEditing = false;
    catSel = index;
    const previous = reset ? undefined : positions.get(catId);
    focusRaw = catId === "settings" && visibleSettings[0]?.type === "header" ? 1
      : previous ? Math.max(0, items.findIndex(tile => tile.id === previous)) : 0;
  }
  function moveCat(d: number) {
    selectCategory((catSel + d + CATEGORIES.length) % CATEGORIES.length);
    sfxMove();
  }
  function moveItem(d: number) {
    settingsEditing = false;
    if (!itemCount) return;
    if (gridNav) {
      // 2D vertical move: wrap top<->bottom (the rail's modulo wrap, column-preserving).
      // Single-row grids return focus unchanged — no move, so no sfx blip.
      const next = gridMoveRow(focus, d, itemCount, gcols);
      if (next === focus) return;
      focusRaw = next; // focus is $derived (#72's clamp refactor) — writes go through focusRaw
      sfxMove();
      return;
    }
    let f = (focus + d + itemCount) % itemCount;
    if (catId === "settings") {
      // Skip section headers in the pressed direction (they occupy row slots but aren't rows).
      let guard = 0;
      while (visibleSettings[f]?.type === "header" && guard++ < itemCount) f = (f + d + itemCount) % itemCount;
    }
    if (f === focus) return; // 1-item wrap: same no-move/no-blip rule as the grid
    focusRaw = f;
    sfxMove();
  }
  function onWheel(e: WheelEvent) { e.preventDefault(); if (navGate()) moveItem(e.deltaY > 0 ? 1 : -1); }
  // Apply a partial settings change by MUTATING the reactive cfg.settings in place. Svelte 5
  // $state is fine-grained, so only the touched keys signal — this avoids the old cfg={...cfg}
  // full-rebuild that re-ran every derived (games re-sort, etc.) and re-fetched the background
  // image on every nudge. Only the patch is sent, so a save cannot undo a hand edit of another key.
  // Resolves once the save has landed (callers that need the backend to see the new value).
  function patchSettings(patch: Partial<Settings>): Promise<void> {
    if (!cfg) return Promise.resolve();
    Object.assign(cfg.settings, patch);
    return api.saveSettings(patch).catch((e) => reportError("Couldn't save settings", e));
  }
  // D-pad ◀▶ nudge on a numeric row: step by the row's meta, then its side effect (volume blip).
  function adjustSetting(d: NumDef, dir: number) {
    if (!cfg) return;
    setNum(d, d.get(cfg.settings) + dir * (d.adjustStep ?? d.step));
    d.adjusted?.();
  }
  function doAction(key: string) {
    holdStop(); // a held D-pad press that opens this modal must not keep auto-repeating behind it
    if (key === "addcustom") formOpen = true; // LauncherForm owns its drafts; mounting resets them
    else if (key === "overscan") overscanOpen = true; // OverscanCalibration owns its draft too
    else if (key === "help") helpOpen = true;
    else if (key === "power") openPower();
  }
  // numeric settings: also typeable via a real <input> while editing
  // Escape (and the pad's East) leave a settings field without saving it: the blur that ends
  // the edit fires `change`, which would otherwise save the very text being thrown away (FE-21).
  let discardingEdit = false;
  function discardEdit() {
    discardingEdit = true;
    try { (document.activeElement as HTMLElement | null)?.blur?.(); } finally { discardingEdit = false; }
    settingsEditing = false;
  }
  function setNum(d: NumDef, raw: number) {
    if (!cfg || discardingEdit || Number.isNaN(raw)) return;
    patchSettings(d.set(normalizeNum(d, raw)));
  }
  // text settings (background image path, search URL)
  function setText(d: TextDef, raw: string) {
    if (!cfg || discardingEdit) return;
    patchSettings(d.set(raw.trim()));
  }
  function onBgColor(e: Event) {
    patchSettings({ background_color: (e.target as HTMLInputElement).value });
  }
  function focusSelect(node: HTMLInputElement) { node.focus(); node.select(); }
  function isTyping() {
    const a = document.activeElement;
    return !!a && ["INPUT", "SELECT", "TEXTAREA"].includes(a.tagName);
  }
  function onAccentColor(e: Event) {
    const v = (e.target as HTMLInputElement).value;
    patchSettings({ accent: v });
    accent = v;
  }
  // horizontal: adjusts the focused numeric setting ONLY while editing; otherwise moves
  // within the grid row in grid modes — falling off the row's edge (or any non-grid mode)
  // switches category, so you can never get trapped in Settings OR in a grid.
  function horiz(dir: number) {
    const row = visibleSettings[focus];
    if (catId === "settings" && settingsEditing && row?.type === "num") { adjustSetting(row, dir); return; }
    settingsEditing = false;
    if (gridNav && itemCount) {
      const t = gridMoveCol(focus, dir, itemCount, gcols);
      if (t !== null) { focusRaw = t; sfxMove(); return; }
    }
    moveCat(dir);
  }
  function activate() {
    if (catId === "settings") {
      const row = visibleSettings[focus];
      if (!row || row.type === "header") return; // section label, not a setting
      if (row.type === "num" || row.type === "text") settingsEditing = !settingsEditing; // Enter toggles edit
      else if (row.type === "action") doAction(row.key);
      else cycleSetting(row);
      return;
    }
    const t = items[focus];
    if (t) { sfxEnter(); launchTile(t); }
  }
  // ---- media library (Jellyfin browse/play — MediaModal) ----
  // Browse state + drill-down flow live in MediaNav ($lib/medianav.svelte.ts); the page
  // keeps the page-level concerns it injects: errors, hold-repeat, and the play flow
  // (status toast + Now-Playing card).
  let mediaAvail = $state(false);
  const mediaNav = new MediaNav({
    onerror: reportError,
    holdstop: holdStop,
    onplay: playMedia,
  });
  function playMedia(id: string, name: string, startSecs?: number) {
    lastFilm = ++starts;
    status = startSecs ? `▶ ${name} (resuming)…` : `▶ ${name}…`;
    // The backend mints the per-LAUNCH key (media-<id>#<seq>) — keying the card on the
    // item id let a replay of the same item share a key, and the first instance's exit
    // then cleared the card of the one still playing.
    api.mediaPlay(id, name, startSecs)
      .then((key) => addNowCard({ id: key, kind: "app", name, category: "video" }))
      .catch((e) => reportError("Playback failed", e));
    later(() => (status = ""), 3500);
  }

  // The episode after the one that was just watched to its end: offered, never started by itself.
  let nextUp = $state<MediaItem | null>(null);
  // Whoever started something else since has moved on, and would find the question behind it an
  // evening later.
  let starts = 0, lastFilm = 0;
  function playNext() {
    const n = nextUp;
    nextUp = null;
    if (n) playMedia(n.id, n.name, rowStartSecs(n, false));
  }

  // Guide hold opens the overview; tap toggles Home / last owned foreground app.
  // Home is position 0, followed by live cards in the backend's most-recent-first order.
  let deckOpen = $state(false);
  let deckApps = $state<LiveApp[]>([]);
  let deckFocus = $state(0);
  let deckOnClose = $state(false); // Down from a card: its Close is selected
  let deckBusy = false;
  let deckGen = 0; // which overview a deck_list reply belongs to (XF-18)
  // An app's launcher icon/emoji for its card, matched by launch id then name (games show 🎮).
  function deckIcon(a: LiveApp): string {
    // Launch ids are `tileId#seq` ($lib/launchId) — match the tile id, then fall back to name.
    const tileId = a.id ? baseId(a.id) : undefined;
    const app = apps.find((x) => x.id === tileId) ?? apps.find((x) => x.name === a.name);
    return app?.icon ?? "🎮";
  }
  // An app that was still loading when the overview was opened came up over it. A press is meant
  // for that app then, not for the overview: the first tap only closed it unseen, and a hold did
  // nothing at all.
  function overviewCovered() { return deckOpen && !deckBusy && !document.hasFocus(); }
  async function openDeck() {
    if (deckOpen || deckBusy) return;
    // The overview takes over: a held direction stops here instead of moving the rail behind it,
    // and Now Playing's transport closes, or it stayed on top of the overview and took the
    // pointer while the pad worked the overview under it (XF-3, XF-4).
    holdStop();
    npOpen = false;
    deckBusy = true;
    deckGen++; // a refresh still out for an earlier overview is not for this one
    try {
      deckApps = await api.deckOpen(); // backend owns MRU ordering; do not sort by card index
      deckFocus = deckApps.length ? 1 : 0;
      deckOnClose = false;
      // Show Home even with no live cards. B/Guide dismisses via deck_cancel, which also
      // recovers stopped leaderless survivors that no longer have a card.
      deckOpen = true;
    } catch (e) { reportError("Couldn't open overview", e); }
    finally { deckBusy = false; }
  }
  // Dismiss restores the pre-open foreground app; selecting Home must NOT use this path.
  async function closeDeck() {
    if (!deckOpen || deckBusy) return;
    deckBusy = true;
    try {
      const restored = await api.deckCancel();
      if (!restored && deckApps.length) {
        reportError("Couldn't restore the previous app", "Choose a card or Home instead.");
        return;
      }
      deckOpen = false;
    } catch (e) { reportError("Couldn't dismiss overview", e); }
    finally { deckBusy = false; }
  }
  function deckMove(d: number) { deckFocus = clamp(deckFocus + d, 0, deckApps.length); deckOnClose = false; }
  /** Down goes to the card's Close, up back to the card. Home has none. */
  function deckRow(d: number) { deckOnClose = d > 0 && deckFocus > 0; }
  async function deckSelect(index = deckFocus) {
    if (!deckOpen || deckBusy) return;
    const a = index === 0 ? null : deckApps[index - 1];
    if (index > 0 && !a) return;
    deckBusy = true;
    try {
      if (a) await api.deckShow(a.group, a.window);
      else { await api.deckHome(); goHome(); }
      deckOpen = false;
    } catch (e) { reportError(a ? "Couldn't open app" : "Couldn't go Home", e); }
    finally { deckBusy = false; }
  }
  async function deckKill(index = deckFocus) {
    const a = index === 0 ? null : deckApps[index - 1];
    if (!deckOpen || deckBusy || !a) return; // Home cannot be closed
    deckBusy = true;
    try {
      await api.deckClose(a.group, a.window);
      deckApps = deckApps.filter((x) => cardKey(x) !== cardKey(a));
      deckFocus = clamp(index, 0, deckApps.length);
      deckOnClose = false; // or the next press would close the app that took its place
    } catch (e) {
      // Keep the card on failure: silently dropping it would claim a close that never happened.
      reportError("Couldn't close app", e);
    } finally { deckBusy = false; }
  }
  // Posters for the rows around the focus (windowed like the game rail's art loading).
  // Stays in the page: $effect needs a component root and artUrl is page-local.
  $effect(() => {
    if (!mediaNav.open || !mediaNav.view) return;
    const win = mediaNav.view.rows.slice(Math.max(0, mediaNav.focus - 4), mediaNav.focus + 14);
    for (const r of win) {
      if (mediaNav.posters[r.id] !== undefined) continue;
      mediaNav.posters[r.id] = ""; // inflight marker (renders the fallback glyph meanwhile)
      api.mediaPoster(r.id)
        .then((p) => { if (p) mediaNav.posters = { ...mediaNav.posters, [r.id]: artUrl(p) }; })
        .catch(() => {});
    }
  });

  // One launch at a time: a held/bounced button (or two input paths reacting to the same
  // press) fired launchTile several times per press on the couch box, and every repeat was
  // a fresh steam:// / spawn. The backend dedupes Steam games too; this keeps commands honest.
  // Launch ids whose exit came before their launch had answered: a command that ends at once, or
  // a single-instance app's helper. Its card was added after its only exit event and stayed for
  // good (XF-19). Ids are unique per launch, so a kept id never matches a later one.
  const exitedEarly = new Set<string>();
  function exitedBeforeCard(id: string) {
    exitedEarly.add(id);
    if (exitedEarly.size > 50) exitedEarly.delete(exitedEarly.values().next().value as string);
  }
  /** Put a launch's card up front, unless it has already exited. */
  function addNowCard(card: NowEntry) {
    if (exitedEarly.delete(card.id)) return;
    nowList = launched(card, nowList);
  }
  let launchBusy = false;
  async function launchTile(t: Tile) {
    if (t.kind === "app" && t.app.id === "media-library") { mediaNav.openLibrary(); return; }
    if (launchBusy) return;
    starts++; launchBusy = true;
    const settled = new Promise<void>((r) => later(r, 1500));
    const name = t.kind === "game" ? t.game.name : t.app.name;
    // A UNIQUE per-launch id (not the tile id) — see $lib/launchId for the format contract.
    // The backend passes this straight back as the exit key; the tile id stays the
    // favorites/recents key.
    const id = mintLaunchId(t.id);
    try {
      const category = t.kind === "game" ? "games" : catOf(t.app);
      if (t.kind === "game") {
        status = `▶ Launching ${name}…`;
        if (t.game.launch.kind === "steam") await api.launchGame(t.game.appid, name, id);
        else await api.launchLibraryGame(t.game.id, name, id);
      }
      else {
        status = `▶ ${name}…`;
        await api.launchCommand(t.app.exec, name, id);
        recordRecentApp(t.app.id);
      }
      addNowCard({ id, kind: t.kind, name, category });
    } catch (e) {
      // A toast that goes away, in the error colour: the status line kept "launch error: ..." on
      // screen until something replaced it (FE-10). The backend's reason is part of it.
      status = "";
      reportError(`Couldn't start ${name}: ${String(e).slice(0, 140)}`, e);
      return;
    } finally {
      // Not before the backend is done: it waits for a game that is still closing, and a second
      // press meanwhile started it twice.
      settled.then(() => (launchBusy = false));
    }
    later(() => (status = ""), 3500);
  }
  function recordRecentApp(id: string) {
    recentApps = [id, ...recentApps.filter((x) => x !== id)].slice(0, 20);
    api.addRecentApp(id).catch((e) => reportError("Couldn't save recents", e));
  }
  function gotoSettings() { selectCategory(CATEGORIES.findIndex((c) => c.id === "settings"), true); }
  function goHome() { selectCategory(CATEGORIES.findIndex((c) => c.id === "dashboard"), true); }

  // ---- in-app info panel (games + apps) ----
  let infoOpen = $state(false);
  let helpOpen = $state(false); // controls reference (the old footer hint wall)
  let infoTile = $state<Tile | null>(null);
  // Pad focus across the sheet's buttons (pad audit D4: they were mouse-only, and Steam
  // properties is the main reason to open info on a game). 0 = Launch, 1 = Steam properties
  // (Steam games) or the streaming enhancement (web apps).
  let infoFocus = $state(0);
  // Steam properties exists only for Steam games (Lutris/Heroic imports have no appid in Steam).
  const infoIsSteam = $derived(infoTile?.kind === "game" && infoTile.game.source === "steam");
  const infoCanEnhance = $derived(infoTile?.kind === "app" && canEnhance(infoTile.app, infoTile.cat));
  const infoEnhancement = $derived(apps.find((a) => a.id === infoTile?.id)?.enhancement ?? "off");
  function cycleEnhancement() {
    const id = infoTile?.id;
    if (!id) return;
    const mode = nextEnhancement(infoEnhancement);
    saveApps(apps.map((a) => (a.id === id ? { ...a, enhancement: mode } : a)), () => api.setEnhancement(id, mode));
  }
  // Would the choice do anything on this display and machine? Said here, before the launch.
  let infoBlocker = $state<string | null>(null);
  $effect(() => {
    if (!infoOpen || !infoCanEnhance || infoEnhancement === "off") return;
    let current = true;
    api.enhancementBlocker(infoEnhancement)
      .then((why) => { if (current) infoBlocker = why; })
      .catch((e) => console.debug("[omnideck] enhancementBlocker failed", e));
    return () => { current = false; };
  });
  // Any app tile in the config can be removed from here (FE-16): a custom launcher with a typo
  // used to stay until config.toml was edited by hand, since the catalog lists built-ins only.
  // Not the Media Library tile, which comes from the server settings, not from the apps list.
  const infoCanRemove = $derived(infoTile?.kind === "app" && apps.some((a) => a.id === infoTile?.id));
  const infoButtons = $derived(1 + [infoIsSteam, infoCanEnhance, infoCanRemove].filter(Boolean).length);
  function showInfo() { holdStop(); if (catId === "settings") return; const t = items[focus]; if (t) { infoTile = t; infoFocus = 0; infoOpen = true; } }
  function infoMove(d: number) { infoFocus = clamp(infoFocus + d, 0, infoButtons - 1); }
  function infoLaunch() { const t = infoTile; infoOpen = false; if (t) launchTile(t); }
  function infoProperties() {
    if (infoTile?.kind === "game" && infoTile.game.source === "steam") api.gameProperties(infoTile.game.appid).catch((e) => reportError("Couldn't open Steam properties", e));
  }
  function infoRemove() {
    const t = infoTile;
    if (t?.kind !== "app") return;
    infoOpen = false;
    confirmAct = { key: "remove", label: `Remove ${t.app.name}`, id: t.app.id };
  }
  function infoActivate() {
    holdStop();
    if (infoFocus === 1 && infoIsSteam) infoProperties();
    else if (infoFocus === 1 && infoCanEnhance) cycleEnhancement();
    else if (infoFocus > 0 && infoCanRemove) infoRemove(); // the last button
    else infoLaunch();
  }
  function appSource(a: App): string {
    const e = a.exec;
    if (a.id === MEDIA_TILE.id) return "Your media server"; // opens here, it has no command
    if (e[0] === "flatpak") return "Flatpak · " + (e[2] ?? "");
    if (e[0] === "BROWSER") { const u = webUrl(a); return "Web app · " + (u ? (iconDomainText(u)) : "browser"); }
    return "Command · " + e.join(" ");
  }
  function iconDomainText(url: string): string {
    return url.replace(/^--app=/, "").replace(/^https?:\/\//, "").split("/")[0];
  }
  function fmtPlayed(ts?: number): string {
    if (!ts) return "never";
    const d = new Date(ts * 1000);
    return d.toLocaleDateString([], { year: "numeric", month: "short", day: "numeric" });
  }
  // Advance a cycle row to its next state (the per-row logic lives in the def's `cycle`).
  function cycleSetting(d: CycleDef) {
    if (!cfg) return;
    if (d.key === "layout") { cycleLayout(); return; } // appearance.layout — its own save path
    const patch = d.cycle(cfg.settings);
    const saved = patchSettings(patch);
    if (patch.accent) accent = patch.accent;
    // Site icons just turned on: once the backend can see the setting, forget the "no icon"
    // answers it gave while fetching was off and let the icon effects ask again.
    if (patch.fetch_remote_icons) saved.then(() => { iconTried.clear(); iconEpoch++; });
  }
  // Mouse click on a settings row (headers aren't rendered as buttons, so they never get here).
  function settingRowClick(d: SettingDef, i: number) {
    focusRaw = i; // focus is $derived (#72's clamp refactor) — writes go through focusRaw
    if (d.type === "num" || d.type === "text") settingsEditing = !settingsEditing;
    else if (d.type === "action") doAction(d.key);
    else if (d.type === "cycle") cycleSetting(d);
  }

  function isFav(id: string) { return favorites.includes(id); }
  function favCurrent() {
    if (catId === "settings") return;
    const t = items[focus]; if (!t) return;
    const on = !isFav(t.id);
    favorites = on ? [...favorites, t.id] : favorites.filter((x) => x !== t.id);
    api.setFavorite(t.id, on).catch((e) => reportError("Couldn't save favorites", e));
  }

  // ---- add-apps catalog ----
  // ---- power menu · confirm · custom-launcher form ----
  let powerOpen = $state(false);
  let powerFocus = $state(0);
  /** A pending confirm: a power action, or `remove` of the app tile `id` (info sheet).
   *  `busy`: said yes, and what is open is being closed first, which can take some seconds.
   *  `saving`: these take longer, because they still save. */
  let confirmAct = $state<{ key: string; label: string; id?: string; open?: string[]; busy?: boolean; saving?: string[] } | null>(null);
  let saveFocus = $state(0); // "Keep waiting" | "Don't wait"
  let confirmTimer: ReturnType<typeof setTimeout> | undefined;
  let formOpen = $state(false); // custom-launcher form ($lib/LauncherForm.svelte owns the fields)
  const powerLabel = (p: (typeof POWER)[number]) => (p.key === "exit" && inSession ? "Log out" : p.label);
  function openPower() { holdStop(); powerOpen = true; powerFocus = 0; }
  function powerMove(d: number) { powerFocus = clamp(powerFocus + d, 0, POWER.length - 1); }
  function powerActivate() {
    holdStop(); // stop any in-progress hold-repeat when moving to the confirm/exit step
    const key = POWER[powerFocus].key;
    powerOpen = false;
    // Exit is the row the menu opens on, so it needs the confirm step too: without it a double
    // tap on the Power tile ended the session.
    if (key === "suspend") api.powerAction("suspend").catch((e) => reportError("Suspend failed", e));
    else {
      confirmAct = { key, label: powerLabel(POWER[powerFocus]) };
      // A game can wait behind Home, unsaved and out of sight.
      api.deckList().then((open) => { if (confirmAct?.key === key) confirmAct.open = open.map((a) => a.name); }).catch(() => {});
    }
  }
  function doConfirm() {
    if (!confirmAct || confirmAct.busy) return;
    const act = confirmAct;
    if (act.key === "remove") {
      const id = act.id;
      if (id) saveApps(apps.filter((a) => a.id !== id), () => api.removeApp(id));
      confirmAct = null;
      return;
    }
    act.busy = true;
    const close = () => { if (confirmAct === act) confirmAct = null; };
    (act.key === "exit" ? api.quit() : api.powerAction(act.key))
      .catch((e) => { reportError(act.key === "exit" ? "Couldn't exit" : "Power action failed", e); close(); });
    // It stays up until the session ends, so that no further press lands on Home. A `systemctl`
    // that hangs must not leave a dialog that cannot be closed, though.
    closeConfirmIn(20_000);
  }
  function closeConfirmIn(ms: number) {
    const act = confirmAct;
    clearTimeout(confirmTimer);
    confirmTimer = setTimeout(() => { if (confirmAct === act) confirmAct = null; }, ms);
  }
  /** The end of the session waits for a save, for a minute at most. */
  function stillSaving(names: string[]) {
    if (!confirmAct?.busy) return;
    confirmAct.saving = names;
    saveMove(0); // the one that loses nothing: who waits presses ✕ again
    closeConfirmIn(75_000);
  }
  /** One mark for the keyboard, the pad and the mouse: a button that Tab went to lets go of the
   *  focus, or Enter would press that one while the other is marked. */
  function saveMove(to: number) {
    saveFocus = to;
    if (document.activeElement instanceof HTMLButtonElement) document.activeElement.blur();
  }
  function saveActivate() {
    if (!confirmAct || saveFocus === 0) return;
    confirmAct.saving = confirmAct.open = undefined;
    api.stopWaiting().catch(() => {});
    closeConfirmIn(20_000);
  }
  function cancelConfirm() {
    if (!confirmAct?.busy) confirmAct = null;
  }
  // Show the change at once, then what the file really holds after it: tiles added by hand, or
  // another id for this one. Only the last of several quick changes may do that.
  let appsSave = 0;
  async function saveApps(shown: App[], save: () => Promise<App[]>) {
    if (!cfg) return;
    // Mutate in place like every other cfg writer (patchSettings, setLayout): replacing the
    // whole object makes a FRESH $state proxy, so any in-flight closure holding the old
    // cfg.settings (a pending patchSettings .catch) would write to a detached object and
    // silently lose the setting — and the wholesale swap re-runs every cfg-derived.
    cfg.apps = shown;
    const mine = ++appsSave;
    try {
      const saved = await save();
      if (mine === appsSave) cfg.apps = saved;
    } catch (e) { reportError("Couldn't save apps", e); }
  }
  // LauncherForm hands back the built App; the page owns persistence and the collision toast.
  function addLauncher(app: App, collided: boolean) {
    if (!cfg) { formOpen = false; return; }
    saveApps([...apps, app], () => api.addApp(app));
    if (collided) { status = `Added "${app.name}" (a similar name already existed)`; later(() => (status = ""), 3000); }
    formOpen = false;
  }

  let catalogOpen = $state(false);
  let catFocusRaw = $state(0); // raw cursor — read via the clamped `catFocus` $derived below
  let catQuery = $state("");
  let catSort = $state<"group" | "alpha">("group");
  let displayedCatalog = $derived.by(() => {
    const base = catSort === "alpha" ? [...catalog].sort((a, b) => a.name.localeCompare(b.name)) : sortedCatalog;
    const q = catQuery.trim().toLowerCase();
    return q ? base.filter((c) => c.name.toLowerCase().includes(q)) : base;
  });
  // clamped like `focus` above: typing in the filter shrinks displayedCatalog under the cursor
  let catFocus = $derived(Math.min(catFocusRaw, Math.max(0, displayedCatalog.length - 1)));

  // ---- global search (games + apps, with a web-search fallback) ----
  let searchOpen = $state(false);
  let searchQuery = $state("");
  let searchFocusRaw = $state(0); // raw cursor — read via the clamped `searchFocus` $derived below
  let searchResults = $derived.by(() => {
    const q = searchQuery.trim().toLowerCase();
    if (!q) return [] as Tile[];
    return allTiles
      .filter((t) => (t.kind === "game" ? t.game.name : t.app.name).toLowerCase().includes(q))
      .slice(0, 40);
  });
  // Clamped like `focus` and `catFocus`: typing narrows searchResults under the cursor, and an
  // unclamped stale index made A fall through to the web-search row (launching a browser)
  // instead of the game visibly highlighted. length (not length-1) is valid: the web-search row.
  // XF-13: the web row is selected only when it was picked on purpose (moved or pointed onto) or
  // nothing local matches. Clamping to `length` alone made a narrower query land the cursor on it
  // by itself: "e", down twice, "lden" left ELDEN RING the only match and Enter opened a browser.
  let searchWeb = $state(false);
  let searchFocus = $derived(searchWeb || !searchResults.length ? searchResults.length : Math.min(searchFocusRaw, searchResults.length - 1));
  function openSearch() { holdStop(); searchOpen = true; searchQuery = ""; searchFocusRaw = 0; searchWeb = false; oskFocus = 0; oskDim = false; }
  // With nothing to search yet the web row is the only row, so being on it then is no choice.
  function searchPick(i: number) { searchFocusRaw = i; searchWeb = searchResults.length > 0 && i >= searchResults.length; }
  // The picked row stays in view while the query changes: a web row picked on purpose stays
  // picked as more letters narrow the list, and it sat below the visible part then.
  $effect(() => {
    if (!searchOpen) return;
    const at = searchFocus;
    void searchQuery;
    document.querySelector(`[data-sr="${at}"]`)?.scrollIntoView({ block: "nearest" });
  });
  function searchMove(d: number) {
    searchPick(clamp(searchFocus + d, 0, searchResults.length)); // last index = web-search row
    queueMicrotask(() => document.querySelector(`[data-sr="${searchFocus}"]`)?.scrollIntoView({ block: "nearest" }));
  }
  function webSearch() {
    if (!searchQuery.trim()) return;
    let prov = cfg?.settings?.search_provider || "https://duckduckgo.com/?q=";
    if (!/^https?:\/\//i.test(prov)) prov = "https://duckduckgo.com/?q="; // ignore a non-URL provider (safety + UX)
    api.launchCommand(["BROWSER", prov + encodeURIComponent(searchQuery)], "Search").catch((e) => reportError("Search failed", e));
    searchOpen = false;
    status = `🔎 ${searchQuery}`;
    later(() => (status = ""), 2500);
  }
  function searchActivate() {
    if (searchFocus < searchResults.length) { searchOpen = false; launchTile(searchResults[searchFocus]); }
    else webSearch();
  }

  // ---- on-screen keyboard (layout in $lib/osk.ts; rendered by SearchModal) ----
  let oskFocus = $state(0);
  let oskDim = $state(false); // recede while a physical keyboard is typing; back on D-pad use
  function oskMove(dx: number, dy: number) {
    const rows = OSK_ROWS.length;
    const col = ((oskFocus % OSK_COLS) + dx + OSK_COLS) % OSK_COLS;
    const row = (Math.floor(oskFocus / OSK_COLS) + dy + rows) % rows;
    oskFocus = row * OSK_COLS + col;
  }
  function oskPress(k: string) {
    if (k === "␣") searchQuery += " ";
    else if (k === "⌫") searchQuery = searchQuery.slice(0, -1);
    else if (k === "✕") searchQuery = "";
    else if (k === "⏎") searchActivate();
    else searchQuery += k;
  }
  function toggleCatalog() { holdStop(); catalogOpen = !catalogOpen; catFocusRaw = 0; }
  function catMove(d: number) { catFocusRaw = clamp(catFocus + d, 0, displayedCatalog.length - 1); queueMicrotask(() => document.querySelector(`[data-cat="${catFocus}"]`)?.scrollIntoView({ block: "nearest" })); }
  function isAdded(id: string) { return apps.some((a) => a.id === id); }
  function catToggle(i: number) {
    const e = displayedCatalog[i]; if (!e) return;
    // Removing asks first, like Remove on the info sheet: one stray press took the tile away, and
    // with it whatever was changed on it (adding gives back only the catalog's version). The
    // list stays open under the question.
    if (isAdded(e.id)) { holdStop(); confirmAct = { key: "remove", label: `Remove ${e.name}`, id: e.id }; }
    else saveApps([...apps, e], () => api.addApp(e));
  }

  // ---- first-run wizard ----
  let wizardActive = $state(false);
  let wizardStep = $state(0);
  function finishWizard() { wizardActive = false; patchSettings({ onboarded: true }); }
  function wizardNext() { if (wizardStep >= 2) finishWizard(); else wizardStep++; }
  function wizardPrev() { if (wizardStep > 0) wizardStep--; }
  function wizardAccent(dir: number) { if (!cfg) return; const c = ACCENTS.indexOf(cfg.settings.accent ?? "#4cc2ff"); const a = ACCENTS[((c < 0 ? 0 : c) + (dir > 0 ? 1 : ACCENTS.length - 1)) % ACCENTS.length]; patchSettings({ accent: a }); accent = a; }

  // ---- TV overscan calibration (settings action; the component owns the draft value) ----
  // While open, `overscanPreview` overrides the saved inset so the WHOLE UI resizes live as
  // the user adjusts; confirm persists it, cancel just drops the preview (reverts).
  let overscanOpen = $state(false);
  let overscanPreview = $state<number | null>(null);
  let overscanCal = $state<ReturnType<typeof OverscanCalibration> | null>(null); // bind:this — roster forwards input into it
  let launcherForm = $state<ReturnType<typeof LauncherForm> | null>(null); // bind:this — roster forwards pad input into the form
  let overscanPct = $derived(overscanPreview ?? cfg?.settings?.overscan_pct ?? 0);
  function overscanDone(pct: number | null) { // null = cancel
    overscanOpen = false;
    overscanPreview = null;
    if (pct != null) patchSettings({ overscan_pct: pct });
  }

  // ---- Unified input router (review #10) ----------------------------------------------------
  // One ordered roster of overlay controllers. The router walks the list and the FIRST open
  // overlay consumes the event — keyboard, gamepad buttons, and stick axes all share this single
  // ordering (previously three hand-maintained ladders that each hardcoded the list). Adding an
  // overlay = one entry here. Order is stacking order: info/help render on top of the menus they
  // can be opened over, so they come first; deck/wizard preempt everything.
  type Overlay = {
    open: () => boolean;
    key: (e: KeyboardEvent) => void; // keyboard, when this overlay is topmost
    pad: (code: string) => void; // gamepad button_pressed, when this overlay is topmost
    stickY?: (d: number) => void; // vertical-stick row move; omitted = overlay swallows the axis
    stickX?: (d: number) => void; // horizontal stick; omitted = swallowed (only the deck uses it)
    allowHelp?: boolean; // "?" / F1 still opens Help on top of this overlay
  };
  const OVERLAYS: Overlay[] = [
    {
      // TV overscan calibration: preempts everything (it repaints the whole screen). The
      // component owns the draft; this entry only forwards input — D-pad/stick up/right
      // grow the inset, down/left shrink, A/Enter save, B/Esc cancel.
      open: () => overscanOpen,
      key: (e) => overscanCal?.onkey(e),
      pad: (c) => {
        const d = { DPadUp: 1, DPadRight: 1, DPadDown: -1, DPadLeft: -1 }[c];
        if (d) holdStart(c, () => overscanCal?.nudge(d));
        else if (c === "South") overscanCal?.confirm();
        else if (c === "East") overscanCal?.cancel();
      },
      stickY: (d) => overscanCal?.nudge(-d), // page "down" (+1) = shrink
      stickX: (d) => overscanCal?.nudge(d),
    },
    {
      // Overview still opening (the backend hides the apps first, which can take a moment): its
      // input is nobody's, or A launched the tile under it (XF-4).
      open: () => deckBusy && !deckOpen,
      key: (e) => e.preventDefault(),
      pad: () => {},
    },
    {
      // Overview: Home (0) + MRU app cards. Left/right select; Enter/A opens; Down, then Enter/A
      // closes, as Delete/Select does at once; Esc/B/Guide dismisses to prior foreground.
      open: () => deckOpen,
      key: (e) => {
        if (["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Enter", "Delete", "Backspace", "Escape"].includes(e.key)) e.preventDefault();
        if (e.key === "ArrowLeft") deckMove(-1);
        else if (e.key === "ArrowRight") deckMove(1);
        else if (e.key === "ArrowUp") deckRow(-1);
        else if (e.key === "ArrowDown") deckRow(1);
        else if (e.key === "Enter" || e.key === "Delete" || e.key === "Backspace") {
          // The card of the focused button: Tab moves the focus without moving the selection, so
          // the selection alone opened or closed the card Tab had left (XF-11). Enter on a
          // keyboard-focused Close must not also open its card.
          const el = e.target as HTMLElement | null;
          const close = el?.closest<HTMLElement>("[data-deck-close]");
          const open = el?.closest<HTMLElement>("[data-deck]");
          const card = close ? Number(close.dataset.deckClose) : open ? Number(open.dataset.deck) : deckFocus;
          if (e.key === "Enter" && !close && (open || !deckOnClose)) deckSelect(card); else deckKill(card);
        }
        else if (e.key === "Escape") closeDeck();
      },
      pad: (c) => {
        if (c === "DPadLeft") holdStart(c, () => deckMove(-1));
        else if (c === "DPadRight") holdStart(c, () => deckMove(1));
        else if (c === "DPadDown") deckRow(1);
        else if (c === "DPadUp") deckRow(-1);
        else if (c === "South" || c === "West") { if (deckOnClose) deckKill(); else deckSelect(); }
        else if (c === "Select") deckKill();
        else if (c === "East" || c === "Start") closeDeck();
      },
      stickX: (d) => deckMove(d), // the card row
      stickY: (d) => deckRow(d), // a card and its Close
    },
    {
      // Now Playing transport (bcfeb03): L/R across the actions, A/Enter activates, B/Esc
      // closes. Sits right after the deck, matching the pre-roster handler's precedence.
      open: () => npOpen,
      key: (e) => {
        if (e.key === "ArrowLeft") npMove(-1);
        else if (e.key === "ArrowRight") npMove(1);
        else if (e.key === "ArrowUp") npCardMove(-1);
        else if (e.key === "ArrowDown") npCardMove(1);
        else if (e.key === "Enter") npActivate();
        else if (e.key === "Escape") npOpen = false;
      },
      pad: (c) => {
        if (c === "DPadLeft") holdStart(c, () => npMove(-1));
        else if (c === "DPadRight") holdStart(c, () => npMove(1));
        else if (c === "DPadUp") npCardMove(-1);
        else if (c === "DPadDown") npCardMove(1);
        else if (c === "South") npActivate();
        else if (c === "East" || c === "Start") npOpen = false;
      },
      stickX: (d) => npMove(d), // horizontal action row
      stickY: (d) => npCardMove(d), // the other cards
    },
    {
      // First-run wizard
      open: () => wizardActive,
      key: (e) => {
        if (e.key === "Enter") wizardNext();
        else if (e.key === "Escape") wizardPrev();
        else if (e.key === "ArrowLeft" && wizardStep === 1) wizardAccent(-1);
        else if (e.key === "ArrowRight" && wizardStep === 1) wizardAccent(1);
      },
      pad: (c) => {
        if (c === "South") wizardNext();
        else if (c === "East") wizardPrev();
        else if (c === "DPadLeft" && wizardStep === 1) wizardAccent(-1);
        else if (c === "DPadRight" && wizardStep === 1) wizardAccent(1);
      },
    },
    {
      // Tile info sheet — arrows pick Launch / the second button, A/Enter runs it, B/Esc/I close
      open: () => infoOpen,
      key: (e) => {
        if (e.key === "ArrowLeft" || e.key === "ArrowUp") infoMove(-1);
        else if (e.key === "ArrowRight" || e.key === "ArrowDown") infoMove(1);
        else if (e.key === "Enter") infoActivate();
        else if (e.key === "Escape" || e.key === "i" || e.key === "I") infoOpen = false;
      },
      pad: (c) => {
        if (c === "DPadLeft" || c === "DPadUp") infoMove(-1);
        else if (c === "DPadRight" || c === "DPadDown") infoMove(1);
        else if (c === "South") infoActivate();
        else if (c === "East" || c === "RightTrigger") infoOpen = false;
      },
      stickX: infoMove,
      stickY: infoMove,
    },
    {
      // Help sheet
      open: () => helpOpen,
      key: (e) => { if (e.key === "Escape" || e.key === "Enter" || e.key === "?" || e.key === "F1") helpOpen = false; },
      pad: (c) => { if (c === "East" || c === "South") helpOpen = false; },
    },
    {
      // Custom-launcher form: native inputs handle typing (keyboard); the pad moves
      // between fields, activates the buttons / cycles the category, and backs out with
      // East — the form is reachable FROM the pad, so it must be drivable BY one.
      open: () => formOpen,
      key: (e) => { if (e.key === "Escape") formOpen = false; },
      pad: (c) => {
        if (c === "East") formOpen = false;
        else if (c === "DPadUp") launcherForm?.padMove(-1);
        else if (c === "DPadDown") launcherForm?.padMove(1);
        else if (c === "South") launcherForm?.padActivate();
      },
      stickY: (d) => launcherForm?.padMove(d),
      allowHelp: true,
    },
    {
      // Next episode
      open: () => !!nextUp,
      key: (e) => { if (e.key === "Enter") playNext(); else if (e.key === "Escape") nextUp = null; },
      pad: (c) => { if (c === "South") playNext(); else if (c === "East") nextUp = null; },
      allowHelp: true,
    },
    {
      // The session ends, and something is still saving
      open: () => !!confirmAct?.saving,
      key: (e) => {
        if (e.key === "ArrowLeft" || e.key === "ArrowUp") saveMove(0);
        else if (e.key === "ArrowRight" || e.key === "ArrowDown") saveMove(1);
        else if (e.key === "Enter") saveActivate();
      },
      pad: (c) => {
        if (c === "DPadLeft" || c === "DPadUp") saveMove(0);
        else if (c === "DPadRight" || c === "DPadDown") saveMove(1);
        else if (c === "South") saveActivate();
      },
      stickX: (d) => saveMove(d > 0 ? 1 : 0),
      stickY: (d) => saveMove(d > 0 ? 1 : 0),
    },
    {
      // Power confirm dialog
      open: () => !!confirmAct,
      key: (e) => { if (e.key === "Enter") doConfirm(); else if (e.key === "Escape") cancelConfirm(); },
      pad: (c) => { if (c === "South") doConfirm(); else if (c === "East") cancelConfirm(); },
      allowHelp: true,
    },
    {
      // Power menu
      open: () => powerOpen,
      key: (e) => {
        if (e.key === "ArrowUp") powerMove(-1);
        else if (e.key === "ArrowDown") powerMove(1);
        else if (e.key === "Enter") powerActivate();
        else if (e.key === "Escape") powerOpen = false;
      },
      pad: (c) => {
        if (c === "DPadUp") holdStart(c, () => powerMove(-1));
        else if (c === "DPadDown") holdStart(c, () => powerMove(1));
        else if (c === "South") powerActivate();
        else if (c === "East") powerOpen = false;
      },
      stickY: powerMove,
      allowHelp: true,
    },
    {
      // Media library
      open: () => mediaNav.open,
      key: (e) => {
        if (e.key === "ArrowUp") mediaNav.move(-1);
        else if (e.key === "ArrowDown") mediaNav.move(1);
        else if (e.key === "Enter") mediaNav.activate();
        else if (e.key === "w" || e.key === "W") mediaNav.toggleWatched();
        else if (e.key === "Escape" || e.key === "Backspace") mediaNav.back();
      },
      pad: (c) => {
        if (c === "DPadUp") holdStart(c, () => mediaNav.move(-1));
        else if (c === "DPadDown") holdStart(c, () => mediaNav.move(1));
        else if (c === "South") mediaNav.activate();
        else if (c === "West") mediaNav.toggleWatched(); // no hold-repeat: it's a toggle
        else if (c === "East") mediaNav.back();
      },
      stickY: (d: number) => mediaNav.move(d),
      allowHelp: true,
    },
    {
      // Search: D-pad drives the on-screen keyboard; bumpers move the result selection.
      open: () => searchOpen,
      key: (e) => {
        if (e.key === "ArrowUp") searchMove(-1);
        else if (e.key === "ArrowDown") searchMove(1);
        else if (e.key === "Enter") searchActivate();
        else if (e.key === "Escape") { if (searchQuery) searchQuery = ""; else searchOpen = false; }
        else if (e.key === "Backspace") { searchQuery = searchQuery.slice(0, -1); oskDim = true; }
        // preventDefault so Space can't ALSO natively re-activate a mouse-focused result row
        else if (e.key.length === 1 && /^[\w .\-]$/.test(e.key)) { e.preventDefault(); searchQuery += e.key; oskDim = true; }
      },
      pad: (c) => {
        if (["DPadUp", "DPadDown", "DPadLeft", "DPadRight", "South"].includes(c)) oskDim = false;
        if (c === "DPadUp") holdStart(c, () => oskMove(0, -1));
        else if (c === "DPadDown") holdStart(c, () => oskMove(0, 1));
        else if (c === "DPadLeft") holdStart(c, () => oskMove(-1, 0));
        else if (c === "DPadRight") holdStart(c, () => oskMove(1, 0));
        else if (c === "South") oskPress(OSK_FLAT[oskFocus]);
        else if (c === "LeftTrigger") searchMove(-1);
        else if (c === "RightTrigger") searchMove(1);
        else if (c === "West") searchQuery = searchQuery.slice(0, -1);
        else if (c === "East") { if (searchQuery) searchQuery = ""; else searchOpen = false; }
      },
      stickY: searchMove, // stick moves the result row; the OSK stays D-pad-only
      allowHelp: true,
    },
    {
      // App catalog
      open: () => catalogOpen,
      key: (e) => {
        if (e.key === "ArrowUp") catMove(-1);
        else if (e.key === "ArrowDown") catMove(1);
        else if (e.key === "Enter") catToggle(catFocus);
        else if (e.key === "Tab") { e.preventDefault(); catSort = catSort === "group" ? "alpha" : "group"; }
        else if (e.key === "Escape") { if (catQuery) catQuery = ""; else catalogOpen = false; }
        else if (e.key === "Backspace") catQuery = catQuery.slice(0, -1);
        // preventDefault so Space can't ALSO natively re-toggle a mouse-focused catalog row
        else if (e.key.length === 1 && /^[a-z0-9 ]$/i.test(e.key)) { e.preventDefault(); catQuery += e.key; }
      },
      pad: (c) => {
        if (c === "DPadUp") holdStart(c, () => catMove(-1));
        else if (c === "DPadDown") holdStart(c, () => catMove(1));
        else if (c === "South") catToggle(catFocus);
        else if (c === "North") catSort = catSort === "group" ? "alpha" : "group"; // toggle sort
        else if (c === "East") { if (catQuery) catQuery = ""; else catalogOpen = false; }
      },
      stickY: catMove,
      allowHelp: true,
    },
  ];
  const topOverlay = () => OVERLAYS.find((o) => o.open());
  // Behind an open dialog the page is inert: Tab and Shift+Tab cannot reach a tile, so Space
  // cannot launch one while the dialog stays up (XF-10). Keys still reach the window's handler.
  const covered = $derived(!!topOverlay());

  // Whether the key event under way repeats a held key (not `e.repeat`: see $lib/heldKeys). Noted
  // while capturing, so a press that the screensaver swallows to wake up is known here too.
  const held = new HeldKeys();
  let repeat = false;
  const noteKeyDown = (e: KeyboardEvent) => { repeat = held.press(e); };
  const noteKeyUp = (e: KeyboardEvent) => held.release(e);
  const keysElsewhere = () => held.clear();

  function onKey(e: KeyboardEvent) {
    seeNote();
    // F5 retries a failed boot from anywhere (the panel's keyboard twin) — cheap and global,
    // independent of the XMB nav state.
    if (e.key === "F5" && Object.keys(bootErrors).length) { e.preventDefault(); retryBoot(); return; }
    // Enter on a dialog button the user Tabbed to clicks THAT button, as a browser would (FE-1).
    // Every dialog maps Enter to its own main action, so before this, Tab to "Cancel" and Enter
    // in "Restart?" restarted the computer, and Enter on the info sheet's ✕ launched the game.
    // Only keyboard focus (:focus-visible): a mouse click also focuses a button in Chromium, and
    // that row must not keep catching Enter after the pad cursor has moved on.
    // Not for list rows and on-screen keys: they have a cursor of their own, and a row clicked
    // with the mouse turns :focus-visible at the next arrow key while the cursor moves on.
    const btn = e.target instanceof HTMLButtonElement ? e.target : null;
    const ownCursor = btn?.matches("[data-cat], [data-sr], [data-med], .oskkey");
    if (e.key === "Enter" && btn?.matches(":focus-visible") && !ownCursor && btn.closest('[role="dialog"]')) return;
    // A real <input>/<select> is focused (settings number field, custom-launcher form):
    // let it handle typing/arrows natively; only Enter/Escape blur out of it.
    if (isTyping()) {
      if (e.key === "Escape") { discardEdit(); formOpen = false; }
      else if (e.key === "Enter") {
        (document.activeElement as HTMLElement)?.blur();
        settingsEditing = false;
      }
      return;
    }
    const arrow = ["ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"].includes(e.key);
    if (arrow || e.key === "Enter" || e.key === "Escape") e.preventDefault();
    // Allow hold-to-repeat for arrows (throttled by navGate); ignore auto-repeat for
    // action keys so holding Enter can't launch a dozen times.
    if (repeat && !arrow) return;
    if (repeat && waited(e)) return; // a repeat that piled up behind a slow paint (see $lib/heldKeys)
    if (arrow && !navGate(repeat)) return;
    const ov = topOverlay();
    // "?" opens Help even on top of the list modals (which type their own charsets and never
    // consume it) — but not over the deck/wizard/info/help, which own all their input.
    if ((e.key === "?" || e.key === "F1") && (!ov || ov.allowHelp)) { e.preventDefault(); holdStop(); helpOpen = true; return; }
    if (ov) { ov.key(e); return; }
    if (e.key === "F3") { e.preventDefault(); diagnostics = !diagnostics; return; }
    if (e.key === "/") { e.preventDefault(); openSearch(); return; }
    if (e.key === "a" || e.key === "A") { toggleCatalog(); return; }
    if (e.key === "p" || e.key === "P") { gotoSettings(); return; }
    if (e.key === "h" || e.key === "H") { goHome(); return; }
    if (e.key === "f" || e.key === "F") { favCurrent(); return; }
    if (e.key === "i" || e.key === "I") { showInfo(); return; }
    if ((e.key === "n" || e.key === "N") && npCard) { openNowPlaying(); return; }
    if (e.key === "Escape") { settingsEditing = false; return; }
    if (e.key === "ArrowLeft") horiz(-1);
    else if (e.key === "ArrowRight") horiz(1);
    else if (e.key === "ArrowUp") moveItem(-1);
    else if (e.key === "ArrowDown") moveItem(1);
    else if (e.key === "Enter") activate();
  }

  // Boot-time subsystem loaders — named so the boot-error panel's Retry can re-run just the
  // ones that failed. Each clears its bootError on success and records it on failure.
  async function loadCapability() {
    try { cap = await api.getCapability(); setBootError("capability", null); }
    catch (e) { setBootError("capability", `Capability probe failed: ${e}`); }
  }
  async function loadCatalog() {
    try { catalog = await api.getCatalog(); setBootError("catalog", null); }
    catch (e) { setBootError("catalog", `Couldn't load the app catalog: ${e}`); }
  }
  async function loadConfigAndLibrary() {
    try {
      const c = await api.getConfig();
      cfg = c;
      accent = c.settings?.accent ?? "#b14cff";
      favorites = c.favorites ?? [];
      recentApps = c.recent_apps ?? [];
      if (c.settings && c.settings.onboarded === false) { wizardActive = true; wizardStep = 0; }
      status = ""; // config loaded — clear the "Loading…" toast; the dashboard can render now
      // A parse error isn't a hard load failure (we fell back to defaults) but the user should
      // still see it and be able to fix + retry — surface it in the durable panel, not a toast.
      setBootError("config", c.config_error ?? null);
    } catch (e) {
      status = "";
      setBootError("config", `Couldn't load settings: ${e}`);
      return; // no cfg — don't load the library into a half-initialized state
    }
    await loadLibrary();
  }
  async function loadLibrary() {
    // Art loads lazily per windowed row (see the winItems $effect), not per game here.
    try {
      const lib = await api.getLibrary();
      allGames = lib.games ?? [];
      scanned = { raw: JSON.stringify(lib), errors: lib.errors };
      setBootError("library", null);
      if (lib.errors.length) void awaitLateDrives();
    } catch (e) {
      setBootError("library", `Library error: ${e}`);
    }
  }
  // OmniDeck is in front again: a game may have been installed or removed meanwhile (Big
  // Picture, another launcher), or a drive with games came up late.
  let scanned: { raw: string; errors: string[] } | undefined; // the last scan, and the errors of the last good one
  async function rescanLibrary() {
    if (!scanned) return;
    const lib = await api.getLibrary().catch(() => undefined);
    if (!lib || topOverlay()) return;
    const raw = JSON.stringify(lib);
    if (raw === scanned.raw) return;
    const { games, errors } = takeScan(allGames, scanned.errors, lib);
    scanned = { raw, errors };
    const on = items[focus]?.id;
    allGames = games;
    const at = items.findIndex((t) => t.id === on); // the cursor stays on its tile
    if (at >= 0) focusRaw = at;
  }
  // Switched on together with the TV, the network or a slow drive can be later than OmniDeck.
  async function awaitLateDrives() {
    for (let i = 0; i < 6 && scanned?.errors.length; i++) {
      await new Promise((r) => setTimeout(r, 20_000));
      await rescanLibrary();
    }
  }
  /** Re-run the boot loaders that are currently in an error state (the panel's Retry). A library
   *  error retries the library only: reading the config again put the file's copy over the
   *  settings on screen, a change still being saved included (XF-9). A config retry reads it
   *  only after the writes already sent have landed. */
  function retryBoot() {
    if (bootErrors.capability) loadCapability();
    if (bootErrors.catalog) loadCatalog();
    if (bootErrors.config) api.writesSettled().then(loadConfigAndLibrary);
    else if (bootErrors.library) loadLibrary();
  }

  $effect(() => {
    if (!diagnostics) return;
    resetFpsStats();
    fps = 0;
    let frame = 0, frames = 0, start = 0, previous = 0, slowest = 0, fastest = Infinity;
    const sample = (time: number) => {
      if (!previous) start = time;
      else if (time > previous) {
        frames++;
        slowest = Math.max(slowest, time - previous);
        fastest = Math.min(fastest, time - previous);
        if (time - start >= 500) {
          fps = Math.round(frames * 1000 / (time - start));
          fpsAvg = fpsAvg ? Math.round(fpsAvg * .7 + fps * .3) : fps;
          fpsLo = Math.min(fpsLo, Math.round(1000 / slowest));
          fpsHi = Math.max(fpsHi, Math.round(1000 / fastest));
          start = time; frames = slowest = 0; fastest = Infinity;
        }
      }
      previous = time;
      frame = requestAnimationFrame(sample);
    };
    const sync = () => {
      cancelAnimationFrame(frame);
      previous = frames = slowest = 0; fastest = Infinity;
      if (!document.hidden) frame = requestAnimationFrame(sample);
    };
    sync();
    document.addEventListener("visibilitychange", sync);
    return () => {
      document.removeEventListener("visibilitychange", sync);
      cancelAnimationFrame(frame);
    };
  });

  onMount(() => { // what failed after the press was done
    const told = [
      api.onStartFailed((e) => { status = ""; reportError(e.payload, e.payload); }),
      api.onPlayFailed((e) => { status = ""; reportError(`Couldn't play ${e.payload}`, e.payload); }),
    ];
    return () => { for (const u of told) u.then((stop) => stop()).catch(() => {}); };
  });

  onMount(() => {
    window.addEventListener("keydown", noteKeyDown, true);
    window.addEventListener("keyup", noteKeyUp, true);
    window.addEventListener("focus", rescanLibrary);
    window.addEventListener("keydown", onKey);
    window.addEventListener("blur", keysElsewhere);
    window.addEventListener("blur", holdStop);
    const front = () => { inFront = document.hasFocus() && !document.hidden; };
    front();
    window.addEventListener("focus", front);
    window.addEventListener("blur", front);
    document.addEventListener("visibilitychange", front);
    const formatter = new Intl.DateTimeFormat([], { hour: "2-digit", minute: "2-digit" });
    const tick = () => { clock = formatter.format(new Date()); };
    tick();
    const clockTimer = setInterval(tick, 1000);
    loadCapability();
    api.mediaAvailable().then((v) => (mediaAvail = v)).catch(() => {}); // optional; missing = no tile
    api.inGamescopeSession().then((v) => (inSession = v)).catch((e) => console.debug("[omnideck] inGamescopeSession probe failed", e));
    loadCatalog();
    loadConfigAndLibrary();

    // The registrations themselves are kept, not only the ones that have answered: a page that
    // goes away first still removes a listener whose answer comes later (XF-22).
    const off: Array<Promise<() => void>> = [];
    // We add to nowList when we launch (we know game vs app there); the backend tells us when
    // the process/game exits — correlate by the launch id (the tile id), not the display name.
    off.push(api.onAppExited((e) => {
      const id = String(e.payload ?? "");
      if (!nowList.some((x) => x.id === id)) exitedBeforeCard(id);
      nowList = nowList.filter((x) => x.id !== id);
      // Keep the overview honest if an app dies. Even with no cards left, keep Home visible;
      // dismissal remains explicit and can restore a leaderless stopped survivor if needed.
      // The selection stays on the same app (FE-5), not on whatever card took its slot.
      // Only the newest refresh of this same overview may write: a reply that arrives after the
      // overview was dismissed and opened again put exited apps back on the new one (XF-18).
      const gen = ++deckGen;
      if (deckOpen) api.deckList().then((a) => {
        if (!deckOpen || gen !== deckGen) return;
        const sel = deckFocus > 0 && deckApps[deckFocus - 1] ? cardKey(deckApps[deckFocus - 1]) : undefined;
        const i = sel === undefined ? -1 : a.findIndex((x) => cardKey(x) === sel);
        deckApps = a;
        deckFocus = i >= 0 ? i + 1 : clamp(deckFocus, 0, a.length);
        if (i < 0) deckOnClose = false; // the selected app is gone: never on to the next one's Close
      }).catch(() => {});
    }));
    off.push(api.onLaunchNote((e) => { launchNote = e.payload; noteCount++; noteSeen = false; }));
    // A tap dismisses an open overview, otherwise toggles Home / last owned app.
    off.push(api.onGuideTap(() => {
      if (overviewCovered()) deckOpen = false;
      if (deckOpen) closeDeck();
      else if (!deckBusy) api.switchApp().then((target) => {
        if (target !== "app") seeNote();
        if (target === "home") goHome();
        // Nothing to go back to is a normal press on Home, not an error. Don't cover a launch toast.
        else if (target === "nothing") { if (!status) { status = "No app is open"; later(() => (status = ""), 2500); } }
        else if (target === "unchanged") reportError("Couldn't switch app", "No supported app could be brought to the foreground.");
      }).catch((e) => reportError("Couldn't switch app", e));
    }));
    off.push(api.onStillSaving((e) => stillSaving(e.payload)));
    off.push(api.onGuideHold(() => { if (overviewCovered()) deckOpen = false; openDeck(); }));
    // The on-screen keyboard over an app: only its pictures come from here (keyboard.rs).
    off.push(api.onKeyboardDraw((e) => {
      const look = { accent, font: getComputedStyle(document.querySelector("main")!).fontFamily };
      const draw = (lit: boolean) => drawKeyboard(e.payload, lit, look, pad.hints);
      api.keyboardPictures(e.payload.layer, draw(false), draw(true)).catch((err) => console.warn("[omnideck] keyboard", err));
    }));
    // MPRIS Now Playing is event-driven (backend zbus watcher). One initial fetch covers the
    // window between mount and the listener attaching; after that, `media-changed` pushes
    // every track/status change in ms (works for native players + browser PWAs).
    const applyMedia = (all: MediaInfo[]) => {
      players = all.filter((p) => p.status !== "Stopped");
      const media = players.find((p) => p.bus === npOpened?.media?.bus);
      if (npOpened && media) npOpened = { ...npOpened, media }; // its last known song
    };
    // Listen first, then ask for the state once: the answer is taken only if no event came in
    // meanwhile, or a slow first answer replaced a newer "Playing" with an old "nothing" (XF-17).
    let mediaEvents = 0;
    const onMedia = api.onMediaChanged((e) => { mediaEvents++; applyMedia(e.payload); });
    off.push(onMedia);
    onMedia.then(() => {
      const seen = mediaEvents;
      api.mediaNowPlaying().then((all) => { if (mediaEvents === seen) applyMedia(all); })
        .catch((e) => console.debug("[omnideck] media fetch failed", e));
    });
    // Not over something the user opened meanwhile, nor behind something they started.
    off.push(api.onMediaNext((e) => { if (!topOverlay() && starts === lastFilm) { holdStop(); nextUp = e.payload; } }));
    off.push(followPad());
    off.push(api.onGamepad((e) => {
      const p = e.payload;
      // A pad that goes away sends no release, so a held direction would repeat forever. This
      // comes before the wake below: it is no press of a user, and with the screen dimmed the
      // wake swallowed it and the cursor kept moving after the pad was gone (XF-21).
      if (p.kind === "disconnected") { holdStop(); return; }
      // A press on a blanked screen only wakes it; it must not launch the tile underneath.
      if (padWake() && p.kind !== "button_released") {
        if (p.kind === "axis_changed") {
          stickWoke.set(p.code, { last: Math.abs(p.value), at: performance.now() });
          // A stick let go while dimmed: whatever it was repeating stops, like on a lit screen.
          if (Math.abs(p.value) < 0.25) holdStop();
        }
        return;
      }
      // A stick push sends a run of axis events: only the first one woke the screen, and the next
      // moved the cursor (FE-24). That axis is ignored until it has rested near the middle for
      // 150 ms; the event after that rest is a new push and counts. A resting stick sends nothing,
      // so the rest is read from the event before.
      const woke = p.kind === "axis_changed" ? stickWoke.get(p.code) : undefined;
      if (woke) {
        const now = performance.now();
        if (woke.last < 0.25 && now - woke.at >= 150) stickWoke.delete(p.code);
        else { woke.last = Math.abs(p.value); woke.at = now; return; }
      }
      if (p.kind === "button_pressed") {
        seeNote();
        const ov = topOverlay();
        if (ov) { ov.pad(p.code); return; }
        if (p.code === "North") { toggleCatalog(); return; }
        if (p.code === "Select") { openSearch(); return; }
        // Start = Home, and also the pad twin of F5 while the boot-error panel is up (pad audit
        // D6: Retry was F5/mouse only, so a failed boot stranded the couch).
        if (p.code === "Start") { if (Object.keys(bootErrors).length) retryBoot(); goHome(); return; }
        if (p.code === "West") { favCurrent(); return; }
        if (p.code === "RightTrigger") { showInfo(); return; }
        if (p.code === "LeftTrigger" && npCard) { openNowPlaying(); return; } // L1 → Now Playing transport
        if (p.code === "East") { if (settingsEditing) discardEdit(); return; }
        if (p.code === "DPadLeft") holdStart(p.code, () => horiz(-1));
        else if (p.code === "DPadRight") holdStart(p.code, () => horiz(1));
        else if (p.code === "DPadUp") holdStart(p.code, () => moveItem(-1));
        else if (p.code === "DPadDown") holdStart(p.code, () => moveItem(1));
        else if (p.code === "South") activate();
      } else if (p.kind === "button_released") {
        if (p.code === heldCode) holdStop();
      } else if (p.kind === "axis_changed" && (p.code === "LeftStickX" || p.code === "LeftStickY")) {
        // One deadzone (no 0.3–0.6 dead band) + the same hold-repeat the D-pad uses. Track the
        // active axis:direction so a held stick auto-repeats once, and recentering or an
        // unhandled overlay opening stops it — fixes drift-stuck nav and phantom nav.
        const DZ = 0.6;
        const raw = p.value > DZ ? 1 : p.value < -DZ ? -1 : 0;
        // gilrs convention: positive Y = stick pushed UP (M2 finding: a DS4 navigated
        // upside-down because this was consumed unnegated). List/rail "down" is +1.
        const dir = p.code === "LeftStickY" ? -raw : raw;
        const code = `${p.code}:${dir}`;
        if (dir === 0) { if (heldCode.startsWith(p.code)) holdStop(); return; }
        // The stick drives whatever the topmost overlay declares for that axis (stickY = row
        // selection, stickX = deck cards; the D-pad keeps its modal-specific job, e.g. the OSK
        // in search). An open overlay with no declared handler swallows the axis.
        const ov = topOverlay();
        const fn = ov ? (p.code === "LeftStickY" ? ov.stickY : ov.stickX) : p.code === "LeftStickY" ? moveItem : horiz;
        if (!fn) { holdStop(); return; }
        if (heldCode !== code) holdStart(code, () => fn(dir));
      }
    }));

    return () => {
      window.removeEventListener("keydown", noteKeyDown, true);
      window.removeEventListener("keyup", noteKeyUp, true);
      window.removeEventListener("focus", rescanLibrary);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("blur", keysElsewhere);
      window.removeEventListener("blur", holdStop);
      window.removeEventListener("focus", front);
      window.removeEventListener("blur", front);
      document.removeEventListener("visibilitychange", front);
      clearInterval(clockTimer);
      clearTimeout(toastErrTimer);
      clearTimeout(bgTimer);
      pendingTimers.forEach(clearTimeout);
      holdStop();
      ambientStop();
      for (const u of off) u.then((f) => f()).catch(() => {});
    };
  });

  // fetch site icons for web/app tiles — windowed like game art, so a rail keypress costs
  // O(window) and a large library doesn't fan out icon IPC for every off-screen tile
  $effect(() => { void iconEpoch; for (const t of winItems) if (t.kind === "app") loadAppIcon(t.app); });
  // the add-apps catalog is the one full-list pass (it's small + scrollable) — only while open
  $effect(() => { void iconEpoch; if (!catalogOpen) return; for (const c of displayedCatalog) loadAppIcon(c); });
  // game art only for windowed rows — scrolling pulls art in just ahead of visibility
  $effect(() => { for (const t of winItems) if (t.kind === "game") loadArt(t.game); });
  // load the custom background image (data URL) when that mode is selected
  let bgSeq = 0;
  $effect(() => {
    const path = cfg?.settings?.background_image;
    if (cfg?.settings?.background_default === "image" && path) {
      const seq = ++bgSeq; // drop a stale resolve if the path changed before this one returned
      // Prefer the downscaled, display-sized cache (served over omnideck://, cheap to decode);
      // fall back to the full-image data URL if preparation failed (bad/unreadable source).
      api.bgImage(path)
        .then((p) => p ? artUrl(p) : api.getArt(path))
        .then((d) => { if (seq === bgSeq) bgImageUrl = d ?? ""; })
        .catch((e) => { if (seq === bgSeq) bgImageUrl = ""; console.debug("[omnideck] bg image load failed", e); });
    } else {
      // A request still out for the previous path loses its say too: clearing the path while
      // it was being prepared brought the old wallpaper back when it returned (XF-20).
      ++bgSeq;
      bgImageUrl = "";
    }
  });
  // Ambient pad follows its settings; idempotent, so this is safe to run on every change. It is
  // music for the menu only: it played on under every game and film (FE-15), so it also needs
  // OmniDeck in front (an app in front takes the window's focus) and no player playing.
  let inFront = $state(true);
  $effect(() => {
    const on = (cfg?.settings?.ambient ?? false) && inFront && players[0]?.status !== "Playing";
    ambientApply(on, cfg?.settings?.ambient_volume ?? 0.35);
  });
  // fetch the current web-search provider's favicon (shown on the search "web" row)
  let provSeq = 0;
  $effect(() => {
    const prov = cfg?.settings?.search_provider;
    void iconEpoch; // re-ask once site-icon fetching is turned on
    if (prov) { const seq = ++provSeq; api.appIcon(prov).then((d) => { if (seq === provSeq) searchEngineIcon = d ?? ""; }).catch((e) => console.debug("[omnideck] search-engine favicon fetch failed", e)); }
  });
</script>

{#snippet face(hint: string)}
  {@const icon = hintIcon(hint)}
  {#if icon}<Icon name={icon} />{:else}<span class="letter">{hint}</span>{/if}
{/snippet}

<main class:overscan={overscanPct > 0} style="--accent:{accent}; --scale:{scaleNum}; --overscan:{overscanPct}; --bg-blur:{cfg?.settings?.bg_blur ?? 0}px; --bg-bright:{cfg?.settings?.bg_brightness ?? 0.82}; background-color:{pageBg}">

  {#if baseImageShown}<div class="xbg base has" style="background-image:url({bgImageUrl})"></div>{/if}
  <div class="xbg" class:has={!!overlay} class:wash={overlay?.kind === "wash"}
    style={overlay?.kind === "art" ? `background-image:url(${overlay.url})`
      : overlay?.kind === "wash" ? `background-image:radial-gradient(120% 90% at 75% 25%, rgba(${overlay.color},0.55) 0%, rgba(${overlay.color},0.18) 38%, transparent 72%)`
      : ""}></div>
  {#if liveWallpaper === "waves" || liveWallpaper === "waves-plain"}<Waves {accent} concealed={wavesConcealed(liveWallpaper, { art: overlay?.kind === "art", imagery: hasImagery })} software={cap?.software_paint} />{/if}
  <div class="xbg-fade" class:dim={!hasImagery}></div>

  <header inert={covered}>
    <div class="brand"><Icon name="mark" size="1.55em" />OMNIDECK</div>
    <div class="meta">
      <button class="badge gear" onclick={openSearch} title="Search (/)" aria-label="Search"><Icon name="search" /></button>
      <button class="badge gear" onclick={toggleCatalog} title="Add apps (A key / {pad.hints.north})" aria-label="Add apps"><Icon name="plus" /></button>
      <button class="badge gear" onclick={gotoSettings} title="Settings (P)" aria-label="Settings"><Icon name="settings" /></button>
      <button class="badge gear" onclick={openPower} title="Power" aria-label="Power menu"><Icon name="power" /></button>
      <button class="clock" title="Toggle frame diagnostics (F3)" aria-pressed={diagnostics} onclick={() => diagnostics = !diagnostics}>{clock}</button>
    </div>
  </header>

  <!-- XMB cross -->
  <div class="xmb" inert={covered}>
    <div class="xcats" use:slide={catSel} style="transform: translate3d(calc(var(--axis) - {catSel + .5} * var(--cw)), 0, 0)">
      {#each CATEGORIES as c, i}
        <button class="xcat" class:sel={i === catSel} aria-current={i === catSel ? "true" : undefined} onclick={() => selectCategory(i)}>
          <span class="xcicon"><Icon name={c.icon} /></span>
          <span class="xclabel">{c.label}</span>
        </button>
      {/each}
    </div>

    {#key catId}
    <div class="xitems-wrap" class:cascade={layout === "rail" || catId === "settings"} onwheel={onWheel}>
      {#if catId === "settings"}
        <div class="xitems" use:slide={focus} style="transform: translate3d(0, calc({-focus} * var(--ih)), 0)">
          {#each visibleSettings as s, i}
            {#if s.type === "header"}
              <div class="xitem xshead" aria-hidden="true"><span class="xthumb settings hollow"></span><span class="xsheadlbl">{s.label}</span></div>
            {:else}
            {@const editingHere = settingsEditing && i === focus && (s.type === "num" || s.type === "text")}
            <!-- The row being edited is not a <button> (FE-11): its text field sits inside, and Space
                 in a field inside a button activates the button, which closed the editor at the
                 first space of "My Pictures" and ran the rest of the typing as shortcuts. -->
            <svelte:element this={editingHere ? "div" : "button"} class="xitem near" class:focused={i === focus} class:editing={editingHere}
              role={editingHere ? "group" : undefined} onclick={editingHere ? undefined : () => settingRowClick(s, i)}>
              <span class="xthumb settings"><Icon name={settingIcons[s.key] ?? (s.type === "action" ? "chevron" : "sliders")} /></span>
              <span class="xname">{s.label}
                {#if s.type === "num" && settingsEditing && i === focus}
                  <input class="numedit" type="number" use:focusSelect value={s.get(cfg?.settings)} step={s.step} min={s.lo} max={s.hi}
                    onchange={(e) => setNum(s, parseFloat((e.target as HTMLInputElement).value))} onclick={(e) => e.stopPropagation()} />
                  <span class="xsub">◀▶ or type · Enter</span>
                {:else if s.type === "text" && settingsEditing && i === focus}
                  <input class="textedit" type="text" use:focusSelect value={s.get(cfg?.settings)} placeholder="/path/to/image.jpg"
                    onchange={(e) => setText(s, (e.target as HTMLInputElement).value)} onclick={(e) => e.stopPropagation()} />
                  <span class="xsub">type a path · Enter</span>
                {:else}
                  <span class="xsub">{settingValue(s)}{s.type === "num" || s.type === "text" ? "  (Enter)" : ""}</span>
                {/if}
                {#if s.key === "layout"}<LayoutPicker value={layout} onchange={setLayout} />{/if}
                {#if s.key === "accent"}<span class="swatch" style="background:{accent}"></span><input class="cwheel" type="color" aria-label="Accent color" value={accent} oninput={onAccentColor} onclick={(e) => e.stopPropagation()} />{/if}
                {#if s.key === "bgcolor"}<span class="swatch" style="background:{cfg?.settings?.background_color ?? '#05070b'}"></span><input class="cwheel" type="color" aria-label="Background color" value={cfg?.settings?.background_color ?? '#05070b'} oninput={onBgColor} onclick={(e) => e.stopPropagation()} />{/if}
              </span>
            </svelte:element>
            {/if}
          {/each}
        </div>
      {:else if !items.length}
        <div class="xempty">
          {#if catId === "dashboard"}Nothing pinned — press <b>{pad.hints.west} / F</b> on a tile to add it here.
          {:else if catId === "games"}No games found.
          {:else}Empty — press <b>{pad.hints.north} / A key</b> to add apps & media.{/if}
        </div>
      {:else if layout === "list"}
        <ListView {items} {focus} {art} {appIcons} {iconBg} {favorites}
          onactivate={(i) => { focusRaw = i; launchTile(items[i]); }} onarterror={artError} />
      {:else if isGridLayout(layout)}
        <GridView {items} {focus} cols={gcols} compact={layout === "grid-compact"} {art} {appIcons} {iconBg} {favorites}
          onactivate={(i) => { focusRaw = i; launchTile(items[i]); }} onarterror={artError} />
      {:else}
        <div class="xitems" use:slide={focus} style="transform: translate3d(0, calc({-focus} * var(--ih)), 0)">
          {#if winLo > 0}<div class="xpad" style="height: calc({winLo} * var(--ih))" aria-hidden="true"></div>{/if}
          {#each winItems as t, wi (t.id)}
            {@const i = wi + winLo}
            {@const coverId = t.kind === "game" ? t.game.id : `app:${t.app.id}`}
            <button class="xitem" class:focused={i === focus} class:near={Math.abs(i - focus) <= 4}
              aria-current={i === focus ? "true" : undefined}
              onclick={() => { focusRaw = i; launchTile(t); }}>
              <span class="xthumb" style={t.kind === "app" && appIcons[t.app.id] ? `background:${iconBg[t.app.id] ?? "#f4f5f8"}` : ""}>
                {#if art[coverId]}
                  <img src={art[coverId]} alt="" decoding="async" onerror={() => artError(coverId)} />
                {:else if t.kind === "app" && appIcons[t.app.id]}
                  <img class="appicon" src={appIcons[t.app.id]} alt="" decoding="async" />
                {:else}
                  <TileMark tile={t} />
                {/if}
              </span>
              <span class="xtitle">
                <span class="xname"><span class="title-text">{tileName(t)}</span>{#if isFav(t.id)}<span class="xfav" role="img" aria-label="Favorite"><Icon name="star" /></span>{/if}</span>
                {#if i === focus}<span class="source">{tileSource(t)}</span>{/if}
              </span>
            </button>
          {/each}
        </div>
      {/if}
    </div>
    {/key}
  </div>

  {#if searchOpen}
    <SearchModal
      query={searchQuery}
      focus={searchFocus}
      results={searchResults}
      {oskFocus}
      {oskDim}
      {appIcons}
      {iconBg}
      engineIcon={searchEngineIcon}
      onfocus={searchPick}
      onactivate={searchActivate}
      onwebsearch={webSearch}
      onoskfocus={(i) => (oskFocus = i)}
      onoskpress={oskPress}
      onclose={() => (searchOpen = false)}
    />
  {/if}

  {#if catalogOpen}
    <CatalogModal
      entries={displayedCatalog}
      focus={catFocus}
      query={catQuery}
      sort={catSort}
      {appIcons}
      {iconBg}
      {isAdded}
      onfocus={(i) => (catFocusRaw = i)}
      ontoggle={catToggle}
      onsortswap={() => (catSort = catSort === "group" ? "alpha" : "group")}
      onclose={() => (catalogOpen = false)}
    />
  {/if}

  {#if mediaNav.open}
    <MediaModal
      title={mediaNav.view?.title ?? "Media"}
      rows={mediaNav.view?.rows ?? []}
      focus={mediaNav.focus}
      posters={mediaNav.posters}
      loading={mediaNav.loading}
      depth={mediaNav.stack.length}
      onfocus={(i) => (mediaNav.focus = i)}
      onactivate={() => mediaNav.activate()}
      onclose={() => mediaNav.close()}
    />
  {/if}

  {#if deckOpen}
    <DeckSwitcher apps={deckApps} focus={deckFocus} onClose={deckOnClose} iconFor={deckIcon}
      onfocus={(i, onClose = false) => { deckFocus = i; deckOnClose = onClose; }} onselect={deckSelect} onkill={deckKill} onclose={closeDeck} />
  {/if}

  {#if npOpen}
    <!-- Now Playing transport: controller/keyboard-reachable twin of the corner card's controls
         (L1 or N opens it on the dashboard). Pointer/click works too. -->
    <div class="np-scrim" role="button" tabindex="-1" aria-label="Close Now Playing"
         onclick={() => (npOpen = false)} onkeydown={(e) => { if (e.key === "Escape") npOpen = false; }}></div>
    <section class="np-transport" aria-label="Now Playing controls">
      <div class="np-t-title">
        {#if npCard}{npCard.media?.title || npCard.name}{#if npCard.media?.artist}<span class="np-t-sub">{` — ${npCard.media.artist}`}</span>{/if}
        {:else}{npOpened?.name} has closed{/if}
      </div>
      <div class="np-t-row">
        {#each npActions as a, i (a.label)}
          <button class="np-t-btn" class:sel={i === npFocus} title={a.label} aria-label={a.label}
            onclick={() => { npSel = a.label; a.run(); }} onmousemove={(e) => { if (pointerMoved(e)) npSel = a.label; }}><Icon name={a.icon} /></button>
        {/each}
      </div>
      <p class="np-t-hint">{#if npActions.length}{npActions[npFocus]?.label ?? ""} · {pad.hints.south} activate{" · "}{/if}{#if nowCards.length > 1}↑↓ other card{" · "}{/if}{pad.hints.east} close</p>
    </section>
  {/if}

  {#if infoOpen && infoTile}
    <Modal labelledby="dlg-info" backdropLabel="Close info" closeLabel="Close info" onclose={() => (infoOpen = false)}>
      {#if infoTile.kind === "game"}
        <h2 id="dlg-info">{infoTile.game.name}</h2>
        {@const steam = infoTile.game.source === "steam"}
        <dl class="infogrid">
          <dt>Type</dt><dd>{gameSourceLabel(infoTile.game)} game</dd>
          <dt>{steam ? "App ID" : "Game ID"}</dt><dd>{infoTile.game.source_id}</dd>
          {#if steam}
            <dt>Installed in</dt><dd>{infoTile.game.library_path}/steamapps/common/{infoTile.game.installdir}</dd>
          {:else if infoTile.game.installdir}
            <dt>Installed in</dt><dd>{infoTile.game.installdir}</dd>
          {/if}
          <dt>Last played</dt><dd>{fmtPlayed(infoTile.game.last_played)}</dd>
          <dt>Status</dt><dd>{infoTile.game.installed ? "Installed" : "Not installed"}</dd>
        </dl>
        <div class="confirm-btns">
          <button class="cbtn danger" class:padfocus={infoFocus === 0} onmousemove={(e) => { if (pointerMoved(e)) infoFocus = 0; }} onclick={infoLaunch}>▶ Launch</button>
          {#if steam}
            <button class="cbtn" class:padfocus={infoFocus === 1} onmousemove={(e) => { if (pointerMoved(e)) infoFocus = 1; }} onclick={infoProperties}>Steam properties</button>
          {/if}
        </div>
        {#if steam}
          <p class="phint">Steam properties opens Steam (for launch options / verify). ←→ select · {pad.hints.south} choose · {pad.hints.east} close</p>
        {:else}
          <p class="phint">{pad.hints.south} launch · {pad.hints.east} close</p>
        {/if}
      {:else}
        <h2 id="dlg-info">{infoTile.app.name}</h2>
        <dl class="infogrid">
          <dt>Category</dt><dd>{infoTile.cat}</dd>
          <dt>Source</dt><dd>{appSource(infoTile.app)}</dd>
        </dl>
        <div class="confirm-btns">
          <button class="cbtn danger" class:padfocus={infoFocus === 0} onmousemove={(e) => { if (pointerMoved(e)) infoFocus = 0; }} onclick={infoLaunch}>▶ Launch</button>
          {#if infoCanEnhance}
            <button class="cbtn" class:padfocus={infoFocus === 1} onmousemove={(e) => { if (pointerMoved(e)) infoFocus = 1; }} onclick={cycleEnhancement}>Enhancement: {enhancementLabel(infoEnhancement)}</button>
          {/if}
          {#if infoCanRemove}
            <button class="cbtn" class:padfocus={infoFocus === infoButtons - 1} onmousemove={(e) => { if (pointerMoved(e)) infoFocus = infoButtons - 1; }} onclick={infoRemove}>Remove</button>
          {/if}
        </div>
        {#if infoCanEnhance}
          {#if infoEnhancement !== "off" && infoBlocker}
            <p class="phint">Opens without enhancement for now: {infoBlocker}.</p>
          {:else if infoEnhancement !== "off"}
            <p class="phint">Upscales a 1080p window to your display. Uses its own browser profile, so the first launch needs a new sign-in.</p>
          {/if}
        {/if}
        <p class="phint">{infoButtons > 1 ? "←→ select · " : ""}{pad.hints.south} {infoButtons > 1 ? "choose" : "launch"} · {pad.hints.east} close</p>
      {/if}
    </Modal>
  {/if}

  {#if powerOpen}
    <Modal labelledby="dlg-power" backdropLabel="Close power menu" closeLabel="Close power menu" onclose={() => (powerOpen = false)}>
      <h2 id="dlg-power">Power</h2>
      <div class="catlist">
        {#each POWER as p, i}
          <button type="button" class="crow" class:focused={i === powerFocus} onmousemove={(e) => { if (pointerMoved(e)) powerFocus = i; }} onclick={() => { powerFocus = i; powerActivate(); }}>
            <span class="cicon" style="background:#22304a"><Icon name={p.icon} /></span>
            <span class="cname">{powerLabel(p)}</span>
          </button>
        {/each}
      </div>
      <p class="phint">↑↓ select · Enter/{pad.hints.south} choose · Esc/{pad.hints.east} close</p>
    </Modal>
  {/if}

  {#if nextUp}
    <Modal labelledby="dlg-next" backdropLabel="Not now" showClose={false} onclose={() => (nextUp = null)}>
      <h2 id="dlg-next">Next episode</h2>
      <p class="wlead"><b>{nextUp.name}</b>{#if showLabel(nextUp)}<br />{showLabel(nextUp)}{/if}</p>
      <div class="confirm-btns">
        <button class="cbtn" onclick={() => (nextUp = null)}>Not now</button>
        <button class="cbtn danger" onclick={playNext}>Play</button>
      </div>
      <p class="phint">Enter/{pad.hints.south} play · Esc/{pad.hints.east} not now</p>
    </Modal>
  {/if}

  {#if confirmAct}
    <Modal labelledby="dlg-confirm" backdropLabel="Cancel" showClose={false} onclose={cancelConfirm}>
      {#if confirmAct.busy}
      <h2 id="dlg-confirm">{confirmAct.label}</h2>
      <p class="wlead" role="status">{#if confirmAct.saving}Still saving: <b>{confirmAct.saving.join(", ") || "a game"}</b>. OmniDeck waits for up to a minute. If you don't wait, the save may be lost.{:else if inSession && confirmAct.open?.length}Closing <b>{confirmAct.open.join(", ")}</b> first…{:else}One moment…{/if}</p>
      {#if confirmAct.saving}
        <div class="confirm-btns">
          <button class="cbtn" class:padfocus={saveFocus === 0} onfocus={() => (saveFocus = 0)} onmousemove={(e) => { if (pointerMoved(e)) saveFocus = 0; }}>Keep waiting</button>
          <button class="cbtn danger" class:padfocus={saveFocus === 1} onfocus={() => (saveFocus = 1)} onmousemove={(e) => { if (pointerMoved(e)) saveFocus = 1; }} onclick={() => { saveFocus = 1; saveActivate(); }}>Don't wait</button>
        </div>
        <p class="phint">←→ select · Enter/{pad.hints.south} choose</p>
      {/if}
      {:else}
      <h2 id="dlg-confirm">{confirmAct.label}?</h2>
      <p class="wlead">
        {#if confirmAct.key === "remove"}The tile goes away. The program itself stays installed.
        {:else if confirmAct.key === "exit"}This will close OmniDeck{inSession ? " and end the session" : ""}.
        {:else}This will {confirmAct.key === "reboot" ? "restart" : "shut down"} the computer.{/if}
      </p>
      {#if confirmAct.open?.length}<p class="wlead">Still open: <b>{confirmAct.open.join(", ")}</b>. {inSession ? "OmniDeck closes this first, but what" : "What"} is not saved may be lost.</p>{/if}
      <div class="confirm-btns">
        <button class="cbtn" onclick={cancelConfirm}>Cancel</button>
        <button class="cbtn danger" onclick={doConfirm}>{confirmAct.label}</button>
      </div>
      <p class="phint">Enter/{pad.hints.south} confirm · Esc/{pad.hints.east} cancel</p>
      {/if}
    </Modal>
  {/if}

  {#if formOpen}
    <LauncherForm bind:this={launcherForm} {apps} onadd={addLauncher} onerror={reportError} onclose={() => (formOpen = false)} />
  {/if}

  {#if wizardActive && cfg}
    <Wizard step={wizardStep} tier={cap?.tier ?? null} gamesCount={games.length} catalogCount={catalog.length}
      accents={ACCENTS} accent={cfg.settings.accent ?? "#4cc2ff"} />
  {/if}

  <!-- Help last: "?" opens it over the list dialogs, so it must be drawn above them (FE-17). -->
  {#if helpOpen}
    <HelpModal {inSession} onclose={() => (helpOpen = false)} />
  {/if}
  {#if overscanOpen}
    <OverscanCalibration bind:this={overscanCal} pct={cfg?.settings?.overscan_pct ?? 0}
      onpreview={(p) => (overscanPreview = p)} onconfirm={overscanDone} oncancel={() => overscanDone(null)} />
  {/if}

  <NowPlaying cards={nowCards} {inSession} inert={covered} onerror={reportError}
    ondismiss={(id) => (nowList = nowList.filter((x) => x.id !== id))} />

  {#if status || launchNote}<div class="toast">{status || launchNote}</div>{/if}
  {#if toastErr}<div class="toast err" role="alert" aria-live="assertive">⚠ {toastErr}</div>{/if}

  <!-- Durable boot-failure panel: persists (unlike the 5s toast) until the subsystem loads,
       with a Retry that re-runs just the failed loaders. Pointer/keyboard-focusable now; F5
       also retries. (Controller-button retry can piggyback on the Now Playing focus work.) -->
  {#if Object.keys(bootErrors).length}
    <div class="boot-errors" role="alert" aria-live="assertive">
      <div class="boot-errors-hd">⚠ OmniDeck had trouble starting</div>
      <ul>
        {#each Object.entries(bootErrors) as [key, msg] (key)}<li>{msg}</li>{/each}
      </ul>
      <button class="boot-retry" onclick={retryBoot}>Retry ({pad.hints.start} / F5)</button>
    </div>
  {/if}

  <footer inert={covered}>
    {#if diagnostics}
      <button class="fpsbtn" title="Webview frames · click to reset" onclick={resetFpsStats}>{fps} fps · avg {fpsAvg} · lo {fpsLo > 999 ? "—" : fpsLo} · hi {fpsHi} · {cap?.tier ?? "?"}</button>
    {:else if catId !== "settings" && itemCount}
      <span class="position"><b>{String(focus + 1).padStart(2, "0")}</b><span class="track"><span style:width={`${100 * (focus + 1) / itemCount}%`}></span></span>{String(itemCount).padStart(2, "0")}</span>
    {/if}
    <div class="fhints">
      {#if itemCount}
        <button title="Enter" onclick={activate}><b>{@render face(pad.hints.south)}</b>{catId === "settings" ? "Select" : "Open"}</button>
        {#if catId !== "settings" && !diagnostics}
          <button title="F" onclick={favCurrent}><b>{@render face(pad.hints.west)}</b>{isFav(items[focus].id) ? "Unfavorite" : "Favorite"}</button>
          <button title="I" onclick={showInfo}><b class="shoulder">{pad.hints.r1}</b>Info</button>
        {/if}
      {/if}
      <button title="F1" onclick={() => { holdStop(); helpOpen = true; }}><b>?</b>Controls</button>
    </div>
  </footer>
</main>

<style>
  /* Design tokens — the surface/text/border vocabulary shared across every component.
     Change a shade once here; components reference var(--…). Defined on :root so the values
     cascade to every component (fixed/position-independent ones included). The dynamic
     --accent / --scale / --bg-* are set on <main> instead (they depend on user settings). */
  :global(:root) {
    --surface-deep: #05070b;  /* deepest background / scrim base */
    --surface: #1b2540;       /* control / button surface */
    --surface-card: #0c1320;  /* raised card surface */
    --border: #2c3a5c;        /* default hairline border */
    --text-muted: #9fb0c8;    /* secondary text */
    --text-soft: #cdd7e6;     /* soft light text */
    --text-label: #848ea3;    /* uppercase captions / labels; 4.5:1 on a focused row (FE-25) */
    --text-dim: #7e8aa0;      /* dim state text */
    --danger: #c0392b;        /* error / destructive */
  }
  :global(html), :global(body) { margin: 0; height: 100%; }
  :global(body) { background: var(--surface-deep); overflow: hidden; }

  main {
    position: relative; height: 100vh; box-sizing: border-box; display: flex; flex-direction: column;
    color: #eef2f8; font-family: "Inter", system-ui, sans-serif; overflow: hidden;
    --scale: 1.08;
    --axis: calc(2.55 * var(--cw));
    --cw: clamp(8vw, 10.8vh * var(--scale), (100vw - 2vw * var(--overscan)) / 9.25);
    --ih: clamp(54px, 5.45vh * var(--scale), 14vh);
    --thumb: calc(var(--ih) * .72);
    --ease: cubic-bezier(.22,.75,.25,1);
    --shine: color-mix(in srgb, var(--accent) 35%, white);
  }
  /* TV safe-area inset (--overscan = % per edge, from settings.overscan_pct or the live
     calibration preview): shrink the whole UI into the safe rect. The transform makes
     <main> the containing block for position:fixed descendants, so every modal/backdrop/
     overlay (`inset: 0`) respects the inset too — one rule, all screens. Only applied when
     non-zero, so the default stays byte-identical to today. */
  main.overscan {
    height: calc(100vh - 2 * var(--overscan) * 1vh);
    width: calc(100vw - 2 * var(--overscan) * 1vw);
    margin: calc(var(--overscan) * 1vh) calc(var(--overscan) * 1vw);
    transform: translateZ(0);
  }
  .xbg { position: absolute; inset: 0; background-size: cover; background-position: center; filter: blur(var(--bg-blur, 0px)) brightness(var(--bg-bright, .82)) saturate(1.12); opacity: 0; transition: opacity .3s ease; z-index: 0; }
  .xbg.has { opacity: 1; }
  .xbg.base { z-index: 0; } /* custom image sits under the dynamic overlay */
  /* app icon → blurred, enlarged color wash (the small icon becomes a branded gradient) */
  /* app background is now a cheap dominant-color gradient (no image decode / heavy blur) */
  .xbg.wash { filter: brightness(var(--bg-bright, .9)) saturate(1.25); }
  /* sharp art; dark only under the item list (left), clear on the right so the art reads */
  .xbg-fade { position: absolute; inset: 0; z-index: 0; background: linear-gradient(90deg, #05070bfa 0%, #05070bf0 26%, #05070b9e 55%, #05070b33 100%), linear-gradient(180deg, #05070b59 0%, transparent 32%, #05070b99 100%); }
  /* solid-color mode: only a light left-edge darken for item legibility, color shows elsewhere */
  .xbg-fade.dim { background: radial-gradient(ellipse 41% 62% at 37% 60%, #0008, transparent), linear-gradient(transparent 68%, #0006); }
  header, .xmb, .toast, footer { position: relative; z-index: 2; }

  header, footer { display: flex; align-items: center; justify-content: space-between; padding: 0 4vw; }
  header { height: 10vh; min-height: 48px; }
  .brand { display: flex; align-items: center; gap: .6em; font-size: max(16px, 2.55vh); font-weight: 750; letter-spacing: .18em; }
  .brand :global(svg) { color: var(--accent); }
  .meta { display: flex; align-items: center; gap: .7vw; font-size: max(19px, 2.85vh); }
  .clock, .gear { color: inherit; border: none; background: none; cursor: pointer; font: inherit; }
  .clock { font-weight: 550; font-variant-numeric: tabular-nums; margin-left: .5em; padding: 0 0 0 1em; border-left: 1px solid #93a4c477; }
  .gear { display: grid; place-items: center; width: 1.65em; height: 1.65em; padding: 0; border-radius: 50%; color: var(--text-soft); }
  .gear:hover, .gear:focus-visible { background: color-mix(in srgb, var(--accent) 25%, transparent); color: inherit; }
  .xmb { flex: 1; min-height: 0; --rail-top: 10%; --icon-size: min(var(--cw) * .43, 7.8vh); }
  .xcats { position: absolute; top: var(--rail-top); left: 0; display: flex; transition: transform 165ms var(--ease); }
  .xcat {
    flex: 0 0 var(--cw); width: var(--cw); padding: 0; background: none; border: 0;
    cursor: pointer; display: grid; justify-items: center; gap: 2vh; color: var(--text-soft);
    opacity: .62; transition: opacity 130ms;
  }
  .xcicon { display: grid; place-items: center; font-size: var(--icon-size); transition: transform 165ms var(--ease); }
  .xcicon :global(svg) { stroke-width: 1.65; }
  .xcat.sel, .xcat:hover { opacity: 1; color: inherit; }
  .xcat.sel .xcicon { transform: scale(1.32); filter: drop-shadow(0 0 1.2vh color-mix(in srgb, var(--accent) 60%, transparent)); }
  .xclabel { white-space: nowrap; font-weight: 550; font-size: min(1.18vw, 2.15vh); }
  .sel .xclabel { font-weight: 700; }
  .xitems-wrap {
    position: absolute; top: calc(var(--rail-top) + var(--icon-size) + 8vh); bottom: 0; overflow: hidden;
    left: calc(var(--axis) - var(--thumb) / 2 - 1.6vh); right: 4vw;
  }
  .cascade { mask-image: linear-gradient(black 79%, transparent); }
  main:has(:global(.waves.limited)) .xbg-fade.dim { background: none; }
  main:has(:global(.waves.limited)) .cascade { mask-image: none; }
  main:has(:global(.waves.limited)) .xcat.sel .xcicon { filter: none; }
  .xitems { display: flex; flex-direction: column; transition: transform 110ms var(--ease); }
  .xitems:global(.jump), .xcats:global(.jump) { transition-duration: 0s; }
  .xpad { flex: none; }
  .xitem {
    box-sizing: border-box; height: var(--ih); flex: none; display: flex; align-items: center;
    gap: calc(var(--ih) * .32); padding: 0 1.6vh; border: 0; text-align: left; background: none;
    color: var(--text-soft); opacity: .55; cursor: pointer; transition: opacity 110ms; border-radius: .7vh;
  }
  .xitem.near { opacity: .82; }
  .xitem.focused, .xitem:hover { opacity: 1; color: inherit; }
  .xitem.editing { background: color-mix(in srgb, var(--accent) 16%, transparent); }
  .xthumb {
    width: var(--thumb); height: var(--thumb); border-radius: 20%; flex: none; overflow: hidden;
    display: grid; place-items: center; background: var(--surface-card); font-size: calc(var(--thumb) * .39);
    box-shadow: 0 .3vh 1vh #0004; transition: transform 110ms var(--ease);
  }
  .xthumb.settings { color: var(--text-soft); font-size: calc(var(--thumb) * .5); background: color-mix(in srgb, var(--text-soft) 9%, transparent); }
  .xthumb.hollow { background: none; box-shadow: none; }
  .xitem.xshead { opacity: 1; cursor: default; align-items: flex-end; padding-bottom: .5vh; }
  .xsheadlbl { color: var(--text-muted); font-size: max(12px, 1.9vh); text-transform: uppercase; letter-spacing: .14em; font-weight: 700; }
  .xthumb img { width: 100%; height: 100%; object-fit: cover; }
  .xthumb img.appicon { object-fit: contain; padding: 14%; box-sizing: border-box; }
  .focused .xthumb { transform: scale(1.14); box-shadow: 0 0 0 .22vh var(--shine), 0 0 1.2vh color-mix(in srgb, var(--accent) 55%, transparent); }
  .xtitle { position: relative; min-width: 0; width: 78%; transform-origin: left; transition: transform 110ms var(--ease); }
  .focused .xtitle { transform: translateY(calc(var(--ih) * -.14)) scale(1.22); }
  .xname { min-width: 0; display: flex; align-items: center; gap: .45em; font-size: clamp(17px, var(--ih) * .36, 4vh); font-weight: 500; letter-spacing: -.025em; }
  .title-text { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .focused .xname { font-weight: 700; }
  .source { position: absolute; left: 0; top: 100%; font-size: max(12px, var(--ih) * .18); color: var(--text-soft); font-weight: 500; margin-top: .12em; }
  .xname .xsub { color: var(--shine); font-weight: 600; font-size: .8em; }
  .xfav { display: inline-flex; color: #ffd27d; font-size: .76em; }
  .swatch { width: 30px; height: 18px; border-radius: 5px; display: inline-block; border: 1px solid #ffffff44; }
  .numedit { width: 5em; background: var(--surface-card); border: 1px solid var(--accent); color: #fff; border-radius: 7px; padding: 2px 8px; font-size: .8em; font-weight: 700; }
  .textedit { width: 18em; max-width: 40vw; background: var(--surface-card); border: 1px solid var(--accent); color: #fff; border-radius: 7px; padding: 2px 8px; font-size: .8em; }
  /* Suppress the default focus ring on elements that already show focus another way (inputs'
     accent border, the in-app .focused highlight used by controller/mouse nav)... */
  .numedit:focus, .textedit:focus,
  .badge:focus, .fpsbtn:focus,
  .xcat:focus, .xitem:focus { outline: none; }
  /* ...but show a clear accent ring for keyboard users (:focus-visible only).
     (.crow/.oskkey/.sortbtn/.cbtn rules live with the modal vocabulary in Modal.svelte.) */
  .numedit:focus-visible, .textedit:focus-visible,
  .badge:focus-visible, .fpsbtn:focus-visible,
  .xcat:focus-visible, .xitem:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  .xempty { padding: 1.6vh; color: var(--text-soft); font-size: max(16px, 2.8vh); }
  .xempty b { color: var(--accent); }

  /* z-index 70: toasts are transient alerts and must clear every overlay — the deck (40/41),
     the Now Playing transport scrim (44/45), and the boot-error panel (60). At the old
     stacking (2) a media-control error fired behind the open transport's scrim. */
  .toast { position: fixed; bottom: 7vh; left: 50%; transform: translateX(-50%); z-index: 70; background: var(--accent); color: #04121f; font-weight: 700; padding: .6em 1.4em; border-radius: 999px; box-shadow: 0 10px 40px color-mix(in srgb, var(--accent) 38%, transparent); font-size: max(clamp(14px, 1.6vw, 20px), 1.04vw); /* keeps its size on a 4K TV */ }
  .toast.err { background: var(--danger); color: #fff; bottom: calc(7vh + max(58px, 3.02vw)); box-shadow: 0 10px 40px #c0392b66; }

  /* Durable boot-failure panel (persists until retried, unlike the toasts above). */
  .boot-errors { position: fixed; top: 5vh; left: 50%; transform: translateX(-50%); z-index: 60;
    max-width: min(680px, 90vw); background: #1a0e0e; border: 2px solid var(--danger); border-radius: 16px;
    padding: 18px 24px; color: #f4e9e9; box-shadow: 0 18px 60px #00000088; }
  .boot-errors-hd { font-weight: 800; font-size: clamp(15px, 1.7vw, 21px); margin-bottom: 8px; }
  .boot-errors ul { margin: 0 0 14px; padding-left: 20px; font-size: clamp(13px, 1.4vw, 17px); line-height: 1.5; }
  .boot-retry { background: var(--danger); color: #fff; border: 0; border-radius: 999px; cursor: pointer;
    font: inherit; font-weight: 700; padding: 9px 22px; }
  .boot-retry:hover, .boot-retry:focus-visible { background: #d84a3b; outline: 2px solid #fff; }

  /* Now Playing card styles live in $lib/NowPlaying.svelte */
  /* Modal shell (.prefs*, backdrop, close) AND the shared modal-content vocabulary
     (.catlist/.crow/.cicon/.csearch/.phint/.osk* …) live in $lib/Modal.svelte — the
     in-page dialogs below (power, info, confirm, form) use those classes too. */
  .cwheel { width: 30px; height: 22px; padding: 0; border: 1px solid #ffffff55; border-radius: 5px; background: none; cursor: pointer; }
  .cwheel::-webkit-color-swatch-wrapper { padding: 0; }
  .cwheel::-webkit-color-swatch { border: none; border-radius: 4px; }

  .infogrid { display: grid; grid-template-columns: max-content minmax(0, 1fr); gap: .65em 1.5em; margin: .25em 0; align-items: baseline; }
  .infogrid dt { color: var(--text-muted); font-size: .94em; font-weight: 600; }
  .infogrid dd { margin: 0; overflow-wrap: anywhere; }
  /* .confirm-btns / .cbtn moved to the shared modal vocabulary in $lib/Modal.svelte
     (the info + confirm dialogs here and LauncherForm all draw from it); .frow lives
     in $lib/LauncherForm.svelte. */

  /* wizard styles live in $lib/Wizard.svelte; .wlead stays — the confirm modal uses it too */
  .wlead { margin: 0; color: #aab6c9; font-size: calc(max(15px, min(1.94vh, 1.09vw)) * var(--scale, 1.6) / 1.6); max-width: 34em; line-height: 1.5; }

  footer { height: 9vh; min-height: 42px; font-size: max(13px, 2.15vh); color: var(--text-soft); gap: 1em; }
  .position, .fhints, .fhints button { display: flex; align-items: center; }
  .position { gap: .8em; font-variant-numeric: tabular-nums; }
  .track { width: 6vw; background: #8392ab55; }
  .track span { display: block; min-width: 2px; height: max(2px, .25vh); background: var(--accent); }
  .fhints { margin-left: auto; gap: 2vw; }
  .fhints button { padding: .25em 0; gap: .58em; border: 0; background: none; cursor: pointer; color: inherit; font: inherit; font-weight: 550; }
  .fhints b { display: grid; place-items: center; border: .085em solid; border-radius: 50%; width: 1.32em; height: 1.32em; }
  .fhints .letter { font-size: .8em; font-weight: 700; line-height: 1; }
  .fhints .shoulder { font-size: .85em; width: 1.9em; border-radius: .45em; }
  .fhints button:hover, .clock:hover { color: var(--accent); }
  @media (max-aspect-ratio: 5/4) {
    .fhints button[title="F"], .fhints button[title="I"] { display: none; }
    .xmb { --axis: 18vw; --cw: 14vw; }
    .xclabel { font-size: 1.8vw; }
  }
  .fpsbtn { background: none; border: 0; color: inherit; font: inherit; cursor: pointer; padding: 0; font-variant-numeric: tabular-nums; }
  .fpsbtn:hover { color: var(--accent); }

  /* --- Now Playing transport overlay (controller-reachable media/app controls) --- */
  .np-scrim { position: fixed; inset: 0; z-index: 44; background: radial-gradient(ellipse 58% 44%, #080d19 36%, #03050bbd); border: 0; }
  .np-transport { position: fixed; inset: 0; z-index: 45; display: flex; flex-direction: column;
    align-items: center; justify-content: center; gap: 1.25em; pointer-events: none;
    font-size: clamp(2.5vh, min(2vh, 1.1vw) * var(--scale), 4vh); }
  .np-t-title { pointer-events: none; color: #fff; font-weight: 700; max-width: 80vw; text-align: center;
    overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .np-t-sub { color: #beccdf; font-weight: 500; }
  .np-t-row { display: flex; gap: .6em; pointer-events: auto; }
  .np-t-btn { display: flex; align-items: center; justify-content: center;
    width: min(2.8em, 11vw); aspect-ratio: 1; padding: 0; border-radius: .42em;
    border: 2px solid rgba(255,255,255,0.10); background: linear-gradient(160deg, #141a26, #0c1119);
    color: #e7ecf6; cursor: pointer; font-size: 1.2em;
    transition: transform .16s cubic-bezier(.2,.7,.2,1), border-color .16s, box-shadow .16s; }
  .np-t-btn.sel { transform: translateY(-.15em) scale(1.08); border-color: var(--shine);
    box-shadow: 0 0 0 .06em var(--accent), 0 .3em .9em color-mix(in srgb, var(--accent) 45%, transparent); }
  .np-t-hint { pointer-events: none; color: #cdd7e6; font-size: max(2.1vh, .68em); letter-spacing: .02em; margin: 0; }
  @media (prefers-reduced-motion: reduce) { .np-t-btn { transition: none !important; } }

  /* Respect reduced-motion: stop the looping Now-Playing spinner/EQ and the XMB slide/scale
     transitions for vestibular-sensitive users (the UI stays fully functional, just static).
     (The deck switcher's own reduced-motion rule lives in DeckSwitcher.svelte.) */
  @media (prefers-reduced-motion: reduce) {
    .xcats, .xitems, .xbg, .xitem, .xcat, .xcicon, .xthumb, .xtitle { transition: none !important; }
  }
</style>
