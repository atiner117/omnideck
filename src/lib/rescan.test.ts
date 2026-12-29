import { describe, expect, it } from "vitest";
import type { Game, Library } from "./backend";
import { takeScan } from "./rescan";

const game = (name: string, installed = true) => ({ id: name, name, installed }) as Game;
const scan = (names: string[], errors: string[] = []) => ({ games: names.map((n) => game(n)), errors, libraries: [] }) as unknown as Library;
const names = (r: { games: Game[] }) => r.games.map((g) => g.name);

describe("a new scan of the library", () => {
  const shown = [game("Alpha"), game("Usb game")];
  it("adds and removes games", () => {
    expect(names(takeScan(shown, [], scan(["Alpha", "New"])))).toEqual(["Alpha", "New"]);
  });
  it("with a new error still adds, in the right place, and takes nothing away", () => {
    const pulled = takeScan(shown, [], scan(["Alpha", "New"], ["drive is gone"]));
    expect(names(pulled)).toEqual(["Alpha", "New", "Usb game"]);
    const later = takeScan(pulled.games, pulled.errors, scan(["Alpha", "Later", "New"], ["drive is gone"]));
    expect(names(later)).toEqual(["Alpha", "Later", "New", "Usb game"]);
    expect(names(takeScan(later.games, later.errors, scan(["Alpha", "Later"])))).toEqual(["Alpha", "Later"]); // all is well again
  });
  it("counts as good with an error that was there from the start", () => {
    expect(names(takeScan(shown, ["old drive"], scan(["Alpha"], ["old drive"])))).toEqual(["Alpha"]);
  });
  it("keeps a game that is being updated", () => {
    expect(takeScan(shown, [], { ...scan([]), games: [game("Alpha", false)] }).games[0].installed).toBe(true);
  });
});
