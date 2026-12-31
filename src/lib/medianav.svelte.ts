// Media-library browse/nav state (Jellyfin → MediaModal), extracted from +page.svelte
// (review #9). The class owns the modal's open/loading/view-stack/focus/poster state and
// the browse drill-down flow; the page keeps what is genuinely page-level — input routing,
// the status toast, the Now-Playing card list, and error reporting — injected as callbacks.
import { tick } from "svelte";
import * as api from "./backend";
import type { MediaItem } from "./backend";
import type { MediaRow } from "./MediaModal.svelte";
import { isBrowse, rowStartSecs, rowSub, rowSubPlain } from "./mediarow";

const clamp = (v: number, lo: number, hi: number) => Math.max(lo, Math.min(hi, v));

/** One level of the browse stack. `focus` is where the cursor was when the user went one
 *  level deeper, so Back puts it there again instead of on row 0. */
type Frame = { title: string; rows: MediaRow[]; focus?: number };

export class MediaNav {
  open = $state(false);
  loading = $state(false);
  stack = $state<Frame[]>([]);
  focus = $state(0);
  posters = $state<Record<string, string>>({});
  readonly view = $derived(this.stack[this.stack.length - 1]);

  constructor(
    private deps: {
      onerror: (ctx: string, e: unknown) => void;
      /**
       * Play is a page concern: it owns the ▶ status toast and the Now-Playing cards.
       * `startSecs` is the row's resume point (undefined = play from the top).
       */
      onplay: (id: string, name: string, startSecs?: number) => void;
      /** Stop any in-progress hold-repeat when the modal opens over the rail. */
      holdstop: () => void;
    },
  ) {}

  /**
   * Request generation. Every navigation (open, drill in, back, close) bumps it, and a reply
   * whose generation is no longer current is dropped: without this, a slow folder answering
   * after Back threw the user into the folder they had just left, and a slow answer from a
   * library they had closed replaced the one they opened next (FE-9, XF-5).
   */
  private gen = 0;

  /**
   * Watch-state changes the server confirmed, with the `seq` they were confirmed at. A read
   * that started before a confirmation may carry the server's older state (XF-6: mark a film
   * watched, open Movies at once, and the list came back unwatched with the old resume
   * point), so rows installed from it get these changes laid over them.
   */
  private seq = 0;
  private confirmed = new Map<string, { played: boolean; seq: number }>();

  /** Lay confirmed watch changes newer than `since` over freshly read rows. */
  private reconcile(rows: MediaRow[], since: number): MediaRow[] {
    for (const r of rows) {
      const c = this.confirmed.get(r.id);
      if (c && c.seq > since && !r.browse) this.applyWatched(r, c.played);
    }
    return rows;
  }

  /** Bring the focused row into view after the list changed (only `move()` used to scroll,
   *  so a restored or reset focus could sit off screen in a list still scrolled elsewhere). */
  private reveal() {
    if (typeof document === "undefined") return;
    void tick().then(() => document.querySelector(`[data-med="${this.focus}"]`)?.scrollIntoView({ block: "nearest" }));
  }

  /** The reason goes into the toast: a refused login and a server that is off need
   *  different things from the person on the couch. */
  private failed(e: unknown) {
    this.deps.onerror(`Media library: ${String(e).replace(/^media server:? /, "")}`, e);
  }

  private row(i: MediaItem, group?: string): MediaRow {
    // The label + resume rules are pure and unit-tested in mediarow.ts — one place
    // decides both what the sub-line says and whether activating seeks.
    const browse = isBrowse(i);
    return {
      id: i.id,
      name: i.name,
      sub: rowSub(i, browse),
      group,
      browse,
      startSecs: rowStartSecs(i, browse),
      played: i.played ?? false,
      subPlain: browse ? undefined : rowSubPlain(i),
    };
  }

  async openLibrary() {
    this.deps.holdstop();
    const g = ++this.gen;
    const since = this.seq;
    this.open = true;
    this.loading = true;
    this.stack = [];
    this.focus = 0;
    try {
      const s = await api.mediaSections();
      if (g !== this.gen) return; // closed (or reopened) while this was on its way
      // An item can be in more than one of these — drop the duplicate (also: a keyed
      // {#each} throws on duplicate keys, which silently blanks the whole list).
      const seen = new Set<string>();
      const once = (items: MediaItem[]) => items.filter((i) => !seen.has(i.id) && !!seen.add(i.id));
      // A film marked watched while this was loading can still be in Continue Watching
      // here; reconcile at least fixes its marker and drops the stale resume point.
      this.stack = [{
        title: s.server_name,
        rows: this.reconcile([
          ...once(s.resume).map((i) => this.row(i, "Continue watching")),
          ...once(s.next_up).map((i) => this.row(i, "Next episodes")),
          ...once(s.latest).map((i) => this.row(i, "Latest")),
          ...s.libraries.map((l) => ({ id: l.id, name: l.name, sub: l.kind, group: "Libraries", browse: true })),
        ], since),
      }];
      this.reveal();
    } catch (e) {
      if (g !== this.gen) return; // an old failure must not close a newer library
      this.failed(e);
      this.open = false;
    }
    this.loading = false;
  }

