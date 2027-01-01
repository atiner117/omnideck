// What a screen reader has to say: the keys of the on-screen keyboard that are a symbol only, and the
// colour pickers in Settings.
import { expect, test } from "@playwright/test";
import { installTauriMock, unmockedCommands } from "./mock/tauri";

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
