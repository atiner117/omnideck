// What a screen reader has to say: the keys of the on-screen keyboard that are a symbol only, and the
// colour pickers in Settings.
import { expect, test } from "@playwright/test";
import { emit, installTauriMock, unmockedCommands } from "./mock/tauri";
import { defaultBackend } from "./mock/fixtures";

test.afterEach(async ({ page }) => {
  expect(await unmockedCommands(page)).toEqual([]);
});

test("symbol keys and colour pickers have names", async ({ page }) => {
  await installTauriMock(page);
  await page.goto("/");
  await expect(page.locator(".xitem").first()).toBeVisible();
  await page.keyboard.press("/");
  const osk = page.getByRole("group", { name: "On-screen keyboard" });
  for (const name of ["Space", "Delete", "Clear", "Search"]) await expect(osk.getByRole("button", { name, exact: true })).toHaveCount(1);
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await page.keyboard.press("p");
  for (const name of ["Accent color", "Background color"]) await expect(page.getByLabel(name, { exact: true })).toHaveCount(1);
});

test("the information sheet of the Media Library says where it comes from", async ({ page }) => {
  await installTauriMock(page);
  await page.goto("/");
  await expect(page.locator(".xitem").first()).toBeVisible();
  await page.keyboard.press("ArrowRight"); // Games -> Movies & TV
  await expect(page.locator(".xitem.focused .xname")).toContainText("Media Library");
  await page.keyboard.press("i");
  await expect(page.getByRole("dialog")).toContainText("Your media server");
  await expect(page.getByRole("dialog")).not.toContainText("Command");
});

const PICTURE = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==", "base64");
test("the star of a favourite with a long name is in view, in List and in Grid", async ({ page }) => {
  for (const layout of ["list", "grid"] as const) {
    const be = defaultBackend();
    be.config.appearance.layout = layout;
    const game = be.library.games[0];
    game.art_box = "/art/box.png"; // in Grid only a tile with a picture has its star in the line of the name
    game.name = "The Extraordinarily Long Adventures of Somebody Whose Name Never Ends, Collector's Edition, Part Two: The Return of the Very Long Name";
    be.config.favorites = [game.id];
    await installTauriMock(page, be);
    await page.route(/omnideck/, (r) => (/box\.png/.test(decodeURIComponent(r.request().url())) ? r.fulfill({ contentType: "image/png", body: PICTURE }) : r.fallback()));
    await page.goto("/");
    const tile = page.locator(layout === "list" ? ".lrow" : ".gtile", { hasText: "Extraordinarily" }).first();
    await expect(tile).toBeVisible();
    await tile.hover();
    const seen = await tile.evaluate((t) => {
      const star = t.querySelector(".lfav, .gname svg, .gfav")!.getBoundingClientRect(), box = t.getBoundingClientRect();
      const line = t.querySelector(".lname, .gname")!.getBoundingClientRect();
      return star.width > 0 && star.right <= Math.min(box.right, line.right) + 1;
    });
    expect(seen, layout).toBe(true);
  }
});

test("the selected card of the overview stays clear of the edge of the screen", async ({ page }) => {
  const be = defaultBackend();
  be.liveApps = Array.from({ length: 9 }, (_, i) => ({ group: i + 1, name: `App ${i + 1}`, id: `app${i + 1}#1`, game: false, closing: false, exec: [], window: null })) as unknown as typeof be.liveApps;
  await installTauriMock(page, be);
  await page.goto("/");
  await expect(page.locator(".xitem").first()).toBeVisible();
  await emit(page, "guide-hold", null);
  await expect(page.locator(".deck-card")).toHaveCount(10);
  const free = () => page.locator(".deck-card.sel").evaluate((e) => { const r = e.getBoundingClientRect(); return Math.min(r.left, innerWidth - r.right) / innerWidth; });
  for (const key of ["ArrowRight", "ArrowLeft"]) for (let i = 0; i < 9; i++) {
    await page.keyboard.press(key);
    await expect.poll(free, `${key} ${i + 1}`).toBeGreaterThan(0.04); // a TV can cut off 2 to 3 %
  }
});
