// The Now Playing card's control set — ONE definition consumed by both surfaces that render
// it: the pointer-clickable corner card stack (NowPlaying.svelte) and the pad-navigable
// transport overlay (+page.svelte). The switchApp(c.id) fix once had to land in both files;
// building the list here makes that class of silent drift impossible.
import * as api from "./backend";
import type { MediaInfo } from "./backend";
import type { IconName } from "./icons";
import { pad } from "./pad.svelte";

/** One Now Playing entry: a launch-tracked app/game/media instance, enriched with live
 * MPRIS metadata when it's a media app (or the standalone unlaunched-media card). */
export type NowCard = { id: string; kind: string; name: string; category: string; media: MediaInfo | null };

/** The card for a player OmniDeck didn't launch (a phone via KDE Connect, a desktop player). */
const playerCard = (media: MediaInfo): NowCard => ({ id: "media", kind: "media", name: media.player || "Media", category: "music", media });

/** The corner cards: one per launch entry, a media app's card with its own song (never another
 * app's), plus one for media we didn't launch. That one only while it plays, so a paused player leaves no card lingering. */
export function nowPlayingCards(list: Omit<NowCard, "media">[], media: MediaInfo | null): NowCard[] {
  const out: NowCard[] = [];
  let mediaShown = false;
  for (const e of list) {
    const isMedia = e.category === "music" || e.category === "video";
    const own = isMedia && media?.apps.includes(e.id) ? media : null;
    if (own) mediaShown = true;
    out.push({ ...e, media: own });
  }
  // Three fit. The music that plays is always one of them: with three apps opened after it, its card
  // was the fourth, and neither the card nor L1 could pause it.
  if (media?.status === "Playing" && !mediaShown) return [...out.slice(0, 2), playerCard(media)];
  // An app's own card keeps its place while paused too: it would go on the press that pauses it,
  // and take the open pad controls with it.
  const song = out.findIndex((c) => c.media);
  return song > 2 ? [...out.slice(0, 2), out[song]] : out.slice(0, 3);
}

/** The card the pad overlay controls. Closed (`opened` null): the one it would open on, also a
 * paused player, or the pad could never resume it. Open: always the card it was opened on, and
 * its transport stays when playback stops or another player takes over, so a button never changes
 * under the user's thumb, and pressing it twice pauses and resumes the same music.
 * Null then means that the app has exited. */
export function overlayCard(cards: NowCard[], media: MediaInfo | null, opened: NowCard | null): NowCard | null {
  // Music that plays comes first: with a game launched over it, the game's card is first in the
  // stack, and the pad got only "Hide card" while pause and skip sat on a card it could not
  // reach (FE-6). Up/down in the overlay goes to the other cards.
  if (!opened) return cards.find((c) => c.media?.status === "Playing") ?? cards[0] ?? (media ? playerCard(media) : null);
  const stopped = opened.media && { ...opened.media, status: "Stopped" };
  if (opened.kind === "media") return { ...opened, media: media?.bus === opened.media?.bus ? media : stopped };
  const card = cards.find((c) => c.id === opened.id);
  return card ? { ...card, media: card.media ?? stopped } : null;
}

export type NpAction = {
  /** media = transport group; app = switch/close; dismiss = hide the card (styled apart on it) */
  kind: "media" | "app" | "dismiss";
  icon: IconName;
  /** short name — the overlay's rows and focus hint */
  label: string;
  /** card-stack tooltip (may carry extra hotkey hints) */
  title: string;
  aria: string;
  run: () => void;
};

/** Build `c`'s gated action list. `after` runs after the terminal actions (switch, close,
 * dismiss) — the overlay closes itself with it; the card stack omits it. */
export function cardActions(
  c: NowCard,
  o: {
    /** gamescope session? gates the ⇄ switch (desktop WMs manage their own windows) */
    inSession: boolean;
    onerror: (ctx: string, e: unknown) => void;
    ondismiss: (id: string) => void;
    after?: () => void;
  },
): NpAction[] {
  const after = o.after ?? (() => {});
  // no re-poll needed: the player's PropertiesChanged fires a `media-changed` event
  const ctl = (action: string) => api.mediaControl(action, c.media!.bus).catch((e) => o.onerror("Media control failed", e));
  const a: NpAction[] = [];
  if (c.media) {
    a.push({ kind: "media", icon: "previous", label: "Previous", title: "Previous", aria: "Previous track", run: () => ctl("previous") });
    a.push({
      kind: "media",
      icon: c.media.status === "Playing" ? "pause" : "play",
      label: "Play / Pause",
      title: "Play / Pause",
      aria: "Play or pause",
      run: () => ctl("play-pause"),
    });
    a.push({ kind: "media", icon: "next", label: "Next", title: "Next", aria: "Next track", run: () => ctl("next") });
  }
  // ⇄ only in the gamescope session: on a desktop, unmap would hide the window from the real
  // WM. Passes the card's launch id so only THIS app comes forward (not every hidden one).
  if (c.kind === "app" && o.inSession)
    a.push({
      kind: "app",
      icon: "swap",
      label: "Switch to app",
      title: "Switch to the app",
      aria: "Switch to app",
      run: () => { api.switchApp(c.id).then((result) => {
        if (result !== "app") o.onerror("Couldn't switch app", "The app is no longer available.");
      }).catch((e) => o.onerror("Couldn't switch app", e)); after(); },
    });
  // The ✕ closes. It used to be on "Dismiss card", next to an arrow for this one: a game that was
  // "closed" with it stayed open behind Home, and its tile brought it back. A Steam game's card
  // had only that ✕, though the backend closes those too.
  if (c.kind === "app" || c.kind === "game")
    a.push({
      kind: "app",
      icon: "cross",
      label: "Close & return",
      title: `Close & return: ends every app OmniDeck opened (Ctrl+Alt+End). ${pad.hints.guide} hold closes one of them`,
      aria: "Close app and return",
      run: () => { api.closeCurrentApp().then((reached) => {
        if (!reached) o.onerror("Couldn't close app", "It is not running any more, or OmniDeck did not open it.");
      }).catch((e) => o.onerror("Couldn't close app", e)); after(); },
    });
  if (c.kind !== "media")
    a.push({
      kind: "dismiss",
      icon: "hide",
      label: "Hide card",
      title: "Hide this card (the app stays open)",
      aria: "Hide card",
      run: () => { o.ondismiss(c.id); after(); },
    });
  return a;
}
