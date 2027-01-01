// Streaming apps on the TV: the choice in Settings, only where a TV is set up, and the page's
// own music while the TV shows something else.
import { expect, test, type Page } from "@playwright/test";
import { emit, installTauriMock, unmockedCommands } from "./mock/tauri";
import { defaultBackend } from "./mock/fixtures";

const press = async (page: Page, code: string) => {
  await emit(page, "gamepad-event", { kind: "button_pressed", code, value: 1 });
  await emit(page, "gamepad-event", { kind: "button_released", code, value: 0 });
};
const row = (page: Page) => page.locator(".xitem", { hasText: "Streaming apps open" });

async function settings(page: Page, tv: boolean) {
  const be = defaultBackend();
  be.config.has_tv = tv;
  await installTauriMock(page, be);
  await page.goto("/");
  await expect(page.locator(".xitem").first()).toBeVisible();
  for (let i = 0; i < 12 && !(await page.getByText("Navigation sounds").count()); i++) await press(page, "DPadRight");
  await expect(page.getByText("Add custom launcher")).toBeAttached();
}

test.afterEach(async ({ page }) => expect(await unmockedCommands(page)).toEqual([]));

test("with a TV set up, the pad switches streaming apps over and it is saved", async ({ page }) => {
  await settings(page, true);
  await expect(row(page)).toContainText("in the browser");
  for (let i = 0; i < 60 && !(await page.locator(".xitem.focused", { hasText: "Streaming apps open" }).count()); i++) await press(page, "DPadDown");
  await press(page, "South");
  await expect(row(page)).toContainText("on the TV");
  expect(await page.evaluate(() => window.__omnideckMock.calls.filter((c) => c.startsWith("save_settings")).length)).toBe(1);
});

test("without a TV there is no such row", async ({ page }) => {
  await settings(page, false);
  await expect(row(page)).toHaveCount(0);
});
