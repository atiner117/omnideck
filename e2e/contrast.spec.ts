// Small text holds WCAG AA (4.5:1) in every theme: captions, group headings, hints, the typed
// query, the on-screen keys (FE-25). Measured on the page as drawn: colour, opacity and the
// backgrounds behind it, blended. Rail tiles away from the cursor are dimmed on purpose and are
// not part of it; neither are emoji icons.
import { expect, test, type Page } from "@playwright/test";
import { emit, installTauriMock } from "./mock/tauri";
import { defaultBackend } from "./mock/fixtures";

const pad = async (page: Page, code: string) => {
  await emit(page, "gamepad-event", { kind: "button_pressed", code });
  await emit(page, "gamepad-event", { kind: "button_released", code });
};
/** Text under 4.5:1 inside the last `root`, one line per class, emoji and hidden text left out. */
async function lowContrast(page: Page, root: string): Promise<string[]> {
  return page.evaluate((sel) => {
    const parse = (c: string) => {
      const mixed = c.match(/^color\(srgb ([^)]+)\)/); // what color-mix() comes out as
      if (mixed) { const p = mixed[1].split(/[ /]+/).filter(Boolean).map(Number); return { r: p[0] * 255, g: p[1] * 255, b: p[2] * 255, a: p.length > 3 ? p[3] : 1 }; }
      const m = c.match(/rgba?\(([^)]+)\)/); if (!m) return null; const p = m[1].split(/[ ,/]+/).filter(Boolean).map(Number); return { r: p[0], g: p[1], b: p[2], a: p.length > 3 ? p[3] : 1 }; };
    const lum = (c: { r: number; g: number; b: number }) => { const f = (v: number) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b); };
    const blend = (top: { r: number; g: number; b: number; a: number }, under: { r: number; g: number; b: number }) => ({ r: top.r * top.a + under.r * (1 - top.a), g: top.g * top.a + under.g * (1 - top.a), b: top.b * top.a + under.b * (1 - top.a) });
    const bgOf = (el: Element | null): { r: number; g: number; b: number } => {
      const stack: { r: number; g: number; b: number; a: number }[] = [];
      for (let e = el; e; e = e.parentElement) { const c = parse(getComputedStyle(e).backgroundColor); if (c && c.a > 0) { stack.push(c); if (c.a >= 0.99) break; } }
      let base = { r: 0, g: 0, b: 0 };
      for (const c of stack.reverse()) base = blend(c, base);
      return base;
    };
    const out: { ratio: number; text: string; cls: string }[] = [];
    const roots = document.querySelectorAll(sel);
    const r0 = roots[roots.length - 1]; if (!r0) return ["(no root)"];
    const walk = document.createTreeWalker(r0, NodeFilter.SHOW_TEXT);
    for (let n = walk.nextNode(); n; n = walk.nextNode()) {
      const t = n.textContent?.trim(); const el = n.parentElement; if (!t || !el || /^[\p{Extended_Pictographic}\uFE0F\u200D\s]+$/u.test(t) || el.closest(".cicon")) continue;
      const cs = getComputedStyle(el); const b = el.getBoundingClientRect();
      if (b.width === 0 || cs.visibility === "hidden" || Number(cs.opacity) === 0) continue;
      const fg0 = parse(cs.color); if (!fg0) { out.push({ ratio: 0, text: cs.color, cls: el.className.toString().split(" ")[0] }); continue; }
      let op = 1; for (let e: Element | null = el; e; e = e.parentElement) op *= Number(getComputedStyle(e).opacity);
      const bg = bgOf(el); const fg = blend({ ...fg0, a: fg0.a * op }, bg);
      const [L1, L2] = [lum(fg), lum(bg)].sort((x, y) => y - x);
      out.push({ ratio: (L1 + 0.05) / (L2 + 0.05), text: t.slice(0, 24), cls: el.className.toString().split(" ")[0] });
    }
    out.sort((a, b) => a.ratio - b.ratio);
    const seen = new Set<string>(); const low: string[] = [];
    for (const o of out) { if (o.ratio >= 4.5 || seen.has(o.cls)) continue; seen.add(o.cls); low.push(`${o.ratio.toFixed(1)} .${o.cls} "${o.text}"`); }
    return low;
  }, root);
}
for (const theme of ["omnidark", "oled", "light", "high-contrast", "crt", "deck"]) {
  test(`small text holds 4.5:1 in the ${theme} theme`, async ({ page }) => {
    const be = defaultBackend();
    Object.assign(be.config.settings, { theme });
    await installTauriMock(page, be);
    await page.goto("/");
    await expect(page.locator(".xitem").first()).toBeVisible();
    const low: string[] = [];
    await pad(page, "Select"); // search, typed on the on-screen keyboard so it is not dimmed
    await pad(page, "South");
    await expect(page.locator(".csearch")).toContainText("a");
    low.push(...(await lowContrast(page, ".prefs")).map((l) => `search ${l}`));
    await page.keyboard.press("Escape");
    await page.keyboard.press("Escape");
    await page.keyboard.press("a");
    await expect(page.locator(".cgroup").first()).toBeVisible();
    low.push(...(await lowContrast(page, ".prefs")).map((l) => `add apps ${l}`));
    await page.keyboard.press("Escape");
    await page.keyboard.press("p");
    await expect(page.locator(".xitem.focused")).toBeVisible();
    for (const part of [".xitem.focused", ".xshead"]) low.push(...(await lowContrast(page, part)).map((l) => `settings ${l}`));
    expect(low).toEqual([]);
  });
}
