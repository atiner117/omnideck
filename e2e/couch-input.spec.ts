// Using OmniDeck from the couch with a pad or a keyboard: Enter on the button Tab reached, a
// cursor that stays on its row when the list changes, wake presses that only wake, the overview
// taking the pad at once, search picks and Now Playing on the pad.
import { expect, test, type Page } from "@playwright/test";
import { emit, installTauriMock, unmockedCommands } from "./mock/tauri";
import { LIVE_APPS, PLAYING, defaultBackend, type Backend } from "./mock/fixtures";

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

test("a stick push that wakes a dimmed screen does not also move the cursor (FE-24)", async ({ page }) => {
  await page.clock.install();
  const { config } = defaultBackend();
  Object.assign(config.screensaver, { enabled: true, idle_dim_secs: 1, ken_burns_secs: 2, blank_secs: 3 });
  await boot(page, { config });
  const saver = page.getByTestId("screensaver");
  const at = () => page.locator(".xitem.focused .xname").first().innerText();
  const stick = (value: number) => emit(page, "gamepad-event", { kind: "axis_changed", code: "LeftStickY", value });
  const before = await at();
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 5000));
  await page.clock.runFor(2000);
  await expect(saver).toHaveClass(/s-(dim|blank)/);
  for (const v of [-0.2, -0.7, -1]) await stick(v); // one push down: a run of axis events
  await expect(saver).toHaveCount(0);
  await page.clock.runFor(300);
  await stick(-0.1);
  await stick(0);
  expect(await at()).toBe(before); // it only woke the screen
  await page.clock.runFor(300); // resting in the middle
  await stick(-0.8); // the next push is meant
  await expect.poll(at).not.toBe(before);
  // A quick flick that is back in the middle within 150 ms: the next push still counts.
  await stick(0);
  await page.clock.runFor(10_000);
  await expect(saver).toHaveClass(/s-(dim|blank)/);
  const dimmed = await at();
  await stick(-0.9);
  await page.clock.runFor(50);
  await stick(0);
  await page.clock.runFor(500); // resting, and less than the 1 s it takes to dim again
  await expect(saver).toHaveCount(0);
  expect(await at()).toBe(dimmed);
  await stick(-0.3);
  await stick(-0.8);
  await expect.poll(at).not.toBe(dimmed);
});

test("Enter on a button reached with Tab presses that button: Cancel does not restart (FE-1)", async ({ page }) => {
  await boot(page);
  const sent = () => page.evaluate(() => window.__omnideckMock.calls.filter((c) => /^(power_action|quit|launch)/.test(c)));
  await page.getByRole("button", { name: "Power menu" }).click();
  await nav(page, "ArrowDown", 2); // Exit, Suspend, Restart
  await page.keyboard.press("Enter");
  await expect(page.locator("#dlg-confirm")).toHaveText("Restart?");
  await page.keyboard.press("Tab"); // the first button in the dialog: Cancel
  await expect(page.locator(".confirm-btns .cbtn").first()).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.locator("#dlg-confirm")).toHaveCount(0);
  expect(await sent()).toEqual([]);
  // Without Tab, Enter still confirms: the dialog's own main action is unchanged.
  await page.getByRole("button", { name: "Power menu" }).click();
  await nav(page, "ArrowDown", 2);
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  await expect.poll(sent).toEqual(["power_action"]);
});

