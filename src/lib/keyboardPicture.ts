// Draws the on-screen keyboard that src-tauri/src/keyboard.rs shows over an app. Only the
// picture is made here, because the fonts and colors are; the page is hidden while it is used.
import type { KeyboardPicture } from "./bindings/KeyboardPicture";

export type Look = { accent: string; font: string };

/** What the buttons are called, by their place on the pad. */
const PAD: Record<string, string> = { north: "△", west: "□", l1: "L1", r1: "R1", l2: "L2", r2: "R2" };

/** A PNG data URL with every key plain, or every key lit. */
export function drawKeyboard(p: KeyboardPicture, lit: boolean, look: Look): string {
  const canvas = document.createElement("canvas");
  canvas.width = p.width;
  canvas.height = p.height;
  const g = canvas.getContext("2d");
  if (!g) throw new Error("no canvas");
  const kw = p.width / p.columns, kh = p.height / p.rows, gap = kh * 0.05;
  g.fillStyle = "#0a0f19"; // opaque: it can be over anything
  g.beginPath(); g.roundRect(0, 0, p.width, p.height, kh * 0.18); g.fill();
  g.textAlign = "center";
  g.textBaseline = "middle";
  for (const k of p.keys) {
    const x = k.col * kw, y = k.row * kh, w = k.span * kw;
    const character = k.label.length === 1 && !k.pad;
    g.fillStyle = lit ? look.accent : character ? "#1d2740" : "#131b2d";
    g.beginPath(); g.roundRect(x + gap, y + gap, w - 2 * gap, kh - 2 * gap, kh * 0.12); g.fill();
    g.fillStyle = lit ? "#05070b" : "#f2f6fc";
    g.font = `650 ${Math.round(kh * (character ? 0.46 : 0.27))}px ${look.font}`;
    g.fillText(k.label, x + w / 2, y + kh * (k.pad ? 0.64 : 0.53), w - 4 * gap);
    if (k.pad) {
      g.globalAlpha = 0.75;
      g.font = `650 ${Math.round(kh * 0.21)}px ${look.font}`;
      g.fillText(PAD[k.pad] ?? k.pad, x + w / 2, y + kh * 0.3, w - 4 * gap);
      g.globalAlpha = 1;
    }
  }
  return canvas.toDataURL("image/png");
}
