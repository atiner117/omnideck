// A guided tour of the UI, captured as PNGs in e2e/screenshots/<project>/.
//
// Run it: `bun run screenshots` (chromium) or `bun run screenshots:webkit`.
//
// Every test drives the real components — the only fake is the Tauri IPC layer
// (e2e/mock/tauri.ts), which serves the fixture machine in e2e/mock/fixtures.ts. Each test
// also asserts the app never invoked a command the mock doesn't implement, so a new Rust
// command shows up as a failing test instead of a silently-empty screenshot.
import { expect, test, type Page } from "@playwright/test";
import { emit, installTauriMock, unmockedCommands } from "./mock/tauri";
import { LIVE_APPS, PLAYING, defaultBackend, type Backend } from "./mock/fixtures";

/** Install the mock, load the app, and wait for the boot commands to land. */
async function boot(page: Page, overrides: Partial<Backend> = {}): Promise<void> {
  await installTauriMock(page, overrides);
  await page.goto("/");
  // The "Loading…" toast clears when get_config resolves; a rail row (or the empty-state
  // line, or the wizard) means the first render past boot is on screen.
  await expect(page.locator(".toast")).toHaveCount(0);
  await expect(page.locator(".xitem, .gtile, .lrow, .xempty, .wizard").first()).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
}

/** Separate presses must not be throttled like a held key. */
async function nav(page: Page, key: string, times = 1): Promise<void> {
  for (let i = 0; i < times; i++) {
    await page.keyboard.press(key);
  }
}

async function shot(page: Page, name: string): Promise<void> {
  const project = test.info().project.name;
  await page.screenshot({ path: `e2e/screenshots/${project}/${name}.png`, animations: "disabled" });
}

test.afterEach(async ({ page }) => {
  // Empty unless the frontend grew a command the harness hasn't taught the mock about.
  expect(await unmockedCommands(page)).toEqual([]);
});

test.describe("library views", () => {
  test("01 home dashboard", async ({ page }) => {
    await boot(page);
    await page.keyboard.press("h"); // Home: pinned favorites, then recents
    await expect(page.locator(".xcat.sel .xclabel")).toHaveText("Home");
    await shot(page, "01-home-dashboard");
  });

  test("02 games rail", async ({ page }) => {
    await boot(page); // Games is the category the app opens on
    await expect(page.locator(".xcat.sel .xclabel")).toHaveText("Games");
    await shot(page, "02-games-rail");
  });

  test("03 games rail, scrolled", async ({ page }) => {
    await boot(page);
    await nav(page, "ArrowDown", 4); // the rail translates so the focused row sits on top
    await expect(page.locator(".xitem.focused")).toContainText("ELDEN RING");
    await shot(page, "03-games-rail-scrolled");
  });

  test("04 poster grid layout", async ({ page }) => {
    const be = defaultBackend();
    be.config.appearance.layout = "grid";
    await boot(page, { config: be.config });
    await expect(page.locator(".gtile").first()).toBeVisible();
    await shot(page, "04-layout-grid");
  });

  test("05 list layout", async ({ page }) => {
    const be = defaultBackend();
    be.config.appearance.layout = "list";
    await boot(page, { config: be.config });
    await expect(page.locator(".lrow").first()).toBeVisible();
    await shot(page, "05-layout-list");
  });

  test("06 settings", async ({ page }) => {
    await boot(page);
    await page.keyboard.press("p");
    await expect(page.locator(".xcat.sel .xclabel")).toHaveText("Settings");
    await shot(page, "06-settings");
  });

  test("OLED rail at 4K with large text", async ({ page }) => {
    await page.setViewportSize({ width: 3840, height: 2160 });
    await page.clock.setFixedTime(new Date(2026, 11, 15, 20, 14));
    const { config } = defaultBackend();
    Object.assign(config.settings, { theme: "oled", ui_scale: "large", accent: "#b14cff" });
    await boot(page, { config });
    await expect(page.locator(".clock")).not.toBeEmpty();
    const thumb = await page.locator(".focused .xthumb").boundingBox();
    const wrap = await page.locator(".xitems-wrap").boundingBox();
    const category = await page.locator(".sel .xcicon").boundingBox();
    if (!thumb || !wrap || !category) throw new Error("Missing XMB geometry");
    expect(thumb.y - wrap.y).toBeGreaterThan(4);
    expect(Math.abs(thumb.x + thumb.width / 2 - category.x - category.width / 2)).toBeLessThan(2);
    await shot(page, "oled-4k-games");
    await nav(page, "ArrowRight");
    await expect(page.locator(".xcat.sel .xclabel")).toHaveText("Movies & TV");
    await shot(page, "oled-4k-video");
  });
});

