import { describe, expect, it } from "vitest";
import type { Enhancement } from "./bindings/Enhancement";
import { canEnhance, enhancementLabel, nextEnhancement } from "./enhance";

describe("streaming enhancement", () => {
  it("cycles through every choice and back to Off", () => {
    let mode: Enhancement = "off";
    const seen: string[] = [];
    do { seen.push(enhancementLabel(mode)); mode = nextEnhancement(mode); } while (mode !== "off");
    expect(seen).toEqual(["Off", "Auto", "NIS", "FSR", "SGSR"]);
  });

  it("is offered on web tiles only, not on cloud gaming or native apps", () => {
    const web = { exec: ["BROWSER", "--app=https://www.netflix.com"] };
    expect(canEnhance(web, "video")).toBe(true);
    expect(canEnhance(web, "games")).toBe(false);
    expect(canEnhance({ exec: ["kodi"] }, "video")).toBe(false);
    expect(canEnhance({ exec: [] }, "video")).toBe(false);
  });
});