  async activate() {
    const r = this.view?.rows[this.focus];
    if (!r || this.loading) return;
    if (r.browse) {
      const g = ++this.gen;
      const since = this.seq;
      const from = this.focus; // the row pressed, even if the cursor moves while it loads
      this.loading = true;
      try {
        const items = await api.mediaBrowse(r.id);
        if (g !== this.gen) return; // the user went back or closed meanwhile
        const parent = this.stack[this.stack.length - 1];
        if (parent) parent.focus = from;
        this.stack = [...this.stack, { title: r.name, rows: this.reconcile(items.map((i) => this.row(i)), since) }];
        this.focus = 0;
        this.reveal();
      } catch (e) {
        if (g !== this.gen) return;
        this.failed(e);
      }
      this.loading = false;
    } else {
      this.open = false;
      this.deps.onplay(r.id, r.name, r.startSecs);
    }
  }

  /** Ids with a mark-watched request in flight. A second press on the same row would race
   *  its own optimistic flip against the first reply and could settle on the wrong marker. */
  private marking = new Set<string>();

  /**
   * Toggle the focused row's server-side watched flag (West / `w`).
   *
   * PLAYABLE ROWS ONLY. Jellyfin's PlayedItems happily accepts a series or season, but
   * marking a whole show watched clears every episode's resume point and un-marking gives
   * back only the flag — never the positions. That is not an undo, so it is not something a
   * single un-confirmed button press should be able to do to a 60-episode series.
   *
   * The flip is optimistic: from the couch the ✓ has to move with the button, so it moves
   * first and is put back if the server refuses.
   */
  async toggleWatched() {
    const r = this.view?.rows[this.focus];
    if (!r || r.browse || this.loading || this.marking.has(r.id)) return;
    const next = !r.played;
    this.marking.add(r.id);
    r.played = next;
    try {
      await api.mediaSetPlayed(r.id, next);
      this.syncToggled(r.id, next);
    } catch (e) {
      r.played = !next;
      this.deps.onerror(next ? "Couldn't mark watched" : "Couldn't mark unwatched", e);
    } finally {
      this.marking.delete(r.id);
    }
  }

  /**
   * The server confirmed a watched-flag change, which also cleared the item's resume point
   * (both directions — un-marking never restores a position). Every cached copy of the row
   * is now lying about progress: the same id can sit in several retained stack frames (the
   * root Continue Watching rail AND a drilled-in episode list), and each carries a baked
   * sub-label and seek target. Sync them all, not just the frame the press happened in —
   * otherwise Enter on the root row resumes into a position the server no longer has.
   */
  private syncToggled(id: string, played: boolean) {
    this.confirmed.set(id, { played, seq: ++this.seq });
    for (const frame of this.stack)
      for (const row of frame.rows)
        if (row.id === id && !row.browse) this.applyWatched(row, played);
  }

  private applyWatched(row: MediaRow, played: boolean) {
    row.played = played;
    row.startSecs = undefined;
    if (row.subPlain !== undefined) row.sub = row.subPlain;
  }

  /** Back one level (B / Esc); at the root, close. Abandons any folder still loading. */
  back() {
    if (this.stack.length > 1) {
      this.gen++;
      this.loading = false;
      this.stack = this.stack.slice(0, -1);
      const top = this.stack[this.stack.length - 1];
      this.focus = clamp(top.focus ?? 0, 0, Math.max(0, top.rows.length - 1));
      this.reveal();
    } else this.close();
  }

  /** Close the library from anywhere (B at the root, the ✕ button, the backdrop). */
  close() {
    this.gen++;
    this.loading = false;
    this.open = false;
  }

  move(d: number) {
    const n = this.view?.rows.length ?? 0;
    if (!n) return;
    this.focus = clamp(this.focus + d, 0, n - 1);
    this.reveal();
  }
}
