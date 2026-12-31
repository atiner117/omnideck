// What the pad's buttons are called in on-screen hints. The names go by where a button sits, not
// by what it says: the app acts on positions (South selects, East goes back), and the letter at
// one position differs between makers. Which style applies is decided in src-tauri/src/pad_style.rs;
// components read the current names from $lib/pad.svelte.
import type { PadStyle } from "./bindings/PadStyle";
import type { IconName } from "./icons";

export type PadHints = Record<
  "south" | "east" | "west" | "north" | "l1" | "r1" | "l2" | "r2" | "l3" | "r3" | "select" | "start" | "guide",
  string
>;

const SHAPES = { south: "✕", east: "◯", west: "□", north: "△", l1: "L1", r1: "R1", l2: "L2", r2: "R2", l3: "L3", r3: "R3" };

const HINTS: Record<PadStyle, PadHints> = {
  playstation: { ...SHAPES, select: "Create", start: "Options", guide: "PS" },
  xbox: { south: "A", east: "B", west: "X", north: "Y", l1: "LB", r1: "RB", l2: "LT", r2: "RT", l3: "LS", r3: "RS", select: "View", start: "Menu", guide: "Guide" },
  nintendo: { south: "B", east: "A", west: "Y", north: "X", l1: "L", r1: "R", l2: "ZL", r2: "ZR", l3: "L stick", r3: "R stick", select: "−", start: "+", guide: "Home" },
};

/** Before any pad has been seen. */
const NO_PAD: PadHints = { ...SHAPES, select: "Select", start: "Start", guide: "Guide" };

export const padHints = (style: PadStyle | null): PadHints => (style ? HINTS[style] : NO_PAD);

/** The drawn version of a shape, for hints that show it on its own. Letters have none. */
export const hintIcon = (hint: string): IconName | undefined =>
  (({ "✕": "cross", "□": "square" }) as Record<string, IconName>)[hint];
