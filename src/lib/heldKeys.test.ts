import { describe, expect, it } from "vitest";
import { HeldKeys, REPEAT_WAIT_MS, waited } from "./heldKeys";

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

describe("waited", () => {
  it("lets a repeat through that comes as the key repeats", () => {
    expect(waited({ timeStamp: 1000 }, 1000 + 40)).toBe(false);
    expect(waited({ timeStamp: 1000 }, 1000 + REPEAT_WAIT_MS)).toBe(false);
  });

  it("drops one that waited behind a slow paint", () => {
    expect(waited({ timeStamp: 1000 }, 1000 + REPEAT_WAIT_MS + 1)).toBe(true);
    expect(waited({ timeStamp: 1000 }, 1000 + 2000)).toBe(true);
  });
});
