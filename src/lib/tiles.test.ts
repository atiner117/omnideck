import { describe, expect, it } from "vitest";
import { gameSourceLabel, isEmulatorGame } from "./tiles";
import type { Game } from "./backend";

const g = (source: Game["source"]) => ({ source }) as Game;

describe("isEmulatorGame", () => {
  it("is true for emulators only", () => {
    expect((["steam", "lutris", "epic", "gog", "amazon"] as const).some((s) => isEmulatorGame(g(s)))).toBe(false);
    expect((["retroarch", "pcsx2", "dolphin", "cemu", "azahar"] as const).every((s) => isEmulatorGame(g(s)))).toBe(true);
  });
});

describe("gameSourceLabel", () => {
  it("names the launcher a game came from", () => {
    expect(gameSourceLabel(g("steam"))).toBe("Steam");
    expect(gameSourceLabel(g("lutris"))).toBe("Lutris");
    expect(gameSourceLabel(g("epic"))).toBe("Epic");
    expect(gameSourceLabel(g("gog"))).toBe("GOG");
    expect(gameSourceLabel(g("amazon"))).toBe("Amazon");
  });
  it("falls back to the raw source for one the UI doesn't know yet", () => {
    expect(gameSourceLabel(g("someday" as Game["source"]))).toBe("someday");
  });
});
