// Answers that come back late, and a pad that goes away: none of them may undo what the user did
// meanwhile. Each test failed on the code before its fix.
import { expect, test, type Page } from "@playwright/test";
import { emit, installTauriMock, unmockedCommands } from "./mock/tauri";
import { LIVE_APPS, PLAYING, defaultBackend, type Backend } from "./mock/fixtures";

async function boot(page: Page, overrides: Partial<Backend> = {}): Promise<void> {
  await installTauriMock(page, overrides);
  await page.goto("/");
  await expect(page.locator(".xitem").first()).toBeVisible();
}
const pad = (page: Page, kind: string, code = "") => emit(page, "gamepad-event", { kind, code });

test.afterEach(async ({ page }) => {
  expect(await unmockedCommands(page)).toEqual([]);
});

test("a late overview refresh does not put exited apps on a reopened overview (XF-18)", async ({ page }) => {
  await boot(page, { liveApps: LIVE_APPS, deckListMs: 800 });
  await emit(page, "guide-hold", null);
  const cards = page.locator(".deck-card");
  await expect(cards).toHaveCount(3); // Home and the two live apps
  await emit(page, "app-exited", "nothing-that-runs"); // a refresh goes out, answered in 800 ms
  await emit(page, "guide-tap", null); // dismiss
  await expect(page.locator("section.deck")).toHaveCount(0);
  await page.evaluate(() => { window.__omnideckMock.backend.liveApps = []; }); // every app is gone now
  await emit(page, "guide-hold", null);
  await expect(page.locator("section.deck")).toBeVisible();
  await expect(cards).toHaveCount(1); // Home only
  await page.waitForTimeout(1200); // the old refresh has come back by now
  await expect(cards).toHaveCount(1);
});

test("a page that is loaded again shows the cards of what is still open, and takes no id twice", async ({ page }) => {
  const live = [{ group: 4907, name: "Spotify", id: "spotify-web#3" }, { group: 4821, name: "ELDEN RING", id: "steam:1245620#2" }];
  await boot(page, { openCards: live, inSession: true });
  const cards = page.locator(".nowplaying");
  await expect(cards).toHaveText([/Running.*Spotify/, /Game running.*ELDEN RING/]);
  await page.evaluate(() => { const m = window.__omnideckMock as unknown as { ids: string[] }; m.ids = []; const t = (window as unknown as { __TAURI_INTERNALS__: { invoke: (c: string, a: { id?: string }) => unknown } }).__TAURI_INTERNALS__;
    const real = t.invoke; t.invoke = (c, a) => { if (c === "launch_command" && a.id) m.ids.push(a.id); return real(c, a); }; });
  await pad(page, "button_pressed", "DPadRight");
  await pad(page, "button_released", "DPadRight");
  await pad(page, "button_pressed", "DPadRight"); // Games, Movies & TV, Music
  await pad(page, "button_released", "DPadRight");
  await pad(page, "button_pressed", "South");
  await expect.poll(() => page.evaluate(() => (window.__omnideckMock as unknown as { ids: string[] }).ids)).toEqual(["spotify-web#4"]);
  await emit(page, "app-exited", "steam:1245620#2");
  await expect(cards.filter({ hasText: "ELDEN RING" })).toHaveCount(0);
});

test("a game that starts long after its launch was given up has its card again", async ({ page }) => {
  await boot(page, { inSession: true });
  await emit(page, "app-exited", "steam:1245620#1"); // given up
  await emit(page, "app-came-late", { group: 4821, name: "ELDEN RING", id: "steam:1245620#1" });
  await expect(page.locator(".nowplaying")).toHaveText([/Game running.*ELDEN RING/]);
  await emit(page, "app-exited", "steam:1245620#1");
  await expect(page.locator(".nowplaying")).toHaveCount(0);
});

