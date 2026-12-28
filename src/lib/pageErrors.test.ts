import { describe as group, expect, it } from "vitest";
import { describe } from "./pageErrors";

group("page errors in the log", () => {
  it("say what and where, once", () => {
    const e = new TypeError("x is not a function");
    e.stack = "TypeError: x is not a function\n    at open (page.js:1:2)";
    expect(describe(e)).toBe("TypeError: x is not a function\nat open (page.js:1:2)");
    e.stack = "open@page.js:1:2"; // WebKit
    expect(describe(e)).toBe("TypeError: x is not a function\nopen@page.js:1:2");
  });
  it("take anything that was thrown, in a bearable length", () => {
    expect(describe("no server")).toBe("no server");
    expect(describe(undefined)).toBe("undefined");
    expect(describe(new Error("x".repeat(9000))).length).toBe(1500);
  });
});