test("after a mouse click on a list row, Enter still acts on the cursor's row (FE-1 review)", async ({ page }) => {
  await boot(page);
  const toggles = () => page.evaluate(() => window.__omnideckMock.calls.filter((c) => c === "add_app" || c === "remove_app").length);
  await page.keyboard.press("a");
  const rows = page.locator("[data-cat]");
  await expect(rows.first()).toBeVisible();
  const free = await rows.evaluateAll((els) => els.map((e, i) => (/\+ Add/.test(e.textContent ?? "") ? i : -1)).filter((i) => i >= 0));
  await rows.nth(free[0]).click(); // the mouse adds this one, and the row keeps the focus
  await expect.poll(toggles).toBe(1);
  await nav(page, "ArrowDown", 2); // the arrow key makes the clicked row :focus-visible
  const name = await page.locator(".crow.focused .cname").innerText();
  const state = page.locator(".crow.focused .cstate");
  const before = await state.innerText();
  await page.keyboard.press("Enter");
  // The cursor's row is acted on: added at once, or a confirm that names it.
  const confirm = page.locator("#dlg-confirm");
  await expect.poll(async () => ((await confirm.count()) ? (await page.locator(".prefs").last().innerText()).includes(name) : (await state.innerText()) !== before)).toBe(true);
});

test("after a mouse click on an on-screen key, Enter opens the result (FE-1 review)", async ({ page }) => {
  await boot(page);
  await page.keyboard.press("/");
  await page.locator(".oskkey", { hasText: /^e$/ }).click();
  await page.keyboard.type("lden");
  await expect(page.locator(".crow.focused")).toContainText("ELDEN RING");
  await page.keyboard.press("Enter");
  await expect.poll(() => page.evaluate(() => window.__omnideckMock.calls.filter((c) => c.startsWith("launch")).length)).toBe(1);
});

test("the pad can raise the sound volume past a preset without leaving the row (FE-3)", async ({ page }) => {
  const be = defaultBackend();
  Object.assign(be.config.settings, { sound: true, sound_volume: 0.5 });
  await boot(page, { config: be.config });
  const tap = async (code: string) => {
    await emit(page, "gamepad-event", { kind: "button_pressed", code });
    await emit(page, "gamepad-event", { kind: "button_released", code });
  };
  await page.keyboard.press("p");
  const row = page.locator(".focused").first();
  for (let i = 0; i < 40 && !(await row.innerText()).includes("Sound volume"); i++) await tap("DPadDown");
  await expect(row).toContainText("Sound volume");
  await tap("South"); // edit
  for (let i = 0; i < 4; i++) await tap("DPadRight"); // 55, 60 (a preset), 65, 70
  await expect(row).toContainText("Sound volume");
  await tap("South"); // done
  await expect(row).toContainText("70%");
});

test("the cursor stays on its tile when the list changes under it (FE-5)", async ({ page }) => {
  await boot(page, { liveApps: [...LIVE_APPS, { group: 5012, name: "Netflix", id: "netflix" }] });
  await page.keyboard.press("h");
  const cur = () => page.locator(".xitem.focused .xname").first().innerText().then((t) => t.trim());
  for (let i = 0; i < 10 && (await cur()) !== "Spotify"; i++) await page.keyboard.press("ArrowDown");
  expect(await cur()).toBe("Spotify");
  await page.keyboard.press("Enter"); // launching moves Spotify to the front of the recents
  await expect.poll(cur).toBe("Spotify"); // it was Netflix, which had slid into the slot
});

test("the overview keeps the picked card when another app exits (FE-5)", async ({ page }) => {
  await boot(page, { liveApps: [...LIVE_APPS, { group: 5012, name: "Netflix", id: "netflix" }] });
  await emit(page, "guide-hold", null);
  await expect(page.locator("section.deck")).toBeVisible();
  await nav(page, "ArrowRight"); // it opens on ELDEN RING; Spotify, then Netflix
  await expect(page.locator(".deck-card.sel")).toContainText("Spotify");
  await page.evaluate(() => { const be = window.__omnideckMock.backend; be.liveApps = be.liveApps.filter((a) => a.group !== 4821); });
  await emit(page, "app-exited", "steam:1245620");
  await expect(page.locator(".deck-card")).toHaveCount(3);
  await expect(page.locator(".deck-card.sel")).toContainText("Spotify"); // the slot now holds Netflix
});

