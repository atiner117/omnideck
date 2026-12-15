import { afterEach, describe, expect, it, vi } from "vitest";
import { artUrl } from "./art";

describe("local artwork URLs", () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it.each(["omnideck://localhost", "http://omnideck.localhost"])("uses the runtime base %s", (base) => {
    const convertFileSrc = vi.fn((path: string, _protocol: string) => `${base}/${encodeURIComponent(path)}`);
    vi.stubGlobal("window", { __TAURI_INTERNALS__: { convertFileSrc } });
    expect(artUrl("/data/Game's (2026)/box #1.png")).toBe(`${base}/data/Game%27s%20%282026%29/box%20%231.png`);
    expect(convertFileSrc).toHaveBeenCalledWith("", "omnideck");
  });

  it("encodes filenames without allowing CSS url punctuation to escape", () => {
    expect(artUrl("/home/a/My Game's (2026)/cover #1.jpg"))
      .toBe("omnideck://localhost/home/a/My%20Game%27s%20%282026%29/cover%20%231.jpg");
  });
  it("does not turn remote URLs or relative paths into artwork requests", () => {
    expect(artUrl("https://example.com/cover.jpg")).toBe("");
    expect(artUrl("cover.jpg")).toBe("");
  });
});
