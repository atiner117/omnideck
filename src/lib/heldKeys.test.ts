import { describe, expect, it } from "vitest";
import { HeldKeys } from "./heldKeys";

const key = (code: string, repeat = false) => ({ code, repeat });

describe("HeldKeys", () => {
  it("calls a held key a repeat, whatever else is pressed meanwhile", () => {
    const held = new HeldKeys();
    expect(held.press(key("Enter"))).toBe(false);
    expect(held.press(key("Enter", true))).toBe(true);
    expect(held.press(key("KeyF"))).toBe(false);
    expect(held.press(key("Enter", true))).toBe(true);
  });

  it("takes the first press after the focus was away as a real one, though WebKit says repeat", () => {
    const held = new HeldKeys();
    held.press(key("Enter")); // opens an app, which gets the release
    held.clear();
    expect(held.press(key("Enter", true))).toBe(false);
    expect(held.press(key("Enter", true))).toBe(true); // and holding that one is a repeat again
  });

  it("forgets a released key", () => {
    const held = new HeldKeys();
    held.press(key("Enter"));
    held.release(key("Enter"));
    expect(held.press(key("Enter", true))).toBe(false);
  });
});
