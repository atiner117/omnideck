// Dialogs and lists that grow with the screen and the Size setting (a 4K TV, overscan, the Light
// theme), and the search dialog that must keep results in view while its keyboard grows.
import { expect, test, type Page } from "@playwright/test";
import { emit, installTauriMock, unmockedCommands } from "./mock/tauri";
import { LIVE_APPS, defaultBackend, type Backend } from "./mock/fixtures";

/** Install the mock, load the app, and wait for the first render past boot. */
async function boot(page: Page, overrides: Partial<Backend> = {}): Promise<void> {
  await installTauriMock(page, overrides);
  await page.goto("/");
  await expect(page.locator(".toast")).toHaveCount(0);
  await expect(page.locator(".xitem, .gtile, .lrow, .xempty, .wizard").first()).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
}

/** Separate presses must not be throttled like a held key. */
async function nav(page: Page, key: string, times = 1): Promise<void> {
  for (let i = 0; i < times; i++) await page.keyboard.press(key);
}

test.afterEach(async ({ page }) => {
  expect(await unmockedCommands(page)).toEqual([]);
});
/** Smallest font size of the visible text inside `sel`, in px. */
async function smallestText(page: Page, sel: string): Promise<number> {
  return page.locator(sel).first().evaluate((root) => {
    let lo = Infinity;
    const walk = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    for (let n = walk.nextNode(); n; n = walk.nextNode()) {
      const el = n.parentElement;
      if (!el || !n.textContent?.trim()) continue;
      const b = el.getBoundingClientRect();
      if (b.width && b.height) lo = Math.min(lo, parseFloat(getComputedStyle(el).fontSize));
    }
    return lo;
  });
}

// FE-13 / the 4K TV: every dialog, the overview and the List layout stopped at 1080p
// sizes (13 px hints, 0.6% of a 4K screen). The bar the sheets above already meet is 2% of the
// height at the default Size, checked here for all of them at both resolutions.
for (const height of [1080, 2160]) {
  test(`every dialog, the overview and List are readable at ${height}p`, async ({ page }) => {
    await page.setViewportSize({ width: height * 16 / 9, height });
    const bar = height * .02 - .05; // .02 of the height; the em math lands a hair under on some engines
    const be = defaultBackend();
    be.config.appearance = { layout: "list" };
    await boot(page, { config: be.config, liveApps: LIVE_APPS, inSession: true, switchResult: "nothing" });
    expect(await smallestText(page, ".lrow")).toBeGreaterThanOrEqual(bar);
    for (const [open, sel] of [["/", "dlg-search"], ["a", "dlg-catalog"], ["?", "dlg-help"], ["i", "dlg-info"]]) {
      await page.keyboard.press(open);
      await expect(page.getByRole("dialog")).toBeVisible();
      expect(await smallestText(page, ".prefs"), sel).toBeGreaterThanOrEqual(bar);
      expect(await page.locator(".prefs").evaluate((d) => d.scrollWidth <= d.clientWidth), sel).toBe(true);
      await page.keyboard.press("Escape");
      await expect(page.getByRole("dialog")).toHaveCount(0);
    }
    await page.getByRole("button", { name: "Power menu" }).click();
    expect(await smallestText(page, ".prefs"), "power").toBeGreaterThanOrEqual(bar);
    await page.keyboard.press("Escape");
    await page.keyboard.press("h");
    await nav(page, "ArrowRight", 2); // Home -> Games -> Movies & TV
    await page.locator(".lrow").first().click(); // the Media Library
    await expect(page.locator("#dlg-media")).toBeVisible();
    expect(await smallestText(page, ".prefs"), "media").toBeGreaterThanOrEqual(bar);
    await page.keyboard.press("Escape");
    await emit(page, "guide-hold", null);
    await expect(page.locator("section.deck")).toBeVisible();
    expect(await smallestText(page, "section.deck"), "overview").toBeGreaterThanOrEqual(bar);
    await page.keyboard.press("Escape");
    // The toast is not checked here: open PR #127 sizes it for 4K on its own.
  });
}

