import { describe, expect, it } from "vitest";
import { AskAgain } from "./askAgain";

describe("AskAgain", () => {
  it("asks once, then again after a while, each time later", () => {
    let t = 0;
    const a = new AskAgain(30_000, () => t);
    expect(a.take("x")).toBe(true);
    t = 29_999; expect(a.take("x")).toBe(false);
    t = 30_000; expect(a.take("x")).toBe(true);
    t = 89_999; expect(a.take("x")).toBe(false);
    t = 90_000; expect(a.take("x")).toBe(true);
  });
  it("never waits longer than an hour", () => {
    let t = 0;
    const a = new AskAgain(30_000, () => t);
    for (let i = 0; i < 20; i++) { a.take("x"); t += 3_600_000; }
    expect(a.take("x")).toBe(true);
    t += 3_599_999; expect(a.take("x")).toBe(false);
  });
  it("keeps every picture apart and forgets all at once", () => {
    const a = new AskAgain(30_000, () => 0);
    expect([a.take("x"), a.take("y"), a.take("x")]).toEqual([true, true, false]);
    a.clear();
    expect(a.take("x")).toBe(true);
  });
});
