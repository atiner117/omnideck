import { describe, it, expect, vi, beforeEach, type Mock } from "vitest";
import { cardActions, launched, nowPlayingCards, overlayCard, stillOpen, type NowCard, type NpAction } from "./npActions";
import type { MediaInfo } from "./bindings/MediaInfo";

// npActions is the ONE definition of the Now Playing control set, consumed by both the card
// stack and the pad overlay — so these tests pin the gating and the call arguments, which are
// exactly what silently drifted when the two surfaces each owned a copy.
vi.mock("./backend", () => ({
  mediaControl: vi.fn(() => Promise.resolve()),
  switchApp: vi.fn(() => Promise.resolve(true)),
  closeCurrentApp: vi.fn(() => Promise.resolve(true)),
}));
import * as api from "./backend";

const mediaControl = vi.mocked(api.mediaControl);
const switchApp = vi.mocked(api.switchApp);
const closeCurrentApp = vi.mocked(api.closeCurrentApp);

// `run()` fires IPC and swallows the rejection in a .catch — let those microtasks settle.
const flush = () => new Promise((r) => setTimeout(r, 0));

function card(over: Partial<NowCard> = {}): NowCard {
  return { id: "app-1", kind: "app", name: "Steam", category: "game", media: null, ...over };
}
function info(over: Partial<MediaInfo> = {}): MediaInfo {
  return { status: "Playing", title: "T", artist: "A", player: "mpv", bus: "org.mpris.MediaPlayer2.mpv", apps: ["app-1", "m#1"], ...over };
}
/** what a surface actually renders: the labels, in order */
const labels = (a: NpAction[]) => a.map((x) => x.label);
const pick = (a: NpAction[], label: string) => a.find((x) => x.label === label)!;

// spelled out, not ReturnType<typeof vi.fn> — the bare Mock type drops the signature and the
// callbacks then don't satisfy cardActions' options parameter.
type Opts = Parameters<typeof cardActions>[1];
let onerror: Mock<Opts["onerror"]>;
let ondismiss: Mock<Opts["ondismiss"]>;
let after: Mock<() => void>;
const opts = (over: Partial<Opts> = {}): Opts => ({ inSession: true, onerror, ondismiss, after, ...over });

beforeEach(() => {
  vi.clearAllMocks();
  mediaControl.mockResolvedValue(undefined);
  switchApp.mockResolvedValue("app");
  closeCurrentApp.mockResolvedValue(true);
  onerror = vi.fn<Opts["onerror"]>();
  ondismiss = vi.fn<Opts["ondismiss"]>();
  after = vi.fn<() => void>();
});

describe("cardActions — which controls appear", () => {
  it("gives a launched app switch + close + dismiss, in that order", () => {
    expect(labels(cardActions(card(), opts()))).toEqual(["Switch to app", "Close & return", "Hide card"]);
  });

  it("closes with the ✕, and hides the card with something else", () => {
    for (const kind of ["app", "game"]) {
      const crosses = cardActions(card({ kind }), opts()).filter((x) => x.icon === "cross");
      expect(labels(crosses), kind).toEqual(["Close & return"]);
    }
  });

  it("gives a Steam game's card a Close too, the backend ends those as well", () => {
    expect(labels(cardActions(card({ kind: "game" }), opts()))).toEqual(["Close & return", "Hide card"]);
  });

  it("drops ⇄ outside a gamescope session — a desktop WM manages its own windows", () => {
    const a = cardActions(card(), opts({ inSession: false }));
    expect(labels(a)).toEqual(["Close & return", "Hide card"]);
    expect(a.some((x) => x.icon === "swap")).toBe(false);
  });

  it("puts the transport group first when the card carries MPRIS metadata", () => {
    const a = cardActions(card({ media: info() }), opts());
    expect(labels(a)).toEqual(["Previous", "Play / Pause", "Next", "Switch to app", "Close & return", "Hide card"]);
    expect(a.slice(0, 3).every((x) => x.kind === "media")).toBe(true);
  });

  it("gives the standalone unlaunched-media card transport only — nothing to switch, close or dismiss", () => {
    // kind "media" is the synthetic card for a player omnideck never launched: it owns no
    // launch id, so nothing offers to hide it.
    const a = cardActions(card({ kind: "media", media: info() }), opts());
    expect(labels(a)).toEqual(["Previous", "Play / Pause", "Next"]);
  });

  it("gives a non-app, non-media card (a launched movie/link) only the way to hide it", () => {
    expect(labels(cardActions(card({ kind: "link", media: null }), opts()))).toEqual(["Hide card"]);
  });

  it("flips the play/pause icon on status, and only that icon", () => {
    const playing = pick(cardActions(card({ media: info({ status: "Playing" }) }), opts()), "Play / Pause");
    const paused = pick(cardActions(card({ media: info({ status: "Paused" }) }), opts()), "Play / Pause");
    expect(playing.icon).toBe("pause");
    expect(paused.icon).toBe("play");
    // an unknown/stopped status must read as "not playing", not blank out the control
    expect(pick(cardActions(card({ media: info({ status: "Stopped" }) }), opts()), "Play / Pause").icon).toBe("play");
    expect(paused.label).toBe(playing.label);
  });

  it("labels every action for the pad overlay and screen readers", () => {
    for (const a of cardActions(card({ media: info() }), opts())) {
      expect(a.label).not.toBe("");
      expect(a.title).not.toBe("");
      expect(a.aria).not.toBe("");
    }
  });
});