// Search at every Size, also inside an overscan safe area: the on-screen keyboard grows with the
// text, and at Huge it once took the whole height, so nothing typed showed a result.
for (const [w, h] of [[1920, 1080], [1280, 720]] as const) {
  test(`search keeps at least three results in view at every Size, ${h}p`, async ({ page }) => {
    await page.setViewportSize({ width: w, height: h });
    const seen: string[] = [];
    for (const overscan of [0, 5, 8]) for (const size of ["small", "medium", "large", "huge"]) {
      const be = defaultBackend();
      Object.assign(be.config.settings, { ui_scale: size, overscan_pct: overscan });
      await boot(page, { config: be.config });
      await emit(page, "gamepad-event", { kind: "button_pressed", code: "Select" });
      await emit(page, "gamepad-event", { kind: "button_released", code: "Select" });
      await page.keyboard.type("e");
      await expect(page.locator(".prefs .catlist .crow").first()).toBeVisible();
      const rows = await page.evaluate(() => {
        const l = document.querySelector(".prefs .catlist")!.getBoundingClientRect();
        let n = 0;
        for (const r of document.querySelectorAll(".prefs .catlist .crow")) {
          const b = r.getBoundingClientRect();
          n += Math.max(0, Math.min(b.bottom, l.bottom) - Math.max(b.top, l.top)) / b.height;
        }
        return n;
      });
      // The dialog itself stays inside the safe area, keys included.
      const fits = await page.locator(".prefs").evaluate((d) => d.scrollHeight <= d.clientHeight + 1);
      seen.push(`${size}/${overscan}%: ${rows.toFixed(1)} rows${fits ? "" : ", scrolls"}`);
    }
    console.log(`search rows ${w}x${h}: ${seen.join(", ")}`);
    expect(seen.filter((s) => !/: ([3-9]|\d\d)\.\d rows$/.test(s))).toEqual([]);
  });
}

test("dialogs stay inside the overscan safe area (FE-18)", async ({ page }) => {
  await page.setViewportSize({ width: 1920, height: 1080 });
  const be = defaultBackend();
  Object.assign(be.config.settings, { overscan_pct: 8, ui_scale: "large" });
  await boot(page, { config: be.config });
  const safe = (await page.locator("main").boundingBox())!;
  for (const open of ["/", "a", "?"]) {
    await page.keyboard.press(open);
    const d = (await page.locator(".prefs").boundingBox())!;
    expect(d.y, open).toBeGreaterThanOrEqual(safe.y - 1);
    expect(d.y + d.height, open).toBeLessThanOrEqual(safe.y + safe.height + 1);
    expect(d.x + d.width, open).toBeLessThanOrEqual(safe.x + safe.width + 1);
    await page.keyboard.press("Escape");
    await expect(page.locator(".prefs")).toHaveCount(0);
  }
});

test("with many apps the overview's last card can be reached on screen (FE-18)", async ({ page }) => {
  await page.setViewportSize({ width: 1920, height: 1080 });
  const many = Array.from({ length: 7 }, (_, i) => ({ group: 6000 + i, name: `App ${i + 1}`, id: `app-${i + 1}` }));
  await boot(page, { liveApps: many });
  await emit(page, "guide-hold", null);
  await expect(page.locator("section.deck")).toBeVisible();
  await nav(page, "ArrowRight", 7);
  const last = page.locator(".deck-card.sel");
  await expect(last).toContainText("App 7");
  await last.scrollIntoViewIfNeeded();
  const b = (await last.boundingBox())!;
  expect(b.x + b.width).toBeLessThanOrEqual(1920 + 8); // the picked card is scaled 1.03; before the fix it ended at 2035
});

test("a film in the overview does not look like a game", async ({ page }) => {
  await boot(page, { liveApps: [{ group: 6001, name: "Dune: Part Two", id: "media-a1b2#3" }, { group: 6002, name: "ELDEN RING", id: "steam:1245620#1" }] });
  await emit(page, "guide-hold", null);
  await expect(page.locator(".deck-card .deck-icon")).toHaveText(["⌂", "🎬", "🎮"]);
});

test("the overview over List and an open dialog is a dialog of its own and hides what is behind", async ({ page }) => {
  const be = defaultBackend();
  be.config.appearance = { layout: "list" };
  await boot(page, { config: be.config, liveApps: LIVE_APPS });
  await page.keyboard.press("a");
  await expect(page.locator("#dlg-catalog")).toBeVisible();
  await emit(page, "guide-hold", null);
  await expect(page.getByRole("dialog", { name: "Task overview" })).toBeVisible();
  // The rows behind showed through the hint line at the old 0.78.
  const alpha = await page.locator(".deck-scrim").evaluate((el) => Number(getComputedStyle(el).backgroundColor.match(/[\d.]+(?=\))/)?.[0] ?? 1));
  expect(alpha).toBeGreaterThanOrEqual(0.9);
});

test("the Size setting reaches the dialogs", async ({ page }) => {
  const sizeAt = async (ui_scale: string) => {
    const be = defaultBackend();
    be.config.settings.ui_scale = ui_scale;
    await boot(page, { config: be.config });
    await page.keyboard.press("/");
    const px = await page.locator(".prefs .cname").first().evaluate((e) => parseFloat(getComputedStyle(e).fontSize));
    await page.keyboard.press("Escape");
    return px;
  };
  const [small, medium, huge] = [await sizeAt("small"), await sizeAt("medium"), await sizeAt("huge")];
  expect(small).toBeLessThan(medium);
  expect(huge).toBeGreaterThan(medium);
});