test("a game that comes late to a page that was loaded again keeps its card when its tile is pressed", async ({ page }) => {
  await boot(page, { inSession: true });
  await page.evaluate(() => { const m = window.__omnideckMock as unknown as { ids: string[] }; m.ids = []; const t = (window as unknown as { __TAURI_INTERNALS__: { invoke: (c: string, a: { launchId?: string; id?: string }) => unknown } }).__TAURI_INTERNALS__;
    const real = t.invoke; t.invoke = (c, a) => { if (c.startsWith("launch_")) m.ids.push(JSON.stringify(a)); return real(c, a); }; });
  const name = (await page.locator(".xitem.focused .xname").first().innerText()).trim();
  await page.keyboard.press("Enter"); // the first launch of this page
  const asked = () => page.evaluate(() => (window.__omnideckMock as unknown as { ids: string[] }).ids.join());
  await expect.poll(asked).toContain("#1");
  const base = /"([^"]+)#1"/.exec(await asked())![1];
  await emit(page, "app-exited", `${base}#1`);
  await emit(page, "app-came-late", { group: 4821, name, id: `${base}#7` }); // launched before the page was loaded again
  await expect(page.locator(".nowplaying")).toHaveCount(1);
  await page.waitForTimeout(1500);
  await page.keyboard.press("Enter");
  await expect.poll(asked).toContain("#8");
});

test("clearing the background image while it is prepared keeps it cleared (XF-20)", async ({ page }) => {
  const be = defaultBackend();
  Object.assign(be.config.settings, { background_default: "image", background_image: "/pics/a.jpg" });
  await boot(page, { config: be.config, bgImageMs: 2500 });
  await page.keyboard.press("p");
  const focused = page.locator(".xitem.focused .xname");
  for (let i = 0; i < 40 && !((await focused.textContent()) ?? "").trimStart().startsWith("Background image"); i++) await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await page.locator("input.textedit").fill("");
  await page.keyboard.press("Enter");
  await expect(page.locator(".xitem.focused .xsub")).toContainText("(none)");
  await page.waitForTimeout(3000); // the request for /pics/a.jpg has answered
  await expect(page.locator(".xbg.base")).toHaveCount(0);
});

test("a pad that goes away while the screen is dimmed stops the held direction (XF-21)", async ({ page }) => {
  await page.clock.install();
  const { config } = defaultBackend();
  Object.assign(config.screensaver, { enabled: true, idle_dim_secs: 1, ken_burns_secs: 30, blank_secs: 60 });
  await boot(page, { config });
  const at = () => page.locator(".xitem.focused .xname").first().innerText();
  await pad(page, "button_pressed", "DPadDown"); // held down, and never let go
  await page.clock.runFor(2500);
  await expect(page.getByTestId("screensaver")).toHaveClass(/s-(dim|blank)/);
  await pad(page, "disconnected");
  await page.clock.runFor(100);
  const after = await at();
  await page.clock.runFor(2000);
  expect(await at()).toBe(after);
});

test("an app that ends before its launch has answered leaves no card behind (XF-19)", async ({ page }) => {
  await boot(page, { exitsAtOnce: true });
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ArrowRight"); // Games -> Movies & TV -> Music -> Apps
  await page.keyboard.press("Enter");
  await expect.poll(() => page.evaluate(() => window.__omnideckMock.calls.filter((c) => c === "launch_command").length)).toBe(1);
  await page.waitForTimeout(500);
  await expect(page.locator(".nowplaying")).toHaveCount(0);
});

test("a slow first media answer does not hide music that started meanwhile (XF-17)", async ({ page }) => {
  await boot(page, { nowPlaying: [], mediaMs: 1500 }); // the first answer: nothing plays
  await emit(page, "media-changed", [PLAYING]); // and then music starts, before that answer is in
  await expect(page.locator(".nowplaying")).toHaveCount(1);
  await page.waitForTimeout(1800); // the old answer has come back by now
  await expect(page.locator(".nowplaying")).toHaveCount(1);
});

test("an id twice in the config or the library does not empty a rail (FE-19)", async ({ page }) => {
  const be = defaultBackend();
  be.config.apps = [...be.config.apps, { ...be.config.apps[0], name: "Copy" }];
  be.library.games = [...be.library.games, { ...be.library.games[0] }];
  await boot(page, { config: be.config, library: be.library });
  await page.keyboard.press("h"); await page.keyboard.press("ArrowRight");
  await expect(page.locator(".xcat.sel .xclabel")).toHaveText("Games");
  await expect(page.locator(".xitem").first()).toBeVisible();
});

