// The Now Playing controls when the thing they control changes under the user's thumb. A press
// on Play/Pause must never become another action, or reach the tile behind the overlay.
import { expect, test, type Page } from "@playwright/test";
import { emit, installTauriMock, unmockedCommands } from "./mock/tauri";
import { PLAYING, defaultBackend } from "./mock/fixtures";

const press = async (page: Page, code: string) => {
  await emit(page, "gamepad-event", { kind: "button_pressed", code, value: 1 });
  await emit(page, "gamepad-event", { kind: "button_released", code, value: 0 });
};
/** Commands the app sent since the last look, without the ones that only read or save. */
const sent = (page: Page) => page.evaluate(() =>
  window.__omnideckMock.calls.splice(0).filter((c) => /^(launch|media_control|close|switch|quit)/.test(c)));
const hint = (page: Page) => page.locator(".np-t-hint");
const overlay = (page: Page) => page.locator(".np-transport");

async function boot(page: Page, ...nowPlaying: (typeof PLAYING)[]) {
  const be = defaultBackend();
  await installTauriMock(page, { ...be, inSession: true, nowPlaying });
  await page.goto("/");
  await expect(page.locator(".xitem").first()).toBeVisible();
}
/** Launch the first music tile and open its controls on Play / Pause. */
async function openOnMusicApp(page: Page) {
  await press(page, "DPadRight");
  await press(page, "DPadRight"); // Games -> Movies & TV -> Music
  await expect(page.locator(".xitem.focused .xname")).toContainText("Spotify");
  await press(page, "South");
  await expect(page.locator(".nowplaying")).toHaveCount(1);
  expect(await sent(page)).toEqual(["launch_command"]);
  await press(page, "LeftTrigger");
  await press(page, "DPadRight");
  await expect(hint(page)).toContainText("Play / Pause");
}

test.afterEach(async ({ page }) => expect(await unmockedCommands(page)).toEqual([]));

test("music that stops by itself does not turn Play/Pause into Close", async ({ page }) => {
  await boot(page, PLAYING);
  await openOnMusicApp(page);
  await emit(page, "media-changed", [{ ...PLAYING, status: "Stopped" }]);
  await expect(page.locator(".np-c svg")).toHaveCount(2); // the corner card has lost its transport
  await expect(hint(page)).toContainText("Play / Pause");
  await press(page, "South");
  expect(await sent(page)).toEqual(["media_control"]);
  await emit(page, "media-changed", []); // the player is gone, the app is not
  await press(page, "South");
  expect(await sent(page)).toEqual(["media_control"]);
});

test("a song and its artist are not run together, and neither are the hints", async ({ page }) => {
  await boot(page, PLAYING);
  await expect(page.locator(".np-label")).toHaveText(/Nightcall — Kavinsky/);
  await press(page, "LeftTrigger");
  await expect(page.locator(".np-t-title")).toHaveText(/Nightcall — Kavinsky/);
  await expect(hint(page)).toHaveText(/activate · \S+ close/);
});

test("two music apps: each card has its own song and Play, whichever plays", async ({ page }) => {
  await boot(page);
  await press(page, "DPadRight");
  await press(page, "DPadRight");
  await press(page, "South"); // Spotify
  await expect(page.locator(".nowplaying")).toHaveCount(1);
  await press(page, "DPadDown");
  await expect(async () => { // YT Music; a press right after a launch is ignored
    await press(page, "South");
    await expect(page.locator(".nowplaying")).toHaveCount(2, { timeout: 200 });
  }).toPass();
  const other = { ...PLAYING, title: "Halo", artist: "Depeche Mode", bus: "org.mpris.MediaPlayer2.other", apps: ["ytmusic#2"] };
  await emit(page, "media-changed", [other, { ...PLAYING, status: "Paused" }]);
  await expect(page.locator(".np-label")).toHaveText([/Now playing.*Halo/, /Paused.*Nightcall/]);
  await expect(page.getByRole("button", { name: "Play or pause" })).toHaveCount(2);
  await press(page, "LeftTrigger");
  await expect(page.locator(".np-t-title")).toHaveText(/Halo/); // the one that plays
});

test("music starting under the controls does not move the focus", async ({ page }) => {
  await boot(page);
  await press(page, "DPadRight");
  await press(page, "DPadRight");
  await press(page, "South");
  await press(page, "LeftTrigger");
  await expect(hint(page)).toContainText("Switch to app");
  await emit(page, "media-changed", [PLAYING]);
  await expect(page.locator(".np-t-btn")).toHaveCount(6);
  await expect(hint(page)).toContainText("Switch to app");
  await press(page, "DPadLeft");
  await expect(hint(page)).toContainText("Next");
});

test("pausing music OmniDeck did not start keeps the controls, and L1 brings them back", async ({ page }) => {
  await boot(page, PLAYING);
  await press(page, "LeftTrigger");
  await press(page, "DPadRight");
  await press(page, "South");
  await emit(page, "media-changed", [{ ...PLAYING, status: "Paused" }]);
  await expect(page.locator(".nowplaying")).toHaveCount(0); // no lingering corner card
  await expect(overlay(page)).toBeVisible();
  await press(page, "South"); // resume
  expect(await sent(page)).toEqual(["media_control", "media_control"]);
  await press(page, "East");
  await expect(overlay(page)).toHaveCount(0);
  await press(page, "LeftTrigger");
  await expect(overlay(page)).toBeVisible();
});

test("when the app exits, the press meant for it does not start the tile behind", async ({ page }) => {
  await boot(page, PLAYING);
  await openOnMusicApp(page);
  await emit(page, "media-changed", []);
  await emit(page, "app-exited", "spotify-web#1");
  await expect(page.locator(".np-t-title")).toHaveText("Spotify has closed");
  await press(page, "South");
  await expect(overlay(page)).toHaveCount(0);
  expect(await sent(page)).toEqual([]);
});

test("a film the player could not open, and an app that fails at once, say so", async ({ page }) => {
  await installTauriMock(page);
  await page.goto("/");
  await expect(page.locator(".xitem").first()).toBeVisible();
  await emit(page, "play-failed", "Dune: Part Two");
  await expect(page.getByText("Couldn't play Dune: Part Two")).toBeVisible();
  await emit(page, "start-failed", "Heroic stopped right after its start");
  await expect(page.getByText("Heroic stopped right after its start")).toBeVisible();
});
