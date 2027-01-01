// Settings text fields, the launcher form, Help over a dialog, and the page behind a dialog.
// Each test failed on the code before its fix.
import { expect, test, type Page } from "@playwright/test";
import { emit, installTauriMock, unmockedCommands } from "./mock/tauri";
import { defaultBackend, PLAYING, type Backend } from "./mock/fixtures";

async function boot(page: Page, overrides: Partial<Backend> = {}): Promise<void> {
  await installTauriMock(page, overrides);
  // Keep the arguments of every save and launch, so a test can see what was sent.
  await page.addInitScript(() => {
    const w = window as unknown as { __TAURI_INTERNALS__: { invoke: (c: string, a?: unknown) => unknown }; __sent: [string, unknown][] };
    w.__sent = [];
    const invoke = w.__TAURI_INTERNALS__.invoke;
    w.__TAURI_INTERNALS__.invoke = (c, a) => {
      if (/^(save_|add_app|launch|power_action)/.test(c)) w.__sent.push([c, a]);
      return invoke(c, a);
    };
  });
  await page.goto("/");
  await expect(page.locator(".toast")).toHaveCount(0);
  await expect(page.locator(".xitem, .gtile, .lrow").first()).toBeVisible();
}
const sent = (page: Page) => page.evaluate(() => (window as unknown as { __sent: [string, unknown][] }).__sent.map(([c, a]) => `${c} ${JSON.stringify(a)}`));
const tap = async (page: Page, code: string) => {
  await emit(page, "gamepad-event", { kind: "button_pressed", code });
  await emit(page, "gamepad-event", { kind: "button_released", code });
};
/** Settings, cursor on the row whose label starts with `label`. */
async function toRow(page: Page, label: string): Promise<void> {
  await page.keyboard.press("p");
  const focused = page.locator(".xitem.focused .xname");
  for (let i = 0; i < 40 && !((await focused.textContent()) ?? "").trimStart().startsWith(label); i++) await page.keyboard.press("ArrowDown");
  await expect(focused).toContainText(label);
}

test.afterEach(async ({ page }) => {
  expect(await unmockedCommands(page)).toEqual([]);
});

test("Escape and the pad's East leave a settings field without saving it (FE-21)", async ({ page }) => {
  const be = defaultBackend();
  Object.assign(be.config.settings, { background_default: "image", background_image: "/pics/good.jpg" });
  await boot(page, { config: be.config });
  await toRow(page, "Background image");
  const field = page.locator("input.textedit");
  await page.keyboard.press("Enter");
  await expect(field).toBeFocused();
  await page.keyboard.type("/oops");
  await page.keyboard.press("Escape");
  await expect(field).toHaveCount(0);
  await page.keyboard.press("Enter");
  await expect(field).toBeFocused();
  await page.keyboard.type("/oops2");
  await tap(page, "East");
  await expect(field).toHaveCount(0);
  // Enter still saves what was typed.
  await page.keyboard.press("Enter");
  await field.fill("/pics/new.jpg");
  await page.keyboard.press("Enter");
  await expect.poll(() => sent(page)).toEqual(['save_settings {"patch":{"background_image":"/pics/new.jpg"}}']);
});

test("a SearXNG URL comes back after the pad cycles once round the providers (FE-22)", async ({ page }) => {
  const be = defaultBackend();
  Object.assign(be.config.settings, { search_mode: "searxng", search_provider: "https://searx.example/search?q=" });
  await boot(page, { config: be.config });
  await toRow(page, "Search provider");
  for (let i = 0; i < 6; i++) { await tap(page, "South"); await page.waitForTimeout(60); }
  await expect(page.locator(".xitem.focused .xsub")).toHaveText("SearXNG");
  await page.keyboard.press("ArrowDown");
  await expect(page.locator(".xitem.focused .xsub")).toContainText("https://searx.example/search?q=");
});

test("Add with an empty command keeps the form and what was typed (FE-23)", async ({ page }) => {
  await boot(page);
  await toRow(page, "Add custom launcher");
  await page.keyboard.press("Enter");
  await page.locator("#f-name").fill("My Thing");
  await page.getByRole("button", { name: "Add", exact: true }).click();
  await expect(page.locator("#f-name")).toHaveValue("My Thing");
  await expect(page.locator(".toast")).toContainText("Add a command");
  expect(await sent(page)).toEqual([]);
});

