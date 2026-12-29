import { describe, expect, it } from "vitest";
import { pointerMoved } from "./pointer";

describe("pointerMoved", () => {
  it("is true for a real move and false for the same position again (a scroll under a resting pointer)", () => {
    expect(pointerMoved({ clientX: 10, clientY: 10 })).toBe(true);
    expect(pointerMoved({ clientX: 10, clientY: 10 })).toBe(false);
    expect(pointerMoved({ clientX: 11, clientY: 10 })).toBe(true);
  });
});
