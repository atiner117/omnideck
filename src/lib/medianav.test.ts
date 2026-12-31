// MediaNav state logic against a backend whose replies the test releases by hand, so the
// slow-server orders that broke it on the couch can be replayed exactly.
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { MediaItem, MediaSections } from "./backend";

type Pending<T> = { resolve: (v: T) => void; reject: (e: unknown) => void };
const calls: { cmd: string; arg?: string; p: Pending<unknown> }[] = [];
function deferred(cmd: string, arg?: string) {
  return new Promise((resolve, reject) => calls.push({ cmd, arg, p: { resolve, reject } }));
}
vi.mock("./backend", () => ({
  mediaSections: () => deferred("sections"),
  mediaBrowse: (parent: string) => deferred("browse", parent),
  mediaSetPlayed: (id: string) => deferred("played", id),
}));
const { MediaNav } = await import("./medianav.svelte");

const item = (id: string, over: Partial<MediaItem> = {}): MediaItem => ({
  id, name: id, kind: "Movie", overview: null, played_pct: null, runtime_mins: 100n,
  series: null, position_secs: null, played: false, is_folder: false, season: null, episode: null, ...over,
});
const folder = (id: string) => item(id, { kind: "Series", is_folder: true });
const ROOT: MediaSections = {
  server_name: "srv", resume: [item("m5", { position_secs: 1200n, played_pct: 20 })], next_up: [], latest: [],
  libraries: [{ id: "movies", name: "Movies", kind: "movies" }, { id: "tv", name: "TV", kind: "tvshows" }],
};
const shows = Array.from({ length: 200 }, (_, n) => folder(`s${n}`));
/** Settle the oldest pending call to `cmd` (optionally for `arg`). */
async function answer(cmd: string, value: unknown, arg?: string) {
  const i = calls.findIndex((c) => c.cmd === cmd && (arg === undefined || c.arg === arg));
  if (i < 0) throw new Error(`no pending ${cmd} ${arg ?? ""}`);
  calls.splice(i, 1)[0].p.resolve(value);
  await new Promise((r) => setTimeout(r, 0));
}
const nav = () => new MediaNav({ onerror: vi.fn(), onplay: vi.fn(), holdstop: vi.fn() });
async function openTv(m: InstanceType<typeof MediaNav>) {
  void m.openLibrary(); await answer("sections", ROOT);
  m.focus = 2; void m.activate(); await answer("browse", shows, "tv");
}

beforeEach(() => { calls.length = 0; });

describe("The root", () => {
  it("lists the next episodes after what was started, and nothing twice", async () => {
    const m = nav();
    void m.openLibrary();
    const next = item("e2", { kind: "Episode", series: "Show", season: 1, episode: 2 });
    await answer("sections", { ...ROOT, next_up: [next, item("m5")], latest: [item("e2"), item("m9")] });
    expect(m.view?.rows.map((r) => `${r.group}:${r.id}`)).toEqual(
      ["Continue watching:m5", "Next episodes:e2", "Latest:m9", "Libraries:movies", "Libraries:tv"]);
    expect(m.view?.rows[1].sub).toBe("Show · S1 E2");
  });
});

describe("Back keeps your place (FE-8)", () => {
  it("returns to the row you opened, at every level", async () => {
    const m = nav(); await openTv(m);
    m.move(79); expect(m.view.rows[m.focus].id).toBe("s79");
    void m.activate(); await answer("browse", [folder("season1")], "s79");
    void m.activate(); await answer("browse", [item("e1"), item("e2")], "season1");
    expect(m.view.title).toBe("season1");
    m.back(); expect(m.view.title).toBe("s79"); expect(m.focus).toBe(0);
    m.back(); expect(m.view.title).toBe("TV"); expect(m.view.rows[m.focus].id).toBe("s79");
    m.back(); expect(m.view.title).toBe("srv"); expect(m.focus).toBe(2);
  });
  it("returns to the row that was pressed, even if the cursor moved while it loaded", async () => {
    const m = nav(); await openTv(m);
    m.move(5); void m.activate();            // s5 is slow…
    m.move(-2);                              // …and the cursor wanders meanwhile
    await answer("browse", [folder("season1")], "s5");
    m.back(); expect(m.view.rows[m.focus].id).toBe("s5");
  });
});

describe("late answers are dropped (FE-9, XF-5)", () => {
  it("a folder answering after Back does not pull you into it", async () => {
    const m = nav(); await openTv(m);
    m.move(3); void m.activate();           // s3 is slow
    m.back();                                // the user gives up
    expect(m.view.title).toBe("srv"); expect(m.loading).toBe(false);
    await answer("browse", [folder("season1")], "s3");
    expect(m.view.title).toBe("srv"); expect(m.stack.length).toBe(1);
  });
  it("an old folder answer does not replace a library opened again", async () => {
    const m = nav();
    void m.openLibrary(); await answer("sections", ROOT);
    m.focus = 1; void m.activate();          // Movies is slow
    m.open = false; void m.openLibrary(); await answer("sections", ROOT);
    await answer("browse", [item("m1")], "movies");
    expect(m.open).toBe(true); expect(m.view.title).toBe("srv"); expect(m.stack.length).toBe(1);
  });
  it("an old root failure does not close the library opened after it", async () => {
    const m = nav();
    void m.openLibrary(); m.open = false; void m.openLibrary();
    calls.shift()!.p.reject("media server: timed out"); await new Promise((r) => setTimeout(r, 0));
    expect(m.open).toBe(true); expect(m.loading).toBe(true);
    await answer("sections", ROOT);
    expect(m.view.title).toBe("srv"); expect(m.loading).toBe(false);
  });
});

describe("a read older than a watched mark (XF-6)", () => {
  it("keeps the mark and drops the old resume point", async () => {
    const m = nav();
    void m.openLibrary(); await answer("sections", ROOT);
    expect(m.view.rows[0].startSecs).toBe(1200);
    void m.toggleWatched();                  // mark m5 watched…
    m.focus = 1; void m.activate();          // …and open Movies before the server answers
    await answer("played", undefined, "m5"); // the mark lands
    await answer("browse", [item("m5", { position_secs: 1200n })], "movies"); // the old snapshot
    const row = m.view.rows.find((r) => r.id === "m5")!;
    expect(row.played).toBe(true); expect(row.startSecs).toBeUndefined();
  });
  it("trusts a read that started after the mark landed", async () => {
    const m = nav();
    void m.openLibrary(); await answer("sections", ROOT);
    void m.toggleWatched(); await answer("played", undefined, "m5");
    m.focus = 1; void m.activate();
    await answer("browse", [item("m5", { played: false, position_secs: 60n })], "movies"); // re-watched since
    const row = m.view.rows.find((r) => r.id === "m5")!;
    expect(row.played).toBe(false); expect(row.startSecs).toBe(60);
  });
});