test("a path with a space can be typed into a Settings text field (FE-11)", async ({ page }) => {
  const be = defaultBackend();
  be.config.settings.background_default = "image";
  await boot(page, { config: be.config });
  await page.keyboard.press("p");
  const row = () => page.locator(".xitem.focused .xname").first().innerText().then((t) => t.replace(/\s+/g, " "));
  for (let i = 0; i < 40 && !/^Background image/.test(await row()); i++) await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await page.keyboard.type("/home/me/My Pictures/a.jpg");
  await expect(page.locator("input.textedit")).toHaveValue("/home/me/My Pictures/a.jpg");
  await page.keyboard.press("Enter");
  await expect(page.locator(".xitem.focused .xname")).toContainText("a.jpg");
});

test("an app tile can be removed from its info sheet with the pad, after a confirm (FE-16)", async ({ page }) => {
  await boot(page);
  const tap = async (code: string) => {
    await emit(page, "gamepad-event", { kind: "button_pressed", code });
    await emit(page, "gamepad-event", { kind: "button_released", code });
  };
  await page.keyboard.press("h");
  const cur = () => page.locator(".xitem.focused .xname").first().innerText().then((t) => t.trim());
  for (let i = 0; i < 10 && (await cur()) !== "Spotify"; i++) await page.keyboard.press("ArrowDown");
  await page.keyboard.press("i");
  const remove = page.getByRole("dialog").getByRole("button", { name: "Remove" });
  await tap("DPadRight"); // a web tile has Enhancement between Launch and Remove
  await expect(page.getByRole("dialog").getByRole("button", { name: /^Enhancement/ })).toHaveClass(/padfocus/);
  await tap("DPadRight");
  await expect(remove).toHaveClass(/padfocus/);
  await tap("South");
  await expect(page.locator("#dlg-confirm")).toHaveText("Remove Spotify?");
  await tap("East"); // cancel: nothing removed
  await expect(page.locator("#dlg-confirm")).toHaveCount(0);
  const removed = () => page.evaluate(() => window.__omnideckMock.calls.filter((c) => c === "remove_app").length);
  expect(await removed()).toBe(0);
  await page.keyboard.press("i");
  await tap("DPadRight");
  await tap("DPadRight");
  await tap("South");
  await tap("South");
  await expect.poll(removed).toBe(1);
  await expect(page.locator(".xitem .xname", { hasText: "Spotify" })).toHaveCount(0);
  // A game's sheet keeps its own second button, and the Media Library tile has no Remove.
  await page.keyboard.press("ArrowRight"); await page.keyboard.press("ArrowRight"); // Games -> Movies & TV
  await page.keyboard.press("i");
  await expect(page.getByRole("dialog").getByRole("button", { name: "Remove" })).toHaveCount(0);
});

test("while the overview opens, the pad does nothing behind it (XF-4)", async ({ page }) => {
  await boot(page, { liveApps: LIVE_APPS, inSession: true, deckOpenMs: 1200 });
  const pad = (kind: string, code: string) => emit(page, "gamepad-event", { kind, code });
  const launches = () => page.evaluate(() => window.__omnideckMock.calls.filter((c) => c.startsWith("launch")).length);
  const at = () => page.locator(".xitem.focused .xname").first().innerText();
  await pad("button_pressed", "DPadDown"); // held: the rail repeats
  await emit(page, "guide-hold", null);
  const when = await at();
  await pad("button_pressed", "South");
  await pad("button_released", "South");
  await page.waitForTimeout(700);
  expect(await at()).toBe(when); // the repeat stopped when the overview was asked for
  await expect(page.locator("section.deck")).toBeVisible();
  await pad("button_released", "DPadDown");
  expect(await launches()).toBe(0);
});

