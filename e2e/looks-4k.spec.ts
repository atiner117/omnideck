// What the 4K TV and the Light theme showed wrong on 28 December: the Grid's focus ring cut off at
// the edges, the wizard's values white on white in Light, and TV calibration and the confirm line
// that stopped growing at 1080p sizes.
import { expect, test, type Page } from "@playwright/test";
import { installTauriMock, unmockedCommands } from "./mock/tauri";
import { defaultBackend, type Backend } from "./mock/fixtures";

async function boot(page: Page, overrides: Partial<Backend> = {}): Promise<void> {
  await installTauriMock(page, overrides);
  await page.goto("/");
  await expect(page.locator(".toast")).toHaveCount(0);
  await expect(page.locator(".xitem, .gtile, .lrow, .xempty, .wizard").first()).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
}

test.afterEach(async ({ page }) => {
  expect(await unmockedCommands(page)).toEqual([]);
});

/** Font size of the first element matching `sel`, in px. */
const fontPx = (page: Page, sel: string) =>
  page.locator(sel).first().evaluate((el) => parseFloat(getComputedStyle(el).fontSize));

for (const [w, h] of [[1920, 1080], [3840, 2160]] as const) {
  test(`the Grid's focus ring is whole on every side of the first tiles, ${h}p`, async ({ page }) => {
    await page.setViewportSize({ width: w, height: h });
    const be = defaultBackend();
    be.config.appearance.layout = "grid";
    await boot(page, { config: be.config });
    const tiles = page.locator(".gtile");
    await expect(tiles.first()).toBeVisible();
    // The first tile (focused at the start), then the second (first row, not first column).
    for (const i of [0, 1]) {
      if (i) await page.keyboard.press("ArrowRight");
      await expect(tiles.nth(i)).toHaveClass(/focused/);
      await page.waitForTimeout(200); // the 0.12 s grow transition
      const cut = await tiles.nth(i).evaluate((t) => {
        const ring = 2; // the box-shadow ring outside the scaled tile
        const r = t.getBoundingClientRect();
        const clip = t.closest(".gwrap")!.getBoundingClientRect();
        return {
          top: clip.top - (r.top - ring), left: clip.left - (r.left - ring),
          right: (r.right + ring) - clip.right,
        };
      });
      expect(cut.top, `tile ${i}: px of the ring cut off at the top`).toBeLessThanOrEqual(0);
      expect(cut.left, `tile ${i}: px cut off at the left`).toBeLessThanOrEqual(0);
      expect(cut.right, `tile ${i}: px cut off at the right`).toBeLessThanOrEqual(0);
    }
  });
}

/** WCAG contrast of two CSS colours, resolved by the engine (so var() and hex both work). */
async function contrast(page: Page, sel: string): Promise<number> {
  return page.locator(sel).first().evaluate((el) => {
    const rgb = (css: string) => {
      const probe = document.createElement("i");
      probe.style.color = css;
      document.body.append(probe);
      const m = getComputedStyle(probe).color.match(/[\d.]+/g)!.map(Number);
      probe.remove();
      return m.slice(0, 3);
    };
    const lum = ([r, g, b]: number[]) => {
      const f = (c: number) => { c /= 255; return c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4; };
      return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
    };
    const fg = lum(rgb(getComputedStyle(el).color));
    // The wizard's background is a gradient between these two; the text must hold on both.
    const root = getComputedStyle(document.documentElement);
    return Math.min(...["--surface", "--surface-deep"].map((v) => {
      const bg = lum(rgb(root.getPropertyValue(v).trim()));
      return (Math.max(fg, bg) + 0.05) / (Math.min(fg, bg) + 0.05);
    }));
  });
}

test("the wizard's values and key names are readable in the Light theme", async ({ page }) => {
  const be = defaultBackend();
  be.config.settings.onboarded = false;
  be.config.settings.theme = "light";
  await boot(page, { config: be.config });
  await expect(page.locator(".wfacts b").first()).toBeVisible();
  expect(await contrast(page, ".wfacts b"), "first page: Mode, Games, Apps to add").toBeGreaterThanOrEqual(4.5);
});

test("TV calibration and the confirm line grow with a 4K screen", async ({ page }) => {
  const sizes: Record<string, number> = {};
  for (const [w, h] of [[1920, 1080], [3840, 2160]] as const) {
    await page.setViewportSize({ width: w, height: h });
    await boot(page);
    await page.keyboard.press("p"); // Settings
    await page.getByText("TV safe area (overscan)").click();
    await expect(page.getByRole("dialog", { name: "TV calibration" })).toBeVisible();
    sizes[`hint${h}`] = await fontPx(page, ".ovcal .hint");
    sizes[`title${h}`] = await fontPx(page, ".ovcal h2");
    await page.keyboard.press("Escape");
    await expect(page.getByRole("dialog", { name: "TV calibration" })).toHaveCount(0);
    await page.getByRole("button", { name: "Power menu" }).click();
    await page.keyboard.press("ArrowDown");
    await page.keyboard.press("ArrowDown"); // Exit, Suspend, Restart
    await page.keyboard.press("Enter");
    await expect(page.locator("#dlg-confirm")).toHaveText("Restart?");
    sizes[`confirm${h}`] = await fontPx(page, ".wlead");
    await page.keyboard.press("Escape");
  }
  // Twice the height, twice the size (within a pixel of rounding), as the other dialogs do.
  for (const k of ["hint", "title", "confirm"]) {
    expect(sizes[`${k}2160`], `${k}: ${sizes[`${k}1080`]} px at 1080p`).toBeGreaterThanOrEqual(sizes[`${k}1080`] * 2 - 1);
  }
});

// Found in review: once the Grid scrolls, scrollIntoView({ block: "nearest" }) puts the focused tile at
// the very edge of the grid, and it grows after that, so the ring was cut off at the bottom or top.
for (const [w, h] of [[1920, 1080], [3840, 2160]] as const) for (const cols of [5, 8]) {
  test(`the Grid's focus ring stays whole while it scrolls, ${h}p, ${cols} columns`, async ({ page }) => {
    await page.setViewportSize({ width: w, height: h });
    const be = defaultBackend();
    be.config.appearance.layout = "grid";
    be.config.settings.grid_columns = cols;
    await boot(page, { config: be.config });
    await page.getByRole("button", { name: "Games" }).first().click().catch(() => {});
    await expect(page.locator(".gtile").nth(10)).toBeAttached();
    const cut = () => page.locator(".gtile.focused").evaluate((t) => {
      const r = t.getBoundingClientRect(), c = t.closest(".gwrap")!.getBoundingClientRect();
      return { top: Math.round(c.top - r.top + 2), bottom: Math.round(r.bottom + 2 - c.bottom) };
    });
    const seen: string[] = [];
    for (const key of ["ArrowDown", "ArrowDown", "ArrowDown", "ArrowUp", "ArrowUp"]) {
      await page.keyboard.press(key);
      await page.waitForTimeout(250); // the grow transition
      if (!(await page.locator(".gtile.focused").count())) break; // left the Grid at its last row
      const c = await cut();
      if (c.top > 0 || c.bottom > 0) seen.push(`${key}: ${JSON.stringify(c)}`);
    }
    expect(seen).toEqual([]);
  });
}
