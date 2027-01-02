// Stands in for the Rust backend so the SvelteKit frontend can run in a plain browser
// (`bun run dev`) with no Tauri webview, no window, and no machine state.
//
// `@tauri-apps/api` is a thin shim: `invoke()` is `window.__TAURI_INTERNALS__.invoke(cmd, args)`
// and `listen()` is `invoke("plugin:event|listen", …)` with a callback id from
// `transformCallback`. Installing our own `__TAURI_INTERNALS__` before any app script runs
// therefore intercepts the whole IPC surface without touching production code.
//
// Two fidelity gaps are inherent to the browser and worth knowing when reading a screenshot:
//   • `omnideck://` art (Steam box art, media posters, cached wallpapers) is a Tauri custom
//     protocol — the browser can't resolve it, so the UI shows its name-tile fallback.
//   • `app_icon` favicons are fetched by the backend over the network; the mock returns none
//     by default, so app tiles render their built-in fallbacks.
// Everything else — layout, nav, modals, settings, media browse — is the real code path.
import type { Page } from "@playwright/test";
import type { App } from "../../src/lib/bindings/App";
import { type Backend, defaultBackend } from "./fixtures";

/** Test-side handle the mock exposes on `window` (see `emit` / `unmocked`). */
export type MockHandle = {
  /** Deliver a backend event (`app-exited`, `gamepad-event`, `guide-tap`, …); returns the listener count. */
  emit(event: string, payload: unknown): number;
  /** Commands the app called that the mock has no handler for — should stay empty. */
  unmocked: string[];
  /** Every command name invoked, in order. */
  calls: string[];
  /** What the handlers answer from; a test can change it while the page runs. */
  backend: Backend;
};

declare global {
  interface Window {
    __omnideckMock: MockHandle;
  }
}

/**
 * Install the fake backend into `page`, before any app script runs. `overrides` is shallow-
 * merged over `defaultBackend()`, so a test that only wants the wizard passes a patched
 * `config` and inherits everything else.
 */