test("Delete in the overview closes the card Tab is on, not the one selected before (XF-11)", async ({ page }) => {
  await boot(page, { liveApps: LIVE_APPS, inSession: true });
  await emit(page, "guide-hold", null);
  await expect(page.locator(".deck-card.sel")).toContainText("ELDEN RING");
  await expect(page.locator('[data-deck="1"]')).toBeFocused();
  await page.keyboard.press("Tab"); // ELDEN RING's Close
  await page.keyboard.press("Tab"); // Spotify's Open: the selection does not follow
  await expect(page.locator('[data-deck="2"]')).toBeFocused();
  await page.keyboard.press("Delete");
  await expect(page.locator(".deck-card", { hasText: "Spotify" })).toHaveCount(0);
  await expect(page.locator(".deck-card", { hasText: "ELDEN RING" })).toHaveCount(1);
});

test("Down and A close an app in the overview, without Select on the pad", async ({ page }) => {
  await boot(page, { liveApps: LIVE_APPS, inSession: true });
  const press = async (code: string) => {
    await emit(page, "gamepad-event", { kind: "button_pressed", code });
    await emit(page, "gamepad-event", { kind: "button_released", code });
  };
  const deck = () => page.evaluate(() => window.__omnideckMock.calls.splice(0).filter((c) => /^deck_(show|close|home|cancel)/.test(c)));
  await emit(page, "guide-hold", null);
  await expect(page.locator('[data-deck="1"]')).toBeFocused();
  await press("DPadDown");
  await expect(page.locator('[data-deck-close="1"]')).toBeFocused();
  await expect(page.locator(".deck-x.sel")).toHaveCount(1);
  await expect(page.locator(".deck-card.sel")).toHaveCount(0); // only one thing is lit: what A does
  // It says which app, or "Close" reads as closing this menu.
  await expect(page.locator(".deck-x.sel")).toHaveText("Close ELDEN RING");
  await expect(page.locator(".deck-card.closing")).toContainText("ELDEN RING");
  await expect(page.locator(".deck-hint")).toContainText("close ELDEN RING");
  await press("DPadUp"); // back to the card
  await expect(page.locator('[data-deck="1"]')).toBeFocused();
  await press("DPadDown");
  await press("South");
  await expect(page.locator(".deck-card", { hasText: "ELDEN RING" })).toHaveCount(0);
  await expect(page.locator("section.deck")).toBeVisible();
  // The next app took its place: the same press again must not close that one too.
  await expect(page.locator(".deck-x.sel")).toHaveCount(0);
  await expect(page.locator('[data-deck="1"]')).toBeFocused();
  expect(await deck()).toEqual(["deck_close"]);
  await press("DPadLeft"); // Home has no Close
  await press("DPadDown");
  await expect(page.locator('[data-deck="0"]')).toBeFocused();
});

test("web tiles that share one browser have a card each, and Close takes only one", async ({ page }) => {
  const web = [{ group: 700, window: 2, name: "Jellyfin", id: "jellyfin#2" }, { group: 700, window: 1, name: "Hulu", id: "hulu#1" }];
  await boot(page, { liveApps: web, inSession: true });
  const press = (code: string) => emit(page, "gamepad-event", { kind: "button_pressed", code });
  await emit(page, "guide-hold", null);
  await expect(page.locator(".deck-card")).toHaveCount(3);
  await press("DPadRight");
  await emit(page, "gamepad-event", { kind: "button_released", code: "DPadRight" });
  await expect(page.locator(".deck-card.sel")).toContainText("Hulu");
  await press("Select");
  await expect(page.locator(".deck-card", { hasText: "Hulu" })).toHaveCount(0);
  await expect(page.locator(".deck-card.sel")).toContainText("Jellyfin");
});

test("the ✕ on a running game's card closes it, and hiding the card does not look like it", async ({ page }) => {
  await boot(page, { inSession: true });
  await emit(page, "gamepad-event", { kind: "button_pressed", code: "South" }); // starts the selected tile
  const card = page.locator(".nowplaying").first();
  await expect(card).toBeVisible();
  await page.evaluate(() => window.__omnideckMock.calls.splice(0));
  await card.getByRole("button", { name: "Close app and return" }).click();
  expect(await page.evaluate(() => window.__omnideckMock.calls.filter((c) => c.startsWith("close_current_app")).length)).toBe(1);
  await expect(card).toBeVisible(); // it goes when the game has ended
  await card.getByRole("button", { name: "Hide card" }).click();
  await expect(page.locator(".nowplaying")).toHaveCount(0);
});