describe("cardActions — what run() actually calls", () => {
  it("maps the three transport buttons onto their MPRIS actions", () => {
    const a = cardActions(card({ media: info() }), opts());
    pick(a, "Previous").run();
    pick(a, "Play / Pause").run();
    pick(a, "Next").run();
    expect(mediaControl.mock.calls.map((c) => c[0])).toEqual(["previous", "play-pause", "next"]);
    expect(new Set(mediaControl.mock.calls.map((c) => c[1]))).toEqual(new Set(["org.mpris.MediaPlayer2.mpv"]));
  });

  it("passes THIS card's launch id to switchApp — the drift this module exists to prevent", () => {
    pick(cardActions(card({ id: "app-42" }), opts()), "Switch to app").run();
    expect(switchApp).toHaveBeenCalledWith("app-42");
  });

  it("dismisses by the card's id, without closing the app", () => {
    pick(cardActions(card({ id: "app-7" }), opts()), "Hide card").run();
    expect(ondismiss).toHaveBeenCalledWith("app-7");
    expect(closeCurrentApp).not.toHaveBeenCalled();
  });
});

describe("cardActions — the `after` hook (the overlay closes itself with it)", () => {
  it("runs after each terminal action", () => {
    for (const label of ["Switch to app", "Close & return", "Hide card"]) {
      after.mockClear();
      pick(cardActions(card(), opts()), label).run();
      expect(after, label).toHaveBeenCalledTimes(1);
    }
  });

  it("does NOT run on transport — the overlay stays open while you skip tracks", () => {
    const a = cardActions(card({ media: info() }), opts());
    for (const l of ["Previous", "Play / Pause", "Next"]) pick(a, l).run();
    expect(after).not.toHaveBeenCalled();
  });

  it("fires even when the IPC rejects — the overlay must not stick open on a backend error", async () => {
    closeCurrentApp.mockRejectedValueOnce(new Error("nope"));
    pick(cardActions(card(), opts()), "Close & return").run();
    expect(after).toHaveBeenCalledTimes(1);
    await flush();
    expect(onerror).toHaveBeenCalledTimes(1);
  });

  it("says so when there was nothing to close", async () => {
    closeCurrentApp.mockResolvedValueOnce(false);
    pick(cardActions(card(), opts()), "Close & return").run();
    await flush();
    expect(onerror).toHaveBeenCalledWith("Couldn't close app", expect.any(String));
  });

  it("is optional — the card stack omits it and must not throw", () => {
    const a = cardActions(card({ media: info() }), { inSession: true, onerror, ondismiss });
    for (const x of a) expect(() => x.run()).not.toThrow();
    expect(ondismiss).toHaveBeenCalledWith("app-1");
  });
});