test("quick taps, category return, and wrap keep the selected game on screen", async ({ page }) => {
  await boot(page);
  const selected = page.locator(".xitem.focused");
  await nav(page, "ArrowDown", 2);
  await expect(selected).toContainText("Dead Cells");
  await nav(page, "ArrowRight");
  await nav(page, "ArrowLeft");
  await expect(selected).toContainText("Dead Cells");
  await nav(page, "ArrowUp", 3);
  await expect(page.locator(".xitems")).toHaveCSS("transition-duration", "0s");
  await expect(selected).toBeInViewport({ ratio: .99 });
  await nav(page, "ArrowDown");
  await expect(selected).toContainText("Baldur's Gate 3");
  await expect(selected).toBeInViewport({ ratio: .99 });
});

test("pad release and loss of focus stop repeat", async ({ page }) => {
  await page.clock.install();
  await boot(page);
  // install() alone leaves the fake clock running at real-time rate, so the Playwright
  // round-trips between press and release also count. On a slow WebKit runner that pushed
  // the 380 ms hold past the second repeat (460 ms) and landed one item too far. Pause it:
  // from here only runFor() moves time.
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1000));
  const pad = (kind: string) => emit(page, "gamepad-event", { kind, code: "DPadDown" });
  await pad("button_pressed");
  await page.clock.runFor(380);
  await pad("button_released");
  await page.clock.runFor(500);
  await expect(page.locator(".xitem.focused")).toContainText("Dead Cells");
  await pad("button_pressed");
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await page.clock.runFor(500);
  await expect(page.locator(".xitem.focused")).toContainText("Deep Rock Galactic");
});

test("the first Enter after an app had the focus counts, and holding Enter launches once", async ({ page }) => {
  await page.clock.install();
  await boot(page);
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1000));
  const launches = () => page.evaluate(() => window.__omnideckMock.calls.filter((c) => c.startsWith("launch_")).length);
  const enter = (type: string, repeat = false) => page.evaluate(([type, repeat]) => {
    document.body.dispatchEvent(new KeyboardEvent(type as string, { key: "Enter", code: "Enter", repeat: repeat as boolean, bubbles: true, cancelable: true }));
  }, [type, repeat] as const);
  await enter("keydown");
  await expect.poll(launches).toBe(1);
  await page.clock.runFor(2000); // past the one-launch-at-a-time pause
  await enter("keydown", true); // still held
  expect(await launches()).toBe(1);
  // The app takes the focus and gets the release. WebKit then calls the next press a repeat.
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await enter("keydown", true);
  await expect.poll(launches).toBe(2);
  await page.clock.runFor(2000);
  await enter("keydown", true);
  expect(await launches()).toBe(2);
});

test("holding the key that wakes the screensaver launches nothing", async ({ page }) => {
  await page.clock.install();
  const { config } = defaultBackend();
  Object.assign(config.screensaver, { enabled: true, idle_dim_secs: 1, ken_burns_secs: 2, blank_secs: 3 });
  await boot(page, { config });
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 5000));
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await page.clock.runFor(5000);
  await expect(page.getByTestId("screensaver")).toHaveClass(/s-blank/);
  for (const repeat of [false, true, true]) {
    await page.evaluate((repeat) => {
      document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", code: "Enter", repeat, bubbles: true, cancelable: true }));
    }, repeat);
  }
  await expect(page.getByTestId("screensaver")).toHaveCount(0);
  expect(await page.evaluate(() => window.__omnideckMock.calls.filter((c) => c.startsWith("launch_")).length)).toBe(0);
});

