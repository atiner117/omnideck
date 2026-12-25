// Streaming enhancement on a web tile: the choice in the info sheet, and what the user is told
// when the tile opens without it.
import { expect, test, type Page } from "@playwright/test";
import { emit, installTauriMock, unmockedCommands } from "./mock/tauri";
import { defaultBackend } from "./mock/fixtures";

const press = async (page: Page, code: string) => {
  await emit(page, "gamepad-event", { kind: "button_pressed", code, value: 1 });
  await emit(page, "gamepad-event", { kind: "button_released", code, value: 0 });
};
const calls = (page: Page, name: RegExp) => page.evaluate(
  (re) => window.__omnideckMock.calls.filter((c) => new RegExp(re).test(c)), name.source);
const toast = (page: Page) => page.locator(".toast:not(.err)");

/** Boot, with the cursor on the first web tile of the Music row. */
async function boot(page: Page, enhancementBlocker: string | null) {
  await installTauriMock(page, { ...defaultBackend(), inSession: true, enhancementBlocker });
  await page.goto("/");
  await expect(page.locator(".xitem").first()).toBeVisible();
  await press(page, "DPadRight");
  await press(page, "DPadRight");
  await expect(page.locator(".xitem.focused .xname")).toContainText("Spotify");
}

test.afterEach(async ({ page }) => expect(await unmockedCommands(page)).toEqual([]));

test("the sheet saves one tile's choice and shows only the selected button filled", async ({ page }) => {
  await boot(page, null);
  await press(page, "RightTrigger");
  const sheet = page.getByRole("dialog");
  const launch = sheet.getByRole("button", { name: /Launch/ });
  const choice = sheet.getByRole("button", { name: /Enhancement/ });
  await expect(choice).toHaveText("Enhancement: Off");
  const fill = (b: typeof launch) => b.evaluate((e) => getComputedStyle(e).backgroundColor);
  const filled = await fill(launch);
  expect(await fill(choice)).not.toBe(filled);
  await press(page, "DPadRight");
  expect(await fill(choice)).toBe(filled);
  expect(await fill(launch)).not.toBe(filled);

  await press(page, "South");
  await expect(choice).toHaveText("Enhancement: Auto");
  await expect(sheet).toContainText("Upscales a 1080p window");
  await press(page, "South");
  await expect(choice).toHaveText("Enhancement: NIS");
  expect(await calls(page, /^(set_enhancement|add_app|remove_app)/)).toEqual(["set_enhancement", "set_enhancement"]);
});

test("the sheet says beforehand when this display needs no upscaling", async ({ page }) => {
  await boot(page, "a 1920x1080 display needs no upscaling");
  await press(page, "RightTrigger");
  const sheet = page.getByRole("dialog");
  await expect(sheet).not.toContainText("needs no upscaling"); // Off promises nothing
  await press(page, "DPadRight");
  await press(page, "South");
  await expect(sheet).toContainText("Opens without enhancement for now: a 1920x1080 display needs no upscaling.");
  await expect(sheet).not.toContainText("Upscales a 1080p window");
});

test("a launch note waits until the user is back on Home", async ({ page }) => {
  await page.clock.install();
  await boot(page, null);
  await press(page, "South");
  await emit(page, "launch-note", "Opened without enhancement: test");
  await page.clock.runFor(60_000); // the app is in front all this time
  await expect(toast(page)).toHaveText("Opened without enhancement: test");
  await press(page, "DPadRight");
  await page.clock.runFor(6_000);
  await expect(toast(page)).toBeVisible();
  await page.clock.runFor(2_000);
  await expect(toast(page)).toHaveCount(0);

  // The same words again while the first timer is running: it must not clear the new note.
  await emit(page, "launch-note", "Opened without enhancement: test");
  await press(page, "DPadRight");
  await page.clock.runFor(5_000);
  await emit(page, "launch-note", "Opened without enhancement: test");
  await page.clock.runFor(60_000);
  await expect(toast(page)).toBeVisible();
});