describe("cardActions — every failure path reaches onerror with its own context", () => {
  it.each([
    ["Play / Pause", () => mediaControl.mockRejectedValueOnce(new Error("bus down")), "Media control failed"],
    ["Switch to app", () => switchApp.mockRejectedValueOnce(new Error("no window")), "Couldn't switch app"],
    ["Close & return", () => closeCurrentApp.mockRejectedValueOnce(new Error("gone")), "Couldn't close app"],
  ])("%s → %s", async (label, arm, ctx) => {
    arm();
    pick(cardActions(card({ media: info() }), opts()), label).run();
    await flush();
    expect(onerror).toHaveBeenCalledTimes(1);
    expect(onerror.mock.calls[0][0]).toBe(ctx);
    expect(onerror.mock.calls[0][1]).toBeInstanceOf(Error);
  });

  it("stays quiet when the IPC resolves", async () => {
    for (const x of cardActions(card({ media: info() }), opts())) x.run();
    await flush();
    expect(onerror).not.toHaveBeenCalled();
  });
});

describe("nowPlayingCards", () => {
  const music = { id: "m#1", kind: "app", name: "Spotify", category: "music" };
  const game = { id: "g#1", kind: "game", name: "Game", category: "games" };

  it("puts the song on the launched media app, not on a second card", () => {
    expect(nowPlayingCards([game, music], [info()]).map((c) => [c.id, c.media?.title])).toEqual([["g#1", undefined], ["m#1", "T"]]);
  });
  it("puts the song on its own app only, and a stranger's song on none", () => {
    const film = { id: "f#1", kind: "app", name: "Film", category: "video" };
    const songs = (media: MediaInfo) => nowPlayingCards([film, music], [media]).map((c) => [c.id, c.media?.title]);
    expect(songs(info())).toEqual([["f#1", undefined], ["m#1", "T"]]);
    expect(songs(info({ apps: [] }))).toEqual([["f#1", undefined], ["m#1", undefined], ["media", "T"]]);
  });
  it("shows a player we did not launch only while it plays", () => {
    expect(nowPlayingCards([game], [info()]).map((c) => c.id)).toEqual(["g#1", "media"]);
    expect(nowPlayingCards([game], [info({ status: "Paused" })]).map((c) => c.id)).toEqual(["g#1"]);
  });
  it("gives every open music app its own song and Play, whichever of them plays", () => {
    const radio = { ...music, id: "r#1", name: "Radio" };
    const [mine, other] = [info(), info({ status: "Paused", title: "Other", bus: "radio", apps: ["r#1"] })];
    const cards = nowPlayingCards([radio, music], [mine, other]);
    expect(cards.map((c) => [c.id, c.media?.title, c.media?.status])).toEqual([["r#1", "Other", "Paused"], ["m#1", "T", "Playing"]]);
    pick(cardActions(cards[0], opts()), "Play / Pause").run();
    expect(mediaControl).toHaveBeenCalledWith("play-pause", "radio");
    expect(overlayCard(cards, [mine, other], null)?.id).toBe("m#1");
  });
  it("keeps the card of a music app when three apps were opened after it, also once it is paused", () => {
    const four = [...["g#3", "g#2", "g#1"].map((id) => ({ ...game, id })), music];
    const playing = nowPlayingCards(four, [info()]);
    expect(playing.map((c) => [c.id, c.media?.title])).toEqual([["g#3", undefined], ["g#2", undefined], ["m#1", "T"]]);
    const opened = overlayCard(playing, [info()], null)!;
    expect(opened.id).toBe("m#1");
    const paused = [info({ status: "Paused" })];
    expect(overlayCard(nowPlayingCards(four, paused), paused, opened)?.media?.status).toBe("Paused");
  });
  it("keeps the music apps among the three cards when more is open", () => {
    const radio = { ...music, id: "r#1", name: "Radio" };
    const games = ["g#3", "g#2", "g#1"].map((id) => ({ ...game, id }));
    let list = [radio, music];
    for (const g of [...games].reverse()) list = launched(g, list);
    expect(list.map((e) => e.id)).toEqual(["g#3", "g#2", "g#1", "r#1", "m#1"]);
    expect(launched({ ...game, id: "g#4" }, list).map((e) => e.id)).toEqual(["g#4", "g#3", "g#2", "r#1", "m#1"]);
    const paused = info({ status: "Paused", bus: "radio", apps: ["r#1"] });
    const ids = (players: MediaInfo[]) => nowPlayingCards(list, players).map((c) => c.id);
    expect(ids([info(), paused])).toEqual(["g#3", "r#1", "m#1"]);
    expect(ids([])).toEqual(["g#3", "g#2", "g#1"]); // no song: nothing to go back to
  });
  it("keeps the card of music that plays when three apps were opened after it", () => {
    const three = ["g#3", "g#2", "g#1"].map((id) => ({ ...game, id }));
    const cards = nowPlayingCards(three, [info()]);
    expect(cards.map((c) => c.id)).toEqual(["g#3", "g#2", "media"]);
    expect(overlayCard(cards, [info()], null)?.id).toBe("media");
    expect(nowPlayingCards(three, [])).toHaveLength(3);
  });
});