test("a tile of one's own with the id of the Media Library does not empty Movies & TV or Home", async ({ page }) => {
  const be = defaultBackend();
  be.config.apps = [...be.config.apps, { ...be.config.apps[0], id: "media-library", name: "My films", category: "video" }];
  be.config.favorites = ["media-library", ...be.config.favorites];
  const errors: string[] = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await boot(page, { config: be.config });
  await page.keyboard.press("h");
  await expect(page.locator(".xitem").first()).toBeVisible();
  for (let i = 0; i < 6 && (await page.locator(".xcat.sel .xclabel").textContent()) !== "Movies & TV"; i++) await page.keyboard.press("ArrowRight");
  await expect(page.locator(".xcat.sel .xclabel")).toHaveText("Movies & TV");
  await expect(page.locator(".xitem").first()).toBeVisible();
  expect(errors).toEqual([]);
});

test("a page that goes away before its listeners answer leaves none behind (XF-22)", async ({ page }) => {
  await boot(page, { listenMs: 1500 });
  await page.waitForTimeout(2000); // every listen() of the page on screen has answered
  const once = await emit(page, "app-exited", "nothing-that-runs");
  // A second page, from the same modules the dev server gave the app, goes away again while its
  // listen() calls are still out (a remount, a fast reload in development).
  const extra = await page.evaluate(async () => {
    const urls = performance.getEntriesByType("resource").map((e) => e.name);
    const svelteUrl = urls.find((u) => /\/deps\/svelte\.js/.test(u));
    const pageUrl = urls.find((u) => u.includes("/src/routes/+page.svelte"));
    if (!svelteUrl || !pageUrl) return `missing module: ${svelteUrl} ${pageUrl}`;
    const { mount, unmount } = await import(/* @vite-ignore */ svelteUrl);
    const Page = (await import(/* @vite-ignore */ pageUrl)).default;
    const at = document.createElement("div");
    const copy = mount(Page, { target: at, props: {} });
    await new Promise((r) => setTimeout(r, 300));
    await unmount(copy);
    return "ok";
  });
  expect(extra).toBe("ok");
  await page.waitForTimeout(2000); // the copy's listen() calls have answered
  expect(await emit(page, "app-exited", "nothing-that-runs")).toBe(once);
});

test("retrying a failed library keeps the settings on screen (XF-9)", async ({ page }) => {
  await boot(page, { failing: { get_library: "steam: libraryfolders.vdf unreadable" } });
  await expect(page.locator(".boot-errors")).toBeVisible();
  const before = await page.evaluate(() => document.documentElement.dataset.theme);
  await page.keyboard.press("p");
  const focused = page.locator(".xitem.focused .xname");
  for (let i = 0; i < 40 && !((await focused.textContent()) ?? "").trimStart().startsWith("Theme"); i++) await page.keyboard.press("ArrowDown");
  await expect(focused).toContainText("Theme");
  await page.keyboard.press("Enter"); // the mock drops the save: the file still has the old theme
  const theme = () => page.evaluate(() => document.documentElement.dataset.theme);
  await expect.poll(theme).not.toBe(before);
  const chosen = await theme();
  const configReads = () => page.evaluate(() => window.__omnideckMock.calls.filter((c) => c === "get_config").length);
  const libraryReads = () => page.evaluate(() => window.__omnideckMock.calls.filter((c) => c === "get_library").length);
  const reads = await configReads(); // the page's and the screensaver's
  await page.evaluate(() => { delete window.__omnideckMock.backend.failing; });
  await page.keyboard.press("F5");
  await expect(page.locator(".boot-errors")).toHaveCount(0);
  expect(await libraryReads()).toBe(2);
  expect(await configReads()).toBe(reads);
  await page.waitForTimeout(300);
  expect(await theme()).toBe(chosen);
});