test("coming back from a game wakes a blanked deck, and a waking press only wakes", async ({ page }) => {
  await page.clock.install();
  const { config } = defaultBackend();
  Object.assign(config.screensaver, { enabled: true, idle_dim_secs: 1, ken_burns_secs: 2, blank_secs: 3 });
  await boot(page, { config });
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 5000));
  const saver = page.getByTestId("screensaver");
  const press = (code: string) => emit(page, "gamepad-event", { kind: "button_pressed", code });
  const launches = () => page.evaluate(() => window.__omnideckMock.calls.filter((c) => c.startsWith("launch_")).length);
  await press("Select"); // whatever the boot left on screen, start from a live UI...
  await press("East"); // ...with nothing open
  await press("South");
  await expect.poll(launches).toBe(1);
  // The game owns the pad now: the page hears nothing until it exits.
  for (const event of ["app-exited", "guide-tap", "guide-hold"]) {
    await page.clock.runFor(5000);
    await expect(saver).toHaveClass(/s-blank/);
    await emit(page, event, event === "app-exited" ? "steam:0" : null);
    await expect(saver).toHaveCount(0);
  }
  await page.keyboard.press("Escape"); // the overview guide-hold opened
  await page.clock.runFor(5000);
  await expect(saver).toHaveClass(/s-blank/);
  await press("South");
  await expect(saver).toHaveCount(0);
  expect(await launches()).toBe(1); // woke the screen, launched nothing
  await press("South");
  await expect.poll(launches).toBe(2);
});

test("Guide on Home with no app open is not an error", async ({ page }) => {
  await boot(page, { inSession: true, switchResult: "nothing" });
  await emit(page, "guide-tap", null);
  await expect(page.locator(".toast")).toHaveText("No app is open");
  await expect(page.locator(".toast.err")).toHaveCount(0);
  await expect(page.locator(".toast")).toHaveCount(0); // and it goes away by itself
});

test("Guide reports an open app that would not come forward", async ({ page }) => {
  await boot(page, { inSession: true, switchResult: "unchanged" });
  await emit(page, "guide-tap", null);
  await expect(page.locator(".toast.err")).toContainText("Couldn't switch app");
});

test("a double press on Power does not exit", async ({ page }) => {
  await boot(page, { inSession: true });
  const press = (code: string) => emit(page, "gamepad-event", { kind: "button_pressed", code });
  const quits = () => page.evaluate(() => window.__omnideckMock.calls.filter((c) => c === "quit").length);
  await page.getByRole("button", { name: "Power menu" }).click();
  await press("South");
  await expect(page.getByRole("dialog")).toContainText("Log out?");
  expect(await quits()).toBe(0);
  await press("East");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(await quits()).toBe(0);
  await page.getByRole("button", { name: "Power menu" }).click();
  await press("South");
  await press("South");
  await expect.poll(quits).toBe(1);
});

test("a pad that disconnects while held, or opens Now Playing, stops the repeat", async ({ page }) => {
  await page.clock.install();
  await boot(page, { nowPlaying: PLAYING });
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 5000));
  const pad = (kind: string, code = "") => emit(page, "gamepad-event", { kind, code });
  const focused = page.locator(".xitem.focused");
  for (const stop of [() => pad("disconnected"), () => pad("button_pressed", "LeftTrigger")]) {
    await pad("button_pressed", "DPadDown");
    await stop();
    const at = await focused.innerText();
    await page.clock.runFor(2000);
    expect(await focused.innerText()).toBe(at);
  }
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

test("a pad left idle does not dim the screen for someone on the keyboard", async ({ page }) => {
  await page.clock.install();
  await boot(page);
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 5000));
  await page.keyboard.press("ArrowDown");
  await emit(page, "idle");
  await page.clock.runFor(1500);
  await expect(page.getByTestId("screensaver")).toHaveCount(0);
  await page.clock.runFor(61_000);
  await expect(page.getByTestId("screensaver")).toHaveClass(/s-dim/); // nobody anywhere: still dims
});

test("reduced motion disables waves and slides, diagnostics are opt-in", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 1280, height: 720 });
  await boot(page);
  await expect(page.locator(".waves svg").first()).toHaveCSS("animation-name", "none");
  await expect(page.locator(".xitems")).toHaveCSS("transition-duration", "0s");
  await expect(page.locator(".fpsbtn")).toHaveCount(0);
  await page.keyboard.press("F3");
  await expect(page.locator(".fpsbtn")).toHaveText(/^[1-9]\d* fps/);
  await page.locator(".clock").click();
  await expect(page.locator(".fpsbtn")).toHaveCount(0);
});

