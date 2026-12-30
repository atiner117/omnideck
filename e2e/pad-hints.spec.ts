// The on-screen hints name the buttons of the pad in use, and change while they are on screen.
import { expect, test, type Page } from "@playwright/test";
import { emit, installTauriMock, unmockedCommands } from "./mock/tauri";
import { LIVE_APPS, defaultBackend, type Backend } from "./mock/fixtures";

async function boot(page: Page, overrides: Partial<Backend> = {}): Promise<void> {
  await installTauriMock(page, overrides);
  await page.goto("/");
  await expect(page.locator(".xitem, .xempty, .wizard").first()).toBeVisible();
}
const footer = (page: Page) => page.locator(".fhints");
const press = (page: Page, code: string) => emit(page, "gamepad-event", { kind: "button_pressed", code });

test.afterEach(async ({ page }) => {
  expect(await unmockedCommands(page)).toEqual([]);
});

test("the footer follows the pad in use, live", async ({ page }) => {
  await boot(page);
  await expect(footer(page).locator("svg")).toHaveCount(2); // the drawn ✕ and □, before any pad
  await expect(footer(page)).toContainText("R1");
  for (const [style, text] of [["xbox", /A\s*Open\s*X\s*(Unf|F)avorite\s*RB\s*Info/], ["nintendo", /B\s*Open\s*Y\s*(Unf|F)avorite\s*R\s*Info/]] as const) {
    await emit(page, "pad-style", style);
    await expect(footer(page)).toHaveText(text);
    await expect(footer(page).locator("svg")).toHaveCount(0);
  }
  await emit(page, "pad-style", "playstation");
  await expect(footer(page).locator("svg")).toHaveCount(2);
});

test("a pad that was there before the page is asked for, and the phone remote changes nothing", async ({ page }) => {
  await boot(page, { padStyle: "xbox" });
  await expect(footer(page)).toContainText("RB");
  await emit(page, "gamepad-event", { kind: "button_pressed", code: "DPadDown", value: 1, gamepad: "remote", name: "Phone Remote" });
  await emit(page, "gamepad-event", { kind: "button_released", code: "DPadDown", value: 0, gamepad: "remote", name: "Phone Remote" });
  await expect(footer(page)).toContainText("RB");
});

test("open dialogs and the overview switch too, and Xbox names leave no shape behind", async ({ page }) => {
  await boot(page, { padStyle: "xbox", inSession: true, liveApps: LIVE_APPS });
  const main = page.locator("main");
  await page.keyboard.press("?");
  await expect(page.locator(".helpgrid")).toContainText("Guide hold");
  await expect(page.locator(".phint")).toHaveText("Esc/B close");
  await expect(main).not.toContainText(/[◯□△]/);
  await emit(page, "pad-style", "playstation");
  await expect(page.locator(".phint")).toHaveText("Esc/◯ close");
  await expect(page.locator(".helpgrid")).toContainText("PS hold");
  await press(page, "East");
  await emit(page, "pad-style", "xbox");

  await page.keyboard.press("/");
  await expect(page.locator(".phint")).toContainText("D-pad + A to type");
  await expect(page.locator(".osk")).toContainText("✕"); // a key of the on-screen keyboard, not a hint
  await press(page, "East");

  await emit(page, "guide-hold");
  await expect(page.locator(".deck-hint")).toContainText("A / Enter open · ↓ then A, View / Delete close app · B / Esc back");
  await expect(page.locator(".deck-x").first()).toHaveText("Close ELDEN RING"); // no ✕: on a PlayStation pad that opens the card
  await emit(page, "pad-style", "nintendo");
  await expect(page.locator(".deck-hint")).toContainText("B / Enter open · ↓ then B, − / Delete close app · A / Esc back");
});

test("the first-run questions name the buttons of the pad", async ({ page }) => {
  const { config } = defaultBackend();
  config.settings.onboarded = false;
  await boot(page, { config, padStyle: "nintendo" });
  await expect(page.locator(".wnav")).toHaveText("Press Enter / B to continue");
  await press(page, "South"); // the position still decides what a press does
  await expect(page.locator(".wnav")).toContainText("Esc / A back");
});
