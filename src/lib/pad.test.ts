import { beforeEach, describe, expect, it, vi } from "vitest";
import type { PadStyle } from "./backend";

let send: (style: PadStyle) => void;
let answer: (style: PadStyle | null) => void;
const off = vi.fn();
vi.mock("./backend", () => ({
  onPadStyle: vi.fn(async (cb: (e: { payload: PadStyle }) => void) => { send = (payload) => cb({ payload }); return off; }),
  padStyle: vi.fn(() => new Promise((r) => (answer = r))),
}));
import { followPad, pad } from "./pad.svelte";

beforeEach(() => { pad.style = null; });

describe("followPad", () => {
  it("starts with the pad that was there first and then follows every change", async () => {
    const stop = await followPad();
    expect(pad.hints.south).toBe("✕");
    answer("xbox");
    await vi.waitFor(() => expect(pad.hints.south).toBe("A"));
    send("playstation");
    expect(pad.hints.south).toBe("✕");
    send("nintendo");
    expect(pad.hints.south).toBe("B");
    stop();
    expect(off).toHaveBeenCalled();
  });
  it("does not let a late answer undo a newer change", async () => {
    await followPad();
    send("nintendo");
    answer("xbox");
    await new Promise((r) => setTimeout(r));
    expect(pad.style).toBe("nintendo");
  });
});