test("the overview closes Now Playing's transport instead of opening under it (XF-3)", async ({ page }) => {
  await boot(page, { nowPlaying: [PLAYING], liveApps: LIVE_APPS, inSession: true });
  await page.keyboard.press("n"); // L1 on a pad
  await expect(page.locator(".np-transport")).toBeVisible();
  await emit(page, "guide-hold", null);
  await expect(page.locator("section.deck")).toBeVisible();
  await expect(page.locator(".np-transport")).toHaveCount(0);
});

test("ambient music plays on the menu only: not under a player or an app in front (FE-15)", async ({ page }) => {
  // Count the ambient pad's audio graphs (the only user of a biquad filter) and their closing.
  await page.addInitScript(() => {
    const w = window as unknown as { __pad: { open: number }; AudioContext: typeof AudioContext };
    w.__pad = { open: 0 };
    const Real = w.AudioContext;
    w.AudioContext = class extends Real {
      private pad = false;
      createBiquadFilter() { if (!this.pad) { this.pad = true; w.__pad.open++; } return super.createBiquadFilter(); }
      close() { if (this.pad) { this.pad = false; w.__pad.open--; } return super.close(); }
    };
  });
  const be = defaultBackend();
  be.config.settings.ambient = true;
  await boot(page, { config: be.config });
  const open = () => page.evaluate(() => (window as unknown as { __pad: { open: number } }).__pad.open);
  const focus = (on: boolean) => page.evaluate((on) => { document.hasFocus = () => on; window.dispatchEvent(new Event(on ? "focus" : "blur")); }, on);
  await focus(true);
  await expect.poll(open).toBe(1);
  await emit(page, "media-changed", [PLAYING]);
  await expect.poll(open, { timeout: 4000 }).toBe(0);
  await emit(page, "media-changed", [{ ...PLAYING, status: "Paused" }]);
  await expect.poll(open).toBe(1);
  await focus(false); // an app came to the front
  await expect.poll(open, { timeout: 4000 }).toBe(0);
  await focus(true);
  await expect.poll(open).toBe(1);
  await emit(page, "tv-mode", true); // the TV shows its own app
  await expect.poll(open, { timeout: 4000 }).toBe(0);
  await emit(page, "tv-mode", false);
  await expect.poll(open).toBe(1);
});

test("with a game launched over music, L1 reaches the music, and down the game's card (FE-6)", async ({ page }) => {
  await boot(page, { nowPlaying: [PLAYING] });
  const pad = async (code: string) => {
    await emit(page, "gamepad-event", { kind: "button_pressed", code });
    await emit(page, "gamepad-event", { kind: "button_released", code });
  };
  await page.keyboard.press("/");
  await page.keyboard.type("elden");
  await page.keyboard.press("Enter"); // a game card now comes first in the stack
  await expect.poll(() => page.evaluate(() => window.__omnideckMock.calls.includes("launch_game"))).toBe(true);
  await pad("LeftTrigger");
  const row = page.locator(".np-transport");
  await expect(row.getByRole("button", { name: "Play / Pause" })).toBeVisible();
  await pad("DPadDown");
  await expect(row.locator(".np-t-title")).toContainText("ELDEN RING");
  await expect(row.getByRole("button", { name: "Play / Pause" })).toHaveCount(0);
  await pad("DPadDown"); // and round to the music again
  await expect(row.getByRole("button", { name: "Play / Pause" })).toBeVisible();
});

