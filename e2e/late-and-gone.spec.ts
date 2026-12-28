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
  await boot(page, { nowPlaying: null, mediaMs: 1500 }); // the first answer: nothing plays
  await emit(page, "media-changed", PLAYING); // and then music starts, before that answer is in
  await expect(page.locator(".nowplaying")).toHaveCount(1);
  await page.waitForTimeout(1800); // the old answer has come back by now
  await expect(page.locator(".nowplaying")).toHaveCount(1);
});
