import { describe, expect, it } from "vitest";
import { pointerMoved, pointerRests } from "./pointer";

describe("pointerMoved", () => {
  it("is true for a real move and false for the same position again (a scroll under a resting pointer)", () => {
    pointerRests();
    expect(pointerMoved({ clientX: 10, clientY: 10 })).toBe(false); // only says where it is
    expect(pointerMoved({ clientX: 10, clientY: 10 })).toBe(false);
    expect(pointerMoved({ clientX: 11, clientY: 10 })).toBe(true);
    expect(pointerMoved({ clientX: 11, clientY: 10 })).toBe(false);
  });
  it("starts again with each dialog: an app may have moved the pointer meanwhile", () => {
    pointerRests();
    pointerMoved({ clientX: 10, clientY: 10 });
    pointerRests();
    expect(pointerMoved({ clientX: 500, clientY: 400 })).toBe(false);
    expect(pointerMoved({ clientX: 501, clientY: 400 })).toBe(true);
  });
});