describe("overlayCard — what the pad overlay controls", () => {
  const app = card({ category: "music" });

  it("opens on the first card, or on a paused player that has none", () => {
    expect(overlayCard([app], [info()], null)).toEqual(app);
    expect(overlayCard([], [info({ status: "Paused" })], null)?.media?.status).toBe("Paused");
    expect(overlayCard([], [], null)).toBeNull();
  });
  it("keeps the same actions when the music stops or its player disappears", () => {
    const opened = { ...app, media: info() };
    const now = overlayCard([app], [], opened)!;
    expect(now.media).toMatchObject({ status: "Stopped", title: "T" });
    expect(labels(cardActions(now, opts()))).toEqual(labels(cardActions(opened, opts())));
    const player = overlayCard([], [info()], null)!;
    expect(labels(cardActions(overlayCard([], [], player)!, opts()))).toEqual(["Previous", "Play / Pause", "Next"]);
  });
  it("opens on the card whose music plays, also when a game card comes first (FE-6)", () => {
    const game = card({ id: "game", category: "games" });
    const cards = nowPlayingCards([game], [info()]);
    expect(cards.map((c) => c.id)).toEqual(["game", "media"]);
    expect(overlayCard(cards, [info()], null)?.id).toBe("media");
    expect(overlayCard([game], [info({ status: "Paused" })], null)?.id).toBe("game");
  });
  it("keeps to its player when another one plays after the pause", () => {
    const other = info({ title: "Other", bus: "other", apps: [] });
    const mine = { ...app, media: info({ status: "Paused" }) };
    expect(overlayCard(nowPlayingCards([app], [other]), [other], mine)?.media).toMatchObject({ title: "T", bus: info().bus });
    const player = overlayCard([], [info({ apps: [] })], null)!;
    expect(overlayCard([], [other], player)?.media).toMatchObject({ title: "T", bus: info().bus });
  });
  it("stays on its own card when another one comes first", () => {
    expect(overlayCard([card({ id: "new" }), app], [], app)?.id).toBe(app.id);
  });
  it("is null once the app has exited, even with other cards open", () => {
    expect(overlayCard([card({ id: "other" })], [info()], app)).toBeNull();
  });
});

describe("stillOpen", () => {
  it("gives every open app its card back, and nothing for what no tile started", () => {
    const live = [{ group: 9, name: "Spotify", id: "spotify-web#4" }, { group: 8, name: "Hades", id: "steam:1145360#2" }, { group: 7, name: "A film", id: "media-abc#1" }, { group: 6, name: "Steam game", id: null }];
    expect(stillOpen(live, (id) => (id === "spotify-web" ? { category: "music" } : undefined))).toEqual([
      { id: "spotify-web#4", kind: "app", name: "Spotify", category: "music" },
      { id: "steam:1145360#2", kind: "game", name: "Hades", category: "games" },
      { id: "media-abc#1", kind: "app", name: "A film", category: "video" },
    ]);
  });
});
