// The games after the library was read again while OmniDeck runs. What is new always counts. What
// is missing counts only if the scan went as well as the last good one: a launcher that is writing
// its files, or a drive that is gone for a moment, must not take games away.
import type { Game, Library } from "./backend";

/** `shown`: the games on screen; `known`: the errors of the scan they came from. */
export function takeScan(shown: Game[], known: string[], lib: Library): { games: Game[]; errors: string[] } {
  // Steam drops the "installed" flag of a game while it updates it.
  const had = new Set(shown.filter((g) => g.installed).map((g) => g.id));
  const games = lib.games.map((g) => (had.has(g.id) ? { ...g, installed: true } : g));
  if (lib.errors.every((e) => known.includes(e))) return { games, errors: lib.errors };
  const found = new Set(games.map((g) => g.id));
  const all = [...games, ...shown.filter((g) => !found.has(g.id))];
  const name = (g: Game) => g.name.toLowerCase();
  return { games: all.sort((a, b) => (name(a) < name(b) ? -1 : name(a) > name(b) ? 1 : 0)), errors: known }; // as the backend sorts
}
