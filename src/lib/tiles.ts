// A rail/list entry: either an imported game (Steam, Lutris, …) or a catalog/custom app,
// tagged with the category it appears under. Built by the page, rendered by the rail and
// SearchModal.
import type { App, Game } from "./backend";

const SOURCE_LABEL: Record<Game["source"], string> = {
  steam: "Steam",
  lutris: "Lutris",
  epic: "Epic",
  gog: "GOG",
  amazon: "Amazon",
  retroarch: "RetroArch",
  pcsx2: "PCSX2",
  dolphin: "Dolphin",
  cemu: "Cemu",
  azahar: "Azahar",
};

const EMULATORS: ReadonlySet<string> = new Set<Game["source"]>(["retroarch", "pcsx2", "dolphin", "cemu", "azahar"]);

/** From an emulator's game folder. Nothing there says when it was last played, so OmniDeck notes
 *  it like the start of an app. */
export const isEmulatorGame = (g: Game): boolean => EMULATORS.has(g.source);

/** Display name of the launcher a game was imported from ("Steam", "Lutris"). */
export function gameSourceLabel(g: Game): string {
  return SOURCE_LABEL[g.source] ?? g.source;
}

export type Tile =
  | { kind: "game"; id: string; cat: string; game: Game }
  | { kind: "app"; id: string; cat: string; app: App };