test("setting the clock back does not stop the screensaver or its moving clock", async ({ page }) => {
  await page.clock.install();
  const { config } = defaultBackend();
  Object.assign(config.screensaver, { enabled: true, idle_dim_secs: 1, ken_burns_secs: 2, blank_secs: 3 });
  await boot(page, { config });
  const clock = page.locator(".sv-clock");
  const back = async () => page.clock.setSystemTime(await page.evaluate(() => Date.now() - 3 * 3600_000));
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1500));
  await back();
  await page.clock.runFor(4000);
  await expect(clock).toBeVisible(); // idle since before the step
  await back();
  await page.clock.runFor(1000);
  await expect(clock).toBeVisible();
  const at = await clock.getAttribute("style");
  await page.clock.runFor(61_000);
  expect(await clock.getAttribute("style")).not.toBe(at); // it moves on, against burn-in
});

test("a press right after the clock was set back does not bring the screensaver up", async ({ page }) => {
  await page.clock.install();
  const { config } = defaultBackend();
  Object.assign(config.screensaver, { enabled: true, idle_dim_secs: 60, ken_burns_secs: 180, blank_secs: 600 });
  await boot(page, { config });
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1500));
  await page.clock.setSystemTime(await page.evaluate(() => Date.now() - 3 * 3600_000));
  await page.keyboard.press("ArrowDown"); // before the saver has looked at the clock again
  await page.clock.runFor(3000);
  await expect(page.locator(".sv-clock")).toHaveCount(0);
});

test("a launch that fails says why in an error toast that goes away (FE-10)", async ({ page }) => {
  await page.clock.install();
  await boot(page, { failing: { launch_command: "command not found: spotify" } });
  await page.keyboard.press("h");
  const cur = () => page.locator(".xitem.focused .xname").first().innerText().then((t) => t.trim());
  for (let i = 0; i < 10 && (await cur()) !== "Spotify"; i++) await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(page.locator(".toast.err")).toHaveText("⚠ Couldn't start Spotify: command not found: spotify");
  await expect(page.locator(".toast:not(.err)")).toHaveCount(0); // no "launch error" status line left over
  await page.clock.runFor(6000);
  await expect(page.locator(".toast")).toHaveCount(0);
});

test("Add apps asks before it removes an added app, then returns to the list", async ({ page }) => {
  await boot(page);
  const tap = async (code: string) => {
    await emit(page, "gamepad-event", { kind: "button_pressed", code });
    await emit(page, "gamepad-event", { kind: "button_released", code });
  };
  const removed = () => page.evaluate(() => window.__omnideckMock.calls.filter((c) => c === "remove_app").length);
  await page.keyboard.press("a");
  const added = page.locator(".crow", { has: page.locator(".cstate.on") }).first();
  await expect(added).toBeVisible();
  const name = (await added.locator(".cname").innerText()).trim();
  const at = Number(await added.getAttribute("data-cat"));
  for (let i = 0; i < at; i++) await tap("DPadDown");
  await expect(page.locator(".crow.focused")).toHaveAttribute("data-cat", String(at));
  await tap("South");
  await expect(page.locator("#dlg-confirm")).toHaveText(`Remove ${name}?`);
  expect(await removed()).toBe(0);
  await tap("East"); // cancel: still added, still in the list on the same row
  await expect(page.locator("#dlg-confirm")).toHaveCount(0);
  await expect(page.locator(".crow.focused .cstate")).toHaveText("✓ Added");
  expect(await removed()).toBe(0);
  await tap("South");
  await tap("South"); // confirm
  await expect.poll(removed).toBe(1);
  await expect(page.locator(".crow.focused .cstate")).toHaveText("+ Add");
  await expect(page.locator(".crow.focused")).toContainText(name);
});

