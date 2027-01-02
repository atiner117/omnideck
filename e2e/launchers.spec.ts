// Games of emulators and other launchers: in the Games list, or only behind the launcher's tile.
import { expect, test, type Page } from "@playwright/test";
import { installTauriMock, unmockedCommands } from "./mock/tauri";
import { defaultBackend, ps2Game, type Backend } from "./mock/fixtures";

const PCSX2 = { ...defaultBackend().catalog[0], id: "pcsx2", name: "PCSX2", exec: ["flatpak", "run", "net.pcsx2.PCSX2"], category: "games" };

function withPs2(): Backend {
  const be = defaultBackend();
  // New lists: the fixture's own are shared by all tests of this worker.
  be.library.games = [ps2Game("Shadow of the Colossus (USA).iso", "Shadow of the Colossus"), ...be.library.games];
  be.catalog = [...be.catalog, PCSX2];
  be.config.appearance.layout = "list"; // every row is in the page
  return be;
}
async function boot(page: Page, be: Backend): Promise<void> {
  await installTauriMock(page, be);
  await page.goto("/");
  await expect(page.locator(".xitem, .lrow").first()).toBeVisible();
}
// The rail slides the other categories and rows out of view, so no real click.
const open = (page: Page, category: string) => page.getByRole("button", { name: category, exact: true }).first().dispatchEvent("click");
const row = (page: Page, name: string) => page.locator(".lrow", { hasText: name });
async function toggle(page: Page, label: string): Promise<void> {
  await open(page, "Settings");
  await page.locator(".xitem", { hasText: label }).dispatchEvent("click");
}

test.afterEach(async ({ page }) => {
  expect(await unmockedCommands(page)).toEqual([]);
});

test("an emulator game starts from the Games list and is then on Home", async ({ page }) => {
  await boot(page, withPs2());
  await open(page, "Games");
  await expect(row(page, "Shadow of the Colossus")).toContainText("PCSX2 game");
  await row(page, "Shadow of the Colossus").click();
  await expect.poll(() => page.evaluate(() => window.__omnideckMock.calls.filter((c) => /launch_library_game|add_recent_app/.test(c)).length)).toBe(2);
  await open(page, "Home");
  await expect(row(page, "Shadow of the Colossus")).toHaveCount(1);
});

test("launcher only takes the games away, leaves the launcher's tile, and back", async ({ page }) => {
  await boot(page, withPs2());
  await toggle(page, "PlayStation 2 games");
  await expect(page.locator(".xitem", { hasText: "PlayStation 2 games" })).toContainText("launcher only");
  await open(page, "Games");
  await expect(row(page, "Shadow of the Colossus")).toHaveCount(0);
  await expect(row(page, "PCSX2")).toHaveCount(1); // it was not on the deck before
  await expect(row(page, "Hollow Knight")).toHaveCount(1);
  await toggle(page, "PlayStation 2 games");
  await open(page, "Games");
  await expect(row(page, "Shadow of the Colossus")).toHaveCount(1);
});

test("only launchers that are installed have a row", async ({ page }) => {
  await boot(page, withPs2());
  await open(page, "Settings");
  await expect(page.locator(".xitem", { hasText: "Heroic games" })).toHaveCount(1);
  await expect(page.locator(".xitem", { hasText: "Dolphin games" })).toHaveCount(0);
});