for (const hz of [30, 144]) {
  test(`wallpaper and diagnostics respond to a simulated ${hz} Hz frame clock`, async ({ page }) => {
    await page.addInitScript((rate) => {
      const request = window.requestAnimationFrame.bind(window);
      let last = -1, tick = 0;
      window.requestAnimationFrame = callback => request(time => {
        if (last !== time) tick++;
        last = time;
        callback(tick * 1000 / rate);
      });
    }, hz);
    await boot(page);
    await page.keyboard.press("F3");
    await expect(page.locator(".fpsbtn")).toHaveText(new RegExp(`^${hz} fps`));
    if (hz === 30) {
      const canvas = page.locator(".waves canvas");
      await expect(canvas).toBeVisible();
      expect(await canvas.evaluate((node: HTMLCanvasElement) => node.width)).toEqual(1920);
    } else {
      await expect(page.locator(".waves svg")).toHaveCount(2);
    }
  });
}

test("software paint gets a still wallpaper", async ({ page }) => {
  const { capability } = defaultBackend();
  await boot(page, { capability: { ...capability, software_paint: true } });
  await expect(page.locator(".waves canvas")).toHaveCount(1);
  await expect(page.locator(".waves svg")).toHaveCount(0);
  const running = () => document.getAnimations().filter((a) => a.playState === "running" && a.effect?.getTiming().iterations === Infinity).length;
  expect(await page.evaluate(running)).toBe(0); // nothing left that repaints forever
  await shot(page, "waves-software-paint");
});

for (const height of [1080, 2160]) {
  test(`TV sheets and artwork fit the safe area at ${height}p`, async ({ page }) => {
    const width = height * 16 / 9;
    await page.setViewportSize({ width, height });
    await page.emulateMedia({ reducedMotion: "reduce" });
    const { config, library } = defaultBackend();
    Object.assign(config.settings, { ui_scale: "large", overscan_pct: 3 });
    library.games = [{ ...library.games[0], art_box: "/covers/Box #1.png" }];
    await page.route("http://omnideck.localhost/covers/Box%20%231.png", route =>
      route.fulfill({ path: "src-tauri/icons/128x128@2x.png", contentType: "image/png" }));
    await boot(page, { config, library, inSession: true, cef: true, nowPlaying: PLAYING });
    const cover = page.locator(".focused .xthumb img");
    await expect(cover).toBeVisible();
    await cover.evaluate((image: HTMLImageElement) => image.decode());
    expect(await cover.evaluate((image: HTMLImageElement) => image.naturalWidth >= image.getBoundingClientRect().width)).toBe(true);
    await expect(page.locator(".np-eq i").first()).toHaveCSS("animation-name", "none");
    await expect(page.locator(".np-c svg")).toHaveCount(3);
    for (const [key, text] of [["?", ".hkey"], ["i", ".infogrid dd"], ["n", ".np-t-hint"]]) {
      await page.keyboard.press(key);
      const label = page.locator(text).first();
      await expect(label).toBeVisible();
      expect(await label.evaluate(node => parseFloat(getComputedStyle(node).fontSize))).toBeGreaterThanOrEqual(height * .02);
      const panel = page.locator(".prefs, .np-transport");
      expect(await panel.evaluate(node => node.scrollWidth <= node.clientWidth && node.scrollHeight <= node.clientHeight)).toBe(true);
      await page.keyboard.press("Escape");
      await expect(panel).toHaveCount(0);
    }
  });
}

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

test("the overview closes Now Playing's transport instead of opening under it (XF-3)", async ({ page }) => {
  await boot(page, { nowPlaying: PLAYING, liveApps: LIVE_APPS, inSession: true });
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
  await emit(page, "media-changed", PLAYING);
  await expect.poll(open, { timeout: 4000 }).toBe(0);
  await emit(page, "media-changed", { ...PLAYING, status: "Paused" });
  await expect.poll(open).toBe(1);
  await focus(false); // an app came to the front
  await expect.poll(open, { timeout: 4000 }).toBe(0);
  await focus(true);
  await expect.poll(open).toBe(1);
});