export async function installTauriMock(page: Page, overrides: Partial<Backend> = {}): Promise<void> {
  const backend: Backend = { ...defaultBackend(), ...overrides };

  await page.addInitScript((be: Backend) => {
    const callbacks = new Map<number, (e: unknown) => void>(); // transformCallback id -> fn
    const listeners = new Map<string, Map<number, number>>(); // event -> (eventId -> callback id)
    const unmocked: string[] = [];
    const calls: string[] = [];
    let nextCallback = 1;
    let nextEvent = 1;

    // Mutations are accepted and dropped: the frontend re-reads its own state after a save,
    // so persisting them would only let one test leak into the next.
    const accept = () => null;

    // Takes a while, as with apps that are being closed first, or fails.
    const endSession = () => new Promise((done, fail) =>
      setTimeout(() => (be.sessionEnd.error ? fail(be.sessionEnd.error) : done(null)), be.sessionEnd.after));

    const handlers = {
      // --- boot ---
      get_capability: () => be.capability,
      get_config: () => be.config,
      // Like library::scan_without: the games of these launchers are not read.
      get_library: () => {
        const heroic = ["epic", "gog", "amazon"];
        const only = be.config.settings.launcher_only;
        return { ...be.library, games: be.library.games.filter((g) => !only.includes(heroic.includes(g.source) ? "heroic" : g.source)) };
      },
      get_apps: () => be.config.apps,
      get_catalog: () => be.catalog,
      in_gamescope_session: () => be.inSession,
      check_update: () => be.update,
      page_error: accept,

      pad_style: () => be.padStyle,

      // --- art & icons (see the header note on omnideck:// and favicons) ---
      get_art: (a: { path: string }) => be.art[a.path] ?? null,
      bg_image: (a: { path: string }) => (be.bgImageMs ? new Promise((r) => setTimeout(() => r(`${a.path}.prepared.jpg`), be.bgImageMs)) : null),
      grid_art: () => null,
      grid_art_for: () => null,
      app_icon: (a: { url: string }) => be.appIcons[a.url] ?? null,
      get_artwork: () => null,
      media_poster: () => null,

      // --- launching ---
      launch_game: accept,
      launch_library_game: accept,
      launch_command: (a: { id?: string }) => {
        // The backend's exit watcher runs before the command returns: its event can come first.
        if (be.exitsAtOnce && a.id) w.__omnideckMock.emit("app-exited", a.id);
        return null;
      },
      game_properties: accept,
      close_current_app: () => false,
      switch_app: () => be.switchResult,
      power_action: endSession,
      quit: endSession,

      // --- persistence ---
      // Only what get_library reads is kept.
      save_settings: (a: { patch: { launcher_only?: string[] } }) => {
        if (a.patch.launcher_only) be.config.settings.launcher_only = a.patch.launcher_only;
        return null;
      },
      save_appearance: accept,
      // Like config::push_app: a tile that is there already is not added twice.
      add_app: (a: { app: App }) => (be.config.apps = [...be.config.apps.filter((x) => x.id !== a.app.id), a.app]),
      remove_app: (a: { id: string }) => (be.config.apps = be.config.apps.filter((x) => x.id !== a.id)),
      set_enhancement: (a: { id: string; mode: App["enhancement"] }) =>
        (be.config.apps = be.config.apps.map((x) => (x.id === a.id ? { ...x, enhancement: a.mode } : x))),
      enhancement_blocker: () => be.enhancementBlocker,
      set_favorite: accept,
      add_recent_app: accept,
      backup_config: (a: { dest: string }) => a.dest,
      restore_config: () => be.config,

      // --- MPRIS / now playing ---
      media_now_playing: () => { const now = be.nowPlaying; return be.mediaMs ? new Promise((r) => setTimeout(() => r(now), be.mediaMs)) : now; },
      media_control: accept,
      keyboard_pictures: (a: { plain: string; lit: string }) => { be.keyboard = [a.plain, a.lit]; return null; },

      // --- media server ---
      media_available: () => be.mediaAvailable,
      media_sections: () => be.mediaSections,
      media_browse: (a: { parent: string }) => be.mediaBrowse[a.parent] ?? [],
      media_play: (a: { id: string }) => `${a.id}#1`,
      media_set_played: accept,

      // --- deck switcher ---
      deck_open: () => (be.deckOpenMs ? new Promise((r) => setTimeout(() => r(be.liveApps), be.deckOpenMs)) : be.liveApps),
      deck_list: () => { const now = be.liveApps; return be.deckListMs ? new Promise((r) => setTimeout(() => r(now), be.deckListMs)) : now; },
      deck_show: accept,
      deck_home: accept,
      deck_close: accept,
      deck_cancel: () => true,

      // --- sleep timer ---
      set_sleep_timer: (a: { minutes: number }) => ({ remaining_secs: a.minutes * 60, total_secs: a.minutes * 60 }),
      cancel_sleep_timer: () => false,
      get_sleep_timer: () => null,

      // --- idle power save (no gamescope here: never engages) ---
      set_power_save: () => false,

      // --- the event plugin behind listen()/unlisten() ---
      "plugin:event|listen": (a: { event: string; handler: number }) => {
        const id = nextEvent++;
        let byId = listeners.get(a.event);
        if (!byId) listeners.set(a.event, (byId = new Map()));
        byId.set(id, a.handler);
        return be.listenMs ? new Promise((r) => setTimeout(() => r(id), be.listenMs)) : id;
      },
      "plugin:event|unlisten": (a: { event: string; eventId: number }) => {
        listeners.get(a.event)?.delete(a.eventId);
        return null;
      },
      "plugin:event|emit": accept,
      "plugin:event|emit_to": accept,
    };
    // One lookup type for a table whose entries each want their own args shape.
    const table = handlers as unknown as Record<string, ((args: Record<string, unknown>) => unknown) | undefined>;

    // `@tauri-apps/api` declares these globals itself; alias rather than augment `Window`, so
    // the harness doesn't have to agree with its private shapes.
    const w = window as unknown as {
      __TAURI_INTERNALS__: unknown;
      __TAURI_EVENT_PLUGIN_INTERNALS__: unknown;
      __omnideckMock: MockHandle;
    };

    w.__TAURI_INTERNALS__ = {
      transformCallback(cb: (e: unknown) => void) {
        const id = nextCallback++;
        callbacks.set(id, cb);
        return id;
      },
      unregisterCallback(id: number) {
        callbacks.delete(id);
      },
      convertFileSrc(path: string, protocol = "asset") {
        const base = be.cef ? `http://${protocol}.localhost` : `${protocol}://localhost`;
        return `${base}/${encodeURIComponent(path)}`;
      },
      invoke(cmd: string, args?: Record<string, unknown>) {
        calls.push(cmd);
        const failing = be.failing?.[cmd];
        if (failing) return Promise.reject(failing);
        const handler = table[cmd];
        if (!handler) {
          // Loud, not silent: a new Tauri command that nobody taught the mock about shows up
          // in `window.__omnideckMock.unmocked` and fails the harness's own assertion.
          unmocked.push(cmd);
          return Promise.reject(new Error(`[tauri-mock] unmocked command: ${cmd}`));
        }
        try {
          return Promise.resolve(handler(args ?? {}));
        } catch (e) {
          return Promise.reject(e);
        }
      },
    };
    // `_unlisten()` calls this before its invoke; without it, component teardown throws.
    w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };

    w.__omnideckMock = {
      unmocked,
      calls,
      backend: be,
      emit(event: string, payload: unknown) {
        const byId = listeners.get(event);
        if (!byId) return 0;
        let delivered = 0;
        for (const [id, handlerId] of byId) {
          const cb = callbacks.get(handlerId);
          if (cb) {
            cb({ event, id, payload });
            delivered++;
          }
        }
        return delivered;
      },
    };
  }, backend);
}

/** Deliver a backend event to the running page (the mock's side of `tauri::Emitter`). */
export function emit(page: Page, event: string, payload: unknown = null): Promise<number> {
  return page.evaluate(([e, p]) => window.__omnideckMock.emit(e as string, p), [event, payload] as const);
}

/** Commands the app invoked that the mock doesn't implement — assert this stays empty. */
export function unmockedCommands(page: Page): Promise<string[]> {
  return page.evaluate(() => window.__omnideckMock.unmocked);
}