test("a pointer resting over a list does not pull the pad cursor back (FE-2)", async ({ page }) => {
  await boot(page);
  await page.keyboard.press("a");
  await expect(page.getByRole("dialog")).toBeVisible();
  const rows = await page.locator(".crow").count();
  const box = (await page.locator(".catlist").boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2); // a real move: it may pick that row
  const at = () => page.locator(".crow.focused").first().getAttribute("data-cat").then(Number);
  for (let i = 0; i < rows; i++) await page.keyboard.press("ArrowDown");
  await expect.poll(at).toBe(rows - 1);
  // A real move still picks the row under the pointer.
  const first = (await page.locator(".crow").first().boundingBox())!;
  await page.locator(".crow").first().scrollIntoViewIfNeeded();
  const now = (await page.locator(".crow").first().boundingBox())!;
  await page.mouse.move(now.x + now.width / 2, now.y + now.height / 2 + (first ? 1 : 0), { steps: 3 }); // as a hand does
  await expect.poll(at).toBe(0);
});

test("a click or a turn of the wheel that wakes a dimmed screen does nothing else (XF-12)", async ({ page }) => {
  await page.clock.install();
  const { config } = defaultBackend();
  Object.assign(config.screensaver, { enabled: true, idle_dim_secs: 1, ken_burns_secs: 2, blank_secs: 3 });
  await boot(page, { config });
  const saver = page.getByTestId("screensaver");
  const started = () => page.evaluate(() => window.__omnideckMock.calls.filter((c) => /^launch/.test(c)).length);
  const tile = page.locator(".xitem.focused");
  const name = await tile.locator(".xname").innerText();
  const box = (await tile.boundingBox())!;
  await page.mouse.move(box.x + 40, box.y + box.height / 2); // resting on a tile
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 5000));
  const dim = async () => { await page.clock.runFor(4000); await expect(saver).toHaveCount(1); };
  await dim();
  await page.mouse.down();
  await page.mouse.up();
  await expect(saver).toHaveCount(0);
  expect(await started()).toBe(0); // it only woke the screen
  await dim();
  await page.mouse.wheel(0, 100);
  await expect(saver).toHaveCount(0);
  await page.clock.runFor(200);
  expect(await tile.locator(".xname").innerText()).toBe(name);
  await page.mouse.down(); // the next click is meant
  await page.mouse.up();
  await expect.poll(started).toBe(1);
});

test("a click that wakes the screen over an app's Close in the overview does not select Close", async ({ page }) => {
  await page.clock.install();
  const { config } = defaultBackend();
  Object.assign(config.screensaver, { enabled: true, idle_dim_secs: 1, ken_burns_secs: 2, blank_secs: 3 });
  await boot(page, { config, liveApps: LIVE_APPS, inSession: true });
  const saver = page.getByTestId("screensaver");
  await emit(page, "guide-hold", null);
  const close = page.locator('[data-deck-close="1"]');
  await expect(close).toBeVisible();
  const box = (await close.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.keyboard.press("ArrowUp"); // back to Open
  await expect(close).not.toHaveClass(/sel/);
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 5000));
  await page.clock.runFor(4000);
  await expect(saver).toHaveCount(1);
  await page.mouse.down();
  await page.mouse.up();
  await expect(saver).toHaveCount(0);
  await page.clock.runFor(200);
  await expect(close).not.toHaveClass(/sel/);
});

