// Errors that nothing in the page caught.
import { expect, test, type Page } from "@playwright/test";
import { installTauriMock, unmockedCommands } from "./mock/tauri";
import { type Backend } from "./mock/fixtures";

async function boot(page: Page, overrides: Partial<Backend> = {}): Promise<void> {
  await installTauriMock(page, overrides);
  await page.goto("/");
  await expect(page.locator(".toast")).toHaveCount(0);
  await expect(page.locator(".xitem").first()).toBeVisible();
}

test.afterEach(async ({ page }) => expect(await unmockedCommands(page)).toEqual([]));

test("an error of the page reaches the log", async ({ page }) => {
  await boot(page);
  const logged = () => page.evaluate(() => window.__omnideckMock.calls.filter((c) => c === "page_error").length);
  expect(await logged()).toBe(0);
  await page.evaluate(() => { setTimeout(() => { throw new Error("on purpose"); }); void Promise.reject(new Error("also")); });
  await expect.poll(logged).toBe(2);
});
