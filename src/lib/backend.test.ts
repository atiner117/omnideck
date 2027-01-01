import { beforeEach, describe, expect, it, vi } from "vitest";

const { invoke, listen } = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen }));

import * as api from "./backend";

describe("task overview IPC contract", () => {
  beforeEach(() => { invoke.mockReset(); listen.mockReset(); });

  it("taps switch Home / last app without a launch id and reports direction", async () => {
    invoke.mockResolvedValueOnce("home").mockResolvedValueOnce("app")
      .mockResolvedValueOnce("nothing").mockResolvedValueOnce("unchanged");
    expect(await api.switchApp()).toBe("home");
    expect(await api.switchApp()).toBe("app");
    expect(await api.switchApp()).toBe("nothing");
    expect(await api.switchApp()).toBe("unchanged");
    expect(invoke).toHaveBeenCalledWith("switch_app", { id: null });
  });

  it("selects Home separately from cancel/restore", async () => {
    await api.deckHome();
    expect(invoke).toHaveBeenCalledExactlyOnceWith("deck_home");
    await api.deckCancel();
    expect(invoke).toHaveBeenLastCalledWith("deck_cancel");
  });

  it("routes hold and tap as distinct events", async () => {
    const callback = vi.fn();
    await api.onGuideHold(callback);
    await api.onGuideTap(callback);
    expect(listen).toHaveBeenNthCalledWith(1, "guide-hold", callback);
    expect(listen).toHaveBeenNthCalledWith(2, "guide-tap", callback);
  });
});

describe("saving to config.toml", () => {
  beforeEach(() => { invoke.mockReset(); });

  it("sends only what changed", async () => {
    await api.saveSettings({ grid_columns: 7 });
    expect(invoke).toHaveBeenLastCalledWith("save_settings", { patch: { grid_columns: 7 } });
    await api.setFavorite("steam:1", true);
    expect(invoke).toHaveBeenLastCalledWith("set_favorite", { id: "steam:1", on: true });
  });

  it("runs saves one after the other, also after one that failed", async () => {
    const order: string[] = [];
    invoke.mockImplementation(async (_command: string, args: { id: string }) => {
      await new Promise((done) => setTimeout(done, args.id === "slow" ? 20 : 0));
      order.push(args.id);
      if (args.id === "slow") throw new Error("disk full");
    });
    const slow = api.setFavorite("slow", true);
    const fast = api.setFavorite("fast", true);
    await expect(slow).rejects.toThrow("disk full");
    await fast;
    expect(order).toEqual(["slow", "fast"]);
  });

  it("starts an app without waiting for a save, except for a tile's enhancement", async () => {
    const order: string[] = [];
    invoke.mockImplementation(async (command: string) => {
      if (command !== "launch_command") await new Promise((done) => setTimeout(done, 30)); // a slow disk
      order.push(command);
    });
    const star = api.setFavorite("a", true);
    await api.launchCommand(["a"], "A", "a#1");
    await star;
    expect(order).toEqual(["launch_command", "set_favorite"]);
    const change = api.setEnhancement("a", "auto");
    await api.launchCommand(["a"], "A", "a#2");
    await change;
    expect(order.slice(2)).toEqual(["set_enhancement", "launch_command"]);
  });
});
