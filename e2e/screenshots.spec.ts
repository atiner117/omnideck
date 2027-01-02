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

test("Guide in an app that came up over the overview is meant for the app", async ({ page }) => {
  await boot(page, { inSession: true, liveApps: LIVE_APPS, switchResult: "home" });
  const calls = (name: string) => page.evaluate((n) => window.__omnideckMock.calls.filter((c) => c === n).length, name);
  const front = (deck: boolean) => page.evaluate((d) => { document.hasFocus = () => d; }, deck);
  await emit(page, "guide-hold", null);
  await expect(page.locator("section.deck")).toBeVisible();
  await front(false); // the app that was still loading
  await emit(page, "guide-hold", null);
  await expect.poll(() => calls("deck_open")).toBe(2);
  await front(true);
  await expect(page.locator("section.deck")).toBeVisible();
  await front(false);
  await emit(page, "guide-tap", null);
  await expect.poll(() => calls("switch_app")).toBe(1);
  await expect(page.locator("section.deck")).toHaveCount(0);
  expect(await calls("deck_cancel")).toBe(0);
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
  await expect(page.getByRole("dialog")).not.toContainText("Still open");
  expect(await quits()).toBe(0);
  await press("East");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(await quits()).toBe(0);
  await page.getByRole("button", { name: "Power menu" }).click();
  await press("South");
  await press("South");
  await expect.poll(quits).toBe(1);
});

test("the page draws the on-screen keyboard at the size it is asked for", async ({ page }) => {
  await boot(page);
  const cap = (label: string, col: number, span: number, pad = "") => ({ label, pad, row: 0, col, span });
  await emit(page, "keyboard-draw", { layer: 0, width: 400, height: 50, columns: 4, rows: 1, keys: [cap("ß", 0, 1), cap("Space", 1, 3, "north")] });
  await expect.poll(() => page.evaluate(() => window.__omnideckMock.backend.keyboard?.length)).toBe(2);
  // The middle of the space bar's upper left part has no letters on it: plain and lit differ there.
  const at = (i: number) => page.evaluate(async (i) => {
    const img = new Image();
    img.src = window.__omnideckMock.backend.keyboard![i];
    await img.decode();
    const c = Object.assign(document.createElement("canvas"), { width: img.width, height: img.height }).getContext("2d")!;
    c.drawImage(img, 0, 0);
    return [img.width, img.height, ...c.getImageData(130, 12, 1, 1).data];
  }, i);
  const [plain, lit] = [await at(0), await at(1)];
  expect(plain.slice(0, 2)).toEqual([400, 50]);
  expect(lit.slice(0, 2)).toEqual([400, 50]);
  expect([plain[5], lit[5]]).toEqual([255, 255]); // nothing of the app shows through a key
  expect(lit.slice(2, 5)).not.toEqual(plain.slice(2, 5));
});

test("the question before logging out names what is still open", async ({ page }) => {
  await boot(page, { liveApps: LIVE_APPS });
  await page.getByRole("button", { name: "Power menu" }).click();
  await emit(page, "gamepad-event", { kind: "button_pressed", code: "South" });
  await expect(page.getByRole("dialog")).toContainText("Still open: ELDEN RING, Spotify. What is not saved");
});

test("logging out closes what is open first, and says so until it is done", async ({ page }) => {
  await boot(page, { inSession: true, liveApps: LIVE_APPS, sessionEnd: { after: 1000, error: "denied" } });
  const press = (code: string) => emit(page, "gamepad-event", { kind: "button_pressed", code });
  const dialog = page.getByRole("dialog");
  await page.getByRole("button", { name: "Power menu" }).click();
  await press("South");
  await expect(dialog).toContainText("Still open: ELDEN RING, Spotify. OmniDeck closes this first");
  await press("South");
  await expect(dialog).toContainText("Closing ELDEN RING, Spotify first");
  await press("South");
  await press("East");
  await expect(dialog).toBeVisible();
  expect(await page.evaluate(() => window.__omnideckMock.calls.filter((c) => c === "quit").length)).toBe(1);
  await expect(dialog).toHaveCount(0);
  await expect(page.locator(".toast.err")).toContainText("Couldn't exit");
});

