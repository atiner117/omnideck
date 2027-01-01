// The page the phone remote serves (src-tauri/src/remote_page.html), at the size of a phone.
import { readFileSync } from "node:fs";
import { expect, test, type Page, type Route } from "@playwright/test";

const HTML = readFileSync(new URL("../src-tauri/src/remote_page.html", import.meta.url), "utf8");
const REFUSED = "OmniDeck is not in front. The arrows, OK and Back only work there.";

test.use({ viewport: { width: 390, height: 664 } });

/** Open the page as the QR code does; `answer` plays the server. Returns the calls it gets. */
async function open(page: Page, answer: (path: string, route: Route) => unknown): Promise<string[]> {
  const calls: string[] = [];
  await page.route("http://tv.test/**", (route) => {
    const path = new URL(route.request().url()).pathname;
    if (path === "/") return route.fulfill({ contentType: "text/html", body: HTML });
    calls.push(`${route.request().method()} ${path} ${route.request().headers()["x-remote-token"]}`);
    return answer(path, route);
  });
  await page.goto("http://tv.test/#abc123");
  return calls;
}

const status = (title: string) => ({ json: { ok: true, now_playing: { title, artist: "", status: "Playing", player: "mpv" } } });

test("the token of the pairing link is kept, sent, and gone from the address bar", async ({ page }) => {
  const calls = await open(page, (_, route) => route.fulfill(status("<b>A film</b>")));
  await expect(page.locator("#np")).toContainText("<b>A film</b>");
  expect(page.url()).toBe("http://tv.test/");
  await page.reload();
  await page.getByRole("button", { name: "volume up" }).click();
  await expect.poll(() => calls).toContain("POST /api/volume/up abc123");
  await expect(page.locator("#pair")).toBeHidden();
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(390);
});

test("a long title does not move the buttons", async ({ page }) => {
  await page.clock.install();
  let title = "Short";
  await open(page, (_, route) => route.fulfill(status(title)));
  const next = page.getByRole("button", { name: "next" });
  await expect(page.locator("#np")).toContainText("Short");
  const before = await next.boundingBox();
  title = "A long title of a podcast episode, with a guest and a second guest ".repeat(4);
  await page.clock.runFor(4100);
  await expect(page.locator("#np")).toContainText("second guest");
  expect(await next.boundingBox()).toEqual(before);
  await expect(page.locator("#np")).toContainText("Playing · mpv");
});

test("a refused press says why and is not shown as a lost connection", async ({ page }) => {
  await page.clock.install();
  await open(page, (path, route) =>
    path.startsWith("/api/nav/") ? route.fulfill({ status: 500, json: { ok: false, error: REFUSED } }) : route.fulfill(status("A film")));
  await expect(page.locator("#np")).toContainText("A film");
  await page.clock.runFor(3000);
  await page.getByRole("button", { name: "select" }).click();
  await expect(page.locator("#np")).toHaveText(REFUSED);
  await expect(page.locator("#dot")).toHaveClass("ok");
  await page.clock.runFor(1500); // the title comes again every 4 s: this one must not wipe the reason
  await expect(page.locator("#np")).toHaveText(REFUSED);
  await page.clock.runFor(4000);
  await expect(page.locator("#np")).toContainText("A film");
});

test("a TV that does not answer turns the dot red within seconds", async ({ page }) => {
  await page.clock.install();
  let off = false;
  await open(page, (_, route) => (off ? undefined : route.fulfill(status("A film"))));
  await expect(page.locator("#dot")).toHaveClass("ok");
  off = true;
  await page.getByRole("button", { name: "play / pause" }).click();
  await page.clock.runFor(5500);
  await expect(page.locator("#dot")).toHaveClass("bad");
});

test("a wrong token asks to pair again", async ({ page }) => {
  await open(page, (_, route) => route.fulfill({ status: 401, json: { ok: false, error: "unauthorized" } }));
  await expect(page.locator("#pair")).toBeVisible();
  await expect(page.locator("#dot")).toHaveClass("bad");
});
