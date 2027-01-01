// A TV is often up before its Wi-Fi: what has no picture yet is asked for again later.
import { expect, test } from "@playwright/test";
import { defaultBackend } from "./mock/fixtures";
import { installTauriMock } from "./mock/tauri";

test("a picture that did not come is asked for again, but not on every move", async ({ page }) => {
  const be = defaultBackend();
  const site = "https://one.example/";
  be.config.apps = ["a", "b"].map((id) => ({
    id, name: `Site ${id}`, icon: "🎬", exec: ["BROWSER", id === "a" ? site : "https://two.example/"], accent: "#336699", category: "games",
  }));
  be.config.has_steamgriddb_key = true;
  be.library.games = be.library.games.slice(0, 1).map((g) => ({ ...g, art_box: null, art_header: null }));
  await page.clock.install();
  await installTauriMock(page, be);
  await page.goto("/");
  const asked = (cmd: string) => page.evaluate((c) => window.__omnideckMock.calls.filter((x) => x.startsWith(c)).length, cmd);
  const move = async () => { for (const k of ["ArrowDown", "ArrowUp"]) { await page.keyboard.press(k); await page.clock.runFor(200); } };
  await page.clock.runFor(1000);
  await expect.poll(() => asked("grid_art")).toBe(1);
  const icons = await asked("app_icon");
  await move();
  expect([await asked("app_icon"), await asked("grid_art")]).toEqual([icons, 1]);
  await expect(page.locator("img.appicon")).toHaveCount(0);

  // The network is there.
  await page.evaluate((url) => {
    window.__omnideckMock.backend.appIcons[url] =
      "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
  }, site);
  await page.clock.runFor(61_000);
  await move();
  await expect(page.locator("img.appicon")).toHaveCount(1);
  expect(await asked("grid_art")).toBe(2);
});

test("a poster that is still on its way is not asked for twice", async ({ page }) => {
  await page.clock.install();
  await installTauriMock(page, { ...defaultBackend(), posterMs: 5000 });
  await page.goto("/");
  const asked = () => page.evaluate(() => window.__omnideckMock.calls.filter((x) => x === "media_poster").length);
  const open = async () => {
    await page.getByRole("button", { name: "Movies & TV" }).click();
    await page.getByRole("button", { name: /Media Library/ }).click();
    await page.clock.runFor(300);
    await expect(page.locator(".mposter").first()).toBeVisible();
  };
  const close = async () => { await page.keyboard.press("Escape"); await page.clock.runFor(300); };
  await open();
  const once = await asked();
  expect(once).toBeGreaterThan(0);
  await close();
  await open();
  expect(await asked()).toBe(once);
  // Answered: none. Opening it again was a wish to try again, and nobody moves the cursor now.
  await page.clock.runFor(6000);
  expect(await asked()).toBe(once * 2);
  await page.clock.runFor(30_000); // those have none either: not again and again
  expect(await asked()).toBe(once * 2);
});