test("a pointer resting where the overview, Now Playing or Power opens picks nothing (FE-2)", async ({ page }) => {
  await boot(page, { liveApps: LIVE_APPS, nowPlaying: [PLAYING], inSession: true });
  const pad = (code: string) => emit(page, "gamepad-event", { kind: "button_pressed", code, value: 1 });
  const middle = async (sel: string, nth = 0) => {
    const b = (await page.locator(sel).nth(nth).boundingBox())!;
    return { x: b.x + b.width / 2, y: b.y + b.height / 2 };
  };
  const hold = () => emit(page, "guide-hold", null);
  const power = async () => { // by key, so that the pointer stays where it is
    await page.getByRole("button", { name: "Power menu" }).focus();
    await page.keyboard.press("Space");
  };
  const deck = page.locator("section.deck"), now = page.locator(".np-transport"), dlg = page.locator("#dlg-power");
  // [open, what opens, what the pointer rests on, what is selected, its text]
  const cases = [
    [hold, deck, '[data-deck-close="1"]', 0, ".deck-card.sel .deck-name", LIVE_APPS[0].name],
    [hold, deck, '[data-deck="2"]', 0, ".deck-card.sel .deck-name", LIVE_APPS[0].name],
    [() => pad("LeftTrigger"), now, ".np-t-btn", 2, ".np-t-btn.sel", ""],
    [power, dlg, ".crow", 3, ".crow.focused", "Log out"],
  ] as const;
  for (const [open, shown, over, nth, sel, text] of cases) {
    await open();
    await expect(shown).toBeVisible();
    const first = await page.locator(sel).getAttribute("aria-label");
    const at = await middle(over, nth);
    await pad("East");
    await expect(shown).toHaveCount(0);
    await page.mouse.move(at.x, at.y); // and nobody touches it any more
    await open();
    await expect(shown).toBeVisible();
    await page.waitForTimeout(150); // the browser tells the new element about the pointer
    await page.mouse.move(at.x, at.y); // as X does when OmniDeck's window comes in front
    await expect(page.locator(sel)).toContainText(text);
    expect(await page.locator(sel).getAttribute("aria-label")).toBe(first);
    // A real move still picks what is under the pointer.
    await page.mouse.move(at.x + 2, at.y);
    const picked = page.locator(over).nth(nth);
    if (over === '[data-deck="2"]') await expect(picked).toHaveAttribute("aria-current", "true");
    else await expect(picked).toHaveClass(/sel|focused/);
    await pad("East");
    await expect(shown).toHaveCount(0);
  }
  expect(await page.evaluate(() => window.__omnideckMock.calls.filter((c) => /^(deck_close|power_action|quit)/.test(c)))).toEqual([]);
});

test("narrowing a search keeps a local match picked, not the web row (XF-13)", async ({ page }) => {
  await boot(page);
  const sent = () => page.evaluate(() => window.__omnideckMock.calls.filter((c) => /^launch/.test(c)));
  await page.keyboard.press("/");
  await page.keyboard.type("e");
  await nav(page, "ArrowDown", 2);
  await page.keyboard.type("lden"); // only ELDEN RING matches now
  await expect(page.locator(".prefs .crow.focused")).toContainText("ELDEN RING");
  await page.keyboard.press("Enter");
  await expect.poll(sent).toEqual(["launch_game"]); // the game, not launch_command with a browser
});

test("the web row stays picked once chosen, and is the pick with no local match (XF-13)", async ({ page }) => {
  await boot(page);
  await page.keyboard.press("/");
  await page.keyboard.type("zzzz");
  await expect(page.locator(".prefs .crow.focused")).toContainText("Search the web");
  for (let i = 0; i < 4; i++) await page.keyboard.press("Backspace");
  await page.keyboard.type("elden");
  await expect(page.locator(".prefs .crow.focused")).toContainText("ELDEN RING");
  await page.keyboard.press("ArrowDown"); // onto the web row, on purpose
  await page.keyboard.type(" ring");
  await expect(page.locator(".prefs .crow.focused")).toContainText("Search the web");
});

test("down on an empty search, then typing, still picks a game; the picked row is in view (XF-13)", async ({ page }) => {
  await boot(page);
  await page.keyboard.press("/");
  await page.keyboard.press("ArrowDown"); // the web row is the only row before anything is typed
  await page.keyboard.type("e");
  const picked = page.locator(".prefs .crow.focused");
  await expect(picked).not.toContainText("Search the web");
  // And a web row picked on purpose, then narrowed, stays picked and in view.
  for (let i = 0; i < 80 && !(await picked.innerText()).includes("Search the web"); i++) await page.keyboard.press("ArrowDown");
  await expect(picked).toContainText("Search the web");
  await page.keyboard.press("Backspace");
  await page.keyboard.type("a");
  await expect(picked).toContainText("Search the web");
  await expect(picked).toBeInViewport();
});
