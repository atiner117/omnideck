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
};

/** Display name of the launcher a game was imported from ("Steam", "Lutris"). */
export function gameSourceLabel(g: Game): string {
  return SOURCE_LABEL[g.source] ?? g.source;
}

export type Tile =
  | { kind: "game"; id: string; cat: string; game: Game }
  | { kind: "app"; id: string; cat: string; app: App };