test("Help opened over the media library is drawn on top of it (FE-17)", async ({ page }) => {
  await boot(page);
  await page.keyboard.press("h");
  for (let i = 0; i < 6 && (await page.locator(".xcat.sel .xclabel").textContent()) !== "Movies & TV"; i++) await page.keyboard.press("ArrowRight");
  const tile = page.locator(".xitem", { hasText: "Media Library" });
  await tile.click();
  const media = page.getByRole("dialog");
  await expect(media).toHaveCount(1);
  const box = (await media.boundingBox())!;
  await page.keyboard.press("F1");
  await expect(page.getByRole("dialog", { name: /Controls/ })).toBeVisible();
  // What is drawn at the middle of the media dialog must be Help (or its backdrop), not the media list.
  const atMiddle = await page.evaluate(([x, y]) => {
    const e = document.elementFromPoint(x, y);
    return e?.closest('[aria-labelledby="dlg-help"]') ? "help" : e?.matches(".prefs-backdrop") ? e.getAttribute("aria-label") : e?.closest('[role="dialog"]')?.getAttribute("aria-labelledby") ?? e?.className;
  }, [box.x + box.width / 2, box.y + box.height / 2]);
  expect(["help", "Close help"]).toContain(atMiddle);
});

test("Tab and Shift+Tab out of the Power dialog reach no tile and no card, so Space launches and closes nothing (XF-10)", async ({ page }) => {
  await boot(page, { nowPlaying: [PLAYING], inSession: true });
  await expect(page.locator(".nowplaying")).toHaveCount(1);
  await page.getByRole("button", { name: "Power menu" }).click();
  await expect(page.locator("#dlg-power")).toBeVisible();
  for (let i = 0; i < 30; i++) {
    await page.keyboard.press(i < 15 ? "Shift+Tab" : "Tab");
    const outside = await page.evaluate(() => {
      const a = document.activeElement;
      return !!a && a !== document.body && !a.closest('[role="dialog"]') && !a.matches(".prefs-backdrop");
    });
    expect(outside).toBe(false);
  }
  await page.keyboard.press("Space");
  expect((await sent(page)).filter((c) => c.startsWith("launch"))).toEqual([]);
});

test("Help over the media library: Tab stays in Help, and the library has the focus back after it", async ({ page }) => {
  await boot(page);
  await page.keyboard.press("h");
  for (let i = 0; i < 6 && (await page.locator(".xcat.sel .xclabel").textContent()) !== "Movies & TV"; i++) await page.keyboard.press("ArrowRight");
  await page.locator(".xitem", { hasText: "Media Library" }).click();
  await expect(page.locator("#dlg-media")).toBeVisible();
  await page.keyboard.press("F1");
  await expect(page.locator("#dlg-help")).toBeVisible();
  const where = () => page.evaluate(() => document.activeElement?.closest('[role="dialog"]')?.getAttribute("aria-labelledby") ?? null);
  for (let i = 0; i < 12; i++) {
    await page.keyboard.press(i < 6 ? "Shift+Tab" : "Tab");
    expect(await where()).not.toBe("dlg-media");
  }
  await page.keyboard.press("Escape");
  await expect(page.locator("#dlg-help")).toHaveCount(0);
  await expect.poll(where).toBe("dlg-media");
  await page.keyboard.press("Tab");
  expect(await where()).toBe("dlg-media");
});

test("the overview over the media library: Tab stays in the overview, and the library has the focus back after it", async ({ page }) => {
  await boot(page, { inSession: true });
  await page.keyboard.press("h");
  for (let i = 0; i < 6 && (await page.locator(".xcat.sel .xclabel").textContent()) !== "Movies & TV"; i++) await page.keyboard.press("ArrowRight");
  await page.locator(".xitem", { hasText: "Media Library" }).click();
  await expect(page.locator("#dlg-media")).toBeVisible();
  await emit(page, "guide-hold", null);
  await expect(page.locator("section.deck")).toBeVisible();
  const where = () => page.evaluate(() => document.activeElement?.closest('[role="dialog"]')?.getAttribute("aria-labelledby") ?? null);
  for (let i = 0; i < 12; i++) {
    await page.keyboard.press(i < 6 ? "Shift+Tab" : "Tab");
    expect(await where()).not.toBe("dlg-media");
  }
  await page.keyboard.press("Escape");
  await expect(page.locator("section.deck")).toHaveCount(0);
  await expect.poll(where).toBe("dlg-media");
});

test("the focus goes back to the button that opened a dialog, once the page is no longer inert", async ({ page }) => {
  await boot(page);
  const opener = (name: string) => page.getByRole("button", { name, exact: true }).first();
  for (const [name, dialog] of [["Power menu", "#dlg-power"], ["Add apps", "#dlg-catalog"], ["Search", "#dlg-search"]]) {
    await opener(name).focus();
    await page.keyboard.press("Space");
    await expect(page.locator(dialog)).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.locator(dialog)).toHaveCount(0);
    await expect(opener(name)).toBeFocused();
  }
  // From one dialog to the next: the second one has the focus, not the button behind it.
  await opener("Power menu").focus();
  await page.keyboard.press("Space");
  await page.keyboard.press("Enter"); // Exit asks first
  await expect(page.locator("#dlg-confirm")).toBeVisible();
  await expect(page.locator('[aria-labelledby="dlg-confirm"]')).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(page.locator("#dlg-confirm")).toHaveCount(0);
  await expect(opener("Power menu")).toBeFocused();
});
