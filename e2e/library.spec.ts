// The games list while OmniDeck runs: installed, removed, a drive that is late.
import { expect, test, type Page } from "@playwright/test";
import { emit, installTauriMock, unmockedCommands } from "./mock/tauri";
import { defaultBackend, type Backend } from "./mock/fixtures";

async function boot(page: Page, overrides: Partial<Backend> = {}): Promise<void> {
  await installTauriMock(page, overrides);
  await page.goto("/");
  await expect(page.locator(".toast")).toHaveCount(0);
  await expect(page.locator(".xitem").first()).toBeVisible();
}

test.afterEach(async ({ page }) => expect(await unmockedCommands(page)).toEqual([]));

test("a game installed meanwhile shows up when OmniDeck is in front again", async ({ page }) => {
  await boot(page);
  const focused = page.locator(".xitem.focused");
  const scan = (change: "install" | "update" | "torn" | "pulled" | "remove") => page.evaluate((change) => {
    const { library } = window.__omnideckMock.backend;
    const all = ((window as { allGames?: typeof library.games }).allGames ??= library.games); // as it was at the start
    const [first] = all;
    if (change === "install") library.games = [...library.games, { ...first, id: "steam:1", appid: "1", source_id: "1", name: "AAA New" }];
    if (change === "update") library.games = library.games.map((g) => ({ ...g, installed: false }));
    if (change === "torn") Object.assign(library, { games: [], errors: ["parse libraryfolders.vdf"] });
    if (change === "pulled") Object.assign(library, { games: [{ ...first, id: "steam:2", appid: "2", source_id: "2", name: "AAB Later" }], errors: ["library USB is not mounted"] });
    if (change === "remove") Object.assign(library, { games: all, errors: [] });
    window.dispatchEvent(new Event("focus"));
  }, change);
  await emit(page, "gamepad-event", { kind: "button_pressed", code: "DPadDown" });
  await emit(page, "gamepad-event", { kind: "button_released", code: "DPadDown" });
  const at = await focused.innerText();
  await expect(page.locator(".xitem", { hasText: "AAA New" })).toHaveCount(0);
  await scan("install");
  await expect(page.locator(".xitem", { hasText: "AAA New" })).toHaveCount(1);
  expect(await focused.innerText()).toBe(at); // sorted in above the cursor
  for (const change of ["update", "torn"] as const) {
    await scan(change); // neither takes the games away
    await page.waitForTimeout(200);
    await expect(page.locator(".xitem", { hasText: "AAA New" })).toHaveCount(1);
  }
  await scan("pulled"); // a drive is gone: its games stay, and a new one still shows up
  await expect(page.locator(".xitem", { hasText: "AAB Later" })).toHaveCount(1);
  await expect(page.locator(".xitem", { hasText: "AAA New" })).toHaveCount(1);
  expect(await focused.innerText()).toBe(at);
  await scan("remove");
  await expect(page.locator(".xitem", { hasText: "AAA New" })).toHaveCount(0);
  expect(await focused.innerText()).toBe(at);
});

test("the games of a drive that comes up late appear by themselves", async ({ page }) => {
  const { library } = defaultBackend(), { name } = library.games[0];
  await page.clock.install();
  await boot(page, { library: { ...library, games: [], errors: ["library 'NAS' does not answer"] } });
  await expect(page.locator(".xitem", { hasText: name })).toHaveCount(0);
  await page.evaluate((library) => { window.__omnideckMock.backend.library = library; }, library);
  await page.clock.runFor(21_000);
  await expect(page.locator(".xitem", { hasText: name })).not.toHaveCount(0);
  const scans = () => page.evaluate(() => window.__omnideckMock.calls.filter((c) => c === "get_library").length);
  const done = await scans();
  await page.clock.runFor(60_000);
  expect(await scans()).toBe(done);
});