test("with a game launched over music, L1 reaches the music, and down the game's card (FE-6)", async ({ page }) => {
  await boot(page, { nowPlaying: PLAYING });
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
  await page.mouse.move(now.x + now.width / 2, now.y + now.height / 2 + (first ? 1 : 0));
  await expect.poll(at).toBe(0);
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

test.describe("modals", () => {
  test("07 search", async ({ page }) => {
    await boot(page);
    await page.keyboard.press("/");
    await expect(page.getByRole("dialog")).toBeVisible();
    for (const ch of "hollow") await page.keyboard.press(ch); // typed on the OSK's behalf
    await shot(page, "07-modal-search");
  });

  test("08 add apps (catalog)", async ({ page }) => {
    await boot(page);
    await page.keyboard.press("a");
    await expect(page.getByRole("dialog")).toBeVisible();
    await shot(page, "08-modal-catalog");
  });

  test("09 help / controls", async ({ page }) => {
    await boot(page);
    await page.keyboard.press("?");
    await expect(page.getByRole("dialog")).toBeVisible();
    await shot(page, "09-modal-help");
  });

  test("10 item info", async ({ page }) => {
    await boot(page);
    await page.keyboard.press("i"); // info sheet for the focused tile
    await expect(page.getByRole("dialog")).toBeVisible();
    await shot(page, "10-modal-info");
  });

  test("item info: keyboard arrows move between actions, quick taps included", async ({ page }) => {
    await boot(page);
    await page.keyboard.press("i");
    const sheet = page.getByRole("dialog");
    await expect(sheet).toBeVisible();
    const launch = sheet.getByRole("button", { name: /Launch/ });
    const props = sheet.getByRole("button", { name: "Steam properties" });
    await expect(launch).toHaveClass(/padfocus/);
    // Distinct presses well inside the 100 ms repeat throttle must each land.
    await page.keyboard.press("ArrowRight");
    await page.keyboard.press("ArrowLeft");
    await page.keyboard.press("ArrowRight");
    await expect(props).toHaveClass(/padfocus/);
    await expect(launch).not.toHaveClass(/padfocus/);
    await page.keyboard.press("ArrowUp");
    await expect(launch).toHaveClass(/padfocus/);
  });

  test("11 power menu", async ({ page }) => {
    await boot(page);
    await page.getByRole("button", { name: "Power menu" }).click();
    await expect(page.getByRole("dialog")).toBeVisible();
    await shot(page, "11-modal-power");
  });
});

test.describe("media library", () => {
  test("12 jellyfin root", async ({ page }) => {
    await boot(page);
    await nav(page, "ArrowRight"); // Games -> Movies & TV
    await page.locator(".xitem").first().click(); // the synthetic Media Library tile
    await expect(page.getByRole("dialog")).toBeVisible();
    await expect(page.locator(".crow").first()).toBeVisible();
    await shot(page, "12-media-root");
  });

  test("13 drilled into TV Shows", async ({ page }) => {
    await boot(page);
    await nav(page, "ArrowRight"); // Games -> Movies & TV
    await page.locator(".xitem").first().click();
    await page.locator(".crow", { hasText: "TV Shows" }).click();
    await expect(page.locator("#dlg-media")).toHaveText("TV Shows");
    await shot(page, "13-media-tv-shows");
  });
});

test("the Media Library tile can be pinned to Home and opened from there (XF-15)", async ({ page }) => {
  await boot(page);
  await page.keyboard.press("h");
  await nav(page, "ArrowRight", 2); // Home -> Games -> Movies & TV: the Media Library tile is first
  await expect(page.locator(".xitem.focused .xname")).toHaveText("Media Library");
  await page.keyboard.press("f");
  await page.keyboard.press("h");
  const tile = page.locator(".xitem .xname", { hasText: "Media Library" });
  await expect(tile).toHaveCount(1);
  await tile.click();
  await expect(page.locator("#dlg-media")).toBeVisible();
});

test.describe("overlays", () => {
  test("14 now playing transport", async ({ page }) => {
    await boot(page, { nowPlaying: PLAYING });
    await expect(page.locator(".nowplaying").first()).toBeVisible();
    await page.keyboard.press("n"); // L1 on a pad
    await expect(page.locator(".np-transport")).toBeVisible();
    await shot(page, "14-now-playing");
  });

  test("15 deck switcher", async ({ page }) => {
    await boot(page, { liveApps: LIVE_APPS });
    await emit(page, "guide-hold", null); // Guide hold / Ctrl+Alt+Insert opens the overview (#101: tap = Home)
    await expect(page.locator("section.deck")).toBeVisible();
    await shot(page, "15-deck-switcher");
  });

  test("16 first-run wizard", async ({ page }) => {
    const be = defaultBackend();
    be.config.settings.onboarded = false;
    await boot(page, { config: be.config });
    await shot(page, "16-wizard-welcome");
  });
});