test("while a game still saves the message stays, and a button ends the wait", async ({ page }) => {
  await page.clock.install();
  await boot(page, { inSession: true, liveApps: LIVE_APPS, sessionEnd: { after: 600_000, error: null } });
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 5000));
  // No faster than a thumb: a second press at once can count as a double tap.
  const press = async (code: string) => {
    await emit(page, "gamepad-event", { kind: "button_pressed", code });
    await page.clock.runFor(400);
  };
  const asked = () => page.evaluate(() => window.__omnideckMock.calls.filter((c) => c === "stop_waiting").length);
  const dialog = page.getByRole("dialog");
  const end = dialog.getByRole("button", { name: "Don't wait" });
  await page.getByRole("button", { name: "Power menu" }).click();
  await press("South");
  await press("South");
  await page.clock.runFor(10_000);
  await expect(dialog).toContainText("Closing ELDEN RING, Spotify first");
  await expect(end).toHaveCount(0);

  await emit(page, "still-saving", ["ELDEN RING"]);
  await expect(dialog).toContainText("Still saving: ELDEN RING.");
  await page.clock.runFor(50_000); // the whole minute
  await expect(end).toBeVisible();
  // Nobody loses a save by pressing on, or back.
  for (const code of ["South", "South", "East", "North"]) await press(code);
  expect(await asked()).toBe(0);
  await press("DPadRight");
  await expect(end).toHaveClass(/padfocus/);
  await press("South");
  await press("South");
  expect(await asked()).toBe(1);
  await expect(end).toHaveCount(0);
  await expect(dialog).toContainText("One moment");
  // Nothing ends the session: the message does not stay for good.
  await page.clock.runFor(21_000);
  await expect(dialog).toHaveCount(0);
});

test("Enter presses the button that is marked while a game still saves, not the one Tab went to", async ({ page }) => {
  await boot(page, { inSession: true, liveApps: LIVE_APPS, sessionEnd: { after: 600_000, error: null } });
  const asked = () => page.evaluate(() => window.__omnideckMock.calls.filter((c) => c === "stop_waiting").length);
  const dialog = page.getByRole("dialog");
  const keep = dialog.getByRole("button", { name: "Keep waiting" });
  const end = dialog.getByRole("button", { name: "Don't wait" });
  // No faster than a thumb: a second Enter at once can count as a double press.
  const key = async (k: string) => { await page.keyboard.press(k); await page.waitForTimeout(450); };
  await page.getByRole("button", { name: "Power menu" }).click();
  await key("Enter");
  await key("Enter");
  await emit(page, "still-saving", ["ELDEN RING"]);
  await expect(keep).toHaveClass(/padfocus/);

  await end.focus();
  await key("Shift+Tab");
  await key("Tab");
  await expect(end).toBeFocused();
  await expect(end).toHaveClass(/padfocus/);
  await key("ArrowLeft");
  await expect(keep).toHaveClass(/padfocus/);
  await key("Enter");
  await key("Space");
  expect(await asked()).toBe(0);

  // The mouse marks a button too, without a click.
  await end.focus();
  await expect(end).toHaveClass(/padfocus/);
  const box = (await keep.boundingBox())!;
  for (const at of [0.3, 0.5, 0.7]) await page.mouse.move(box.x + box.width * at, box.y + box.height / 2);
  await expect(keep).toHaveClass(/padfocus/);
  await key("Space");
  await key("Enter");
  expect(await asked()).toBe(0);

  await key("ArrowRight");
  await key("Enter");
  expect(await asked()).toBe(1);
});

test("a pad that disconnects while held, or opens Now Playing, stops the repeat", async ({ page }) => {
  await page.clock.install();
  await boot(page, { nowPlaying: [PLAYING] });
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

test("a player without a title keeps the screen on, and its card has its name", async ({ page }) => {
  const config = defaultBackend().config;
  Object.assign(config.screensaver, { enabled: true, idle_dim_secs: 1, ken_burns_secs: 2, blank_secs: 3 });
  await page.clock.install();
  await boot(page, { config, nowPlaying: [{ ...PLAYING, title: "", artist: "" }] });
  await expect(page.locator(".nowplaying b")).toHaveText("Spotify");
  await page.clock.runFor(10_000);
  await expect(page.getByTestId("screensaver")).toHaveCount(0);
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
    await boot(page, { config, library, inSession: true, cef: true, nowPlaying: [PLAYING] });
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

test("the next episode is offered after one has ended, and plays only when asked for", async ({ page }) => {
  await boot(page);
  const next = { ...defaultBackend().mediaSections.next_up[0] };
  const dialog = page.locator("[aria-labelledby=dlg-next]");
  const plays = () => page.evaluate(() => window.__omnideckMock.calls.filter((c) => c === "media_play").length);
  const press = async (code: string) => {
    await emit(page, "gamepad-event", { kind: "button_pressed", code });
    await emit(page, "gamepad-event", { kind: "button_released", code });
  };
  await emit(page, "media-next", next);
  await expect(dialog).toContainText(next.name);
  await expect(dialog).toContainText("Severance · S2 E3");
  await press("East");
  await expect(dialog).toHaveCount(0);
  expect(await plays()).toBe(0);
  await emit(page, "media-next", next);
  await press("South");
  await expect(dialog).toHaveCount(0);
  await expect.poll(plays).toBe(1);
  // Never over something that was opened meanwhile.
  await page.keyboard.press("/");
  await emit(page, "media-next", next);
  await expect(dialog).toHaveCount(0);
  await page.keyboard.press("Escape");
  await emit(page, "media-next", next);
  await expect(dialog).toHaveCount(1);
  await press("East");
  // Nor behind something that was started after the film.
  await press("South");
  await emit(page, "media-next", next);
  await page.waitForTimeout(200);
  await expect(dialog).toHaveCount(0);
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
    await boot(page, { nowPlaying: [PLAYING] });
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
