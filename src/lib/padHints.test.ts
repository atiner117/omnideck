import { describe, expect, it } from "vitest";
import { hintIcon, padHints } from "./padHints";

const faces = (style: Parameters<typeof padHints>[0]) => {
  const h = padHints(style);
  return [h.south, h.east, h.west, h.north].join(" ");
};

describe("padHints", () => {
  it("names the face buttons as they are printed at each position", () => {
    expect(faces("playstation")).toBe("✕ ◯ □ △");
    expect(faces("xbox")).toBe("A B X Y");
    expect(faces("nintendo")).toBe("B A Y X"); // the letters swap sides; the actions do not
  });
  it("keeps the shapes and the old names until a pad has been seen", () => {
    expect(faces(null)).toBe("✕ ◯ □ △");
    expect(padHints(null)).toMatchObject({ l1: "L1", r1: "R1", select: "Select", start: "Start", guide: "Guide" });
  });
  it("names the shoulder and middle buttons too", () => {
    expect(padHints("playstation")).toMatchObject({ l1: "L1", r1: "R1", start: "Options", guide: "PS" });
    expect(padHints("xbox")).toMatchObject({ l1: "LB", r1: "RB", select: "View", start: "Menu" });
    expect(padHints("nintendo")).toMatchObject({ l1: "L", r1: "R", select: "−", start: "+", guide: "Home" });
  });
});

describe("hintIcon", () => {
  it("draws the footer's shapes and leaves letters as text", () => {
    expect([hintIcon("✕"), hintIcon("□"), hintIcon("A"), hintIcon("X")]).toEqual(["cross", "square", undefined, undefined]);
  });
});
