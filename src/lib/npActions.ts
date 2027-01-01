// The Now Playing card's control set — ONE definition consumed by both surfaces that render
// it: the pointer-clickable corner card stack (NowPlaying.svelte) and the pad-navigable
// transport overlay (+page.svelte). The switchApp(c.id) fix once had to land in both files;
// building the list here makes that class of silent drift impossible.
import * as api from "./backend";
import type { LiveApp, MediaInfo } from "./backend";
import type { IconName } from "./icons";
import { pad } from "./pad.svelte";
import { baseId } from "./launchId";

/** One Now Playing entry: a launch-tracked app/game/media instance, enriched with live
 * MPRIS metadata when it's a media app (or the standalone unlaunched-media card). */
export type NowCard = { id: string; kind: string; name: string; category: string; media: MediaInfo | null };

/** The card for a player OmniDeck didn't launch (a phone via KDE Connect, a desktop player). */
const playerCard = (media: MediaInfo): NowCard => ({ id: "media", kind: "media", name: media.player || "Media", category: "music", media });

const isMedia = (e: Omit<NowCard, "media">) => e.category === "music" || e.category === "video";

/** What was launched, with `e` as the newest. Three cards fit, but an older music app stays in the
 * list: its card has the way back to its song (see `nowPlayingCards`). */
export const launched = <T extends Omit<NowCard, "media">>(e: T, list: T[]): T[] =>
  [e, ...list.filter((x) => x.id !== e.id)].filter((x, i) => i < 3 || isMedia(x));

/** The corner cards, `list` newest first and `players` as the backend ranks them: a media app's card
 * has its own song (never another app's), also while another one plays, so Play there changes over.
 * A player we didn't launch has a card only while it plays, so a paused one leaves no card lingering.
 * Three fit: what plays, what was opened last, then the other music apps before the rest. */
export function nowPlayingCards(list: Omit<NowCard, "media">[], players: MediaInfo[]): NowCard[] {
  const all = list.map((e) => ({ ...e, media: (isMedia(e) && players.find((p) => p.apps.includes(e.id))) || null }));
  const playing = players[0]?.status === "Playing" ? players[0] : null;
  const stranger = playing && !all.some((c) => c.media === playing) ? [playerCard(playing)] : [];
  const weight = (c: NowCard) => (playing && c.media === playing ? 3 : c === all[0] ? 2 : c.media ? 1 : 0);
  const kept = [...all].sort((a, b) => weight(b) - weight(a)).slice(0, 3 - stranger.length);
  return [...all.filter((c) => kept.includes(c)), ...stranger];
}

/** The card the pad overlay controls. Closed (`opened` null): the one it would open on, also a
 * paused player, or the pad could never resume it. Open: always the card it was opened on, and
 * its transport stays when playback stops or another player takes over, so a button never changes
 * under the user's thumb, and pressing it twice pauses and resumes the same music.
 * Null then means that the app has exited. */
export function overlayCard(cards: NowCard[], players: MediaInfo[], opened: NowCard | null): NowCard | null {
  // Music that plays comes first: with a game launched over it, the game's card is first in the
  // stack, and the pad got only "Hide card" while pause and skip sat on a card it could not
  // reach (FE-6). Up/down in the overlay goes to the other cards.
  if (!opened) return cards.find((c) => c.media?.status === "Playing") ?? cards[0] ?? (players[0] ? playerCard(players[0]) : null);
  const stopped = opened.media && { ...opened.media, status: "Stopped" };
  if (opened.kind === "media") return { ...opened, media: players.find((p) => p.bus === opened.media?.bus) ?? stopped };
  const card = cards.find((c) => c.id === opened.id);
  return card ? { ...card, media: card.media ?? stopped } : null;
}

/** The cards of what was open already when the page started: it is loaded again when its process has
 * died, and the apps go on meanwhile. `live` as the backend lists it, `tileOf` the user's own tiles. */
export const stillOpen = (live: LiveApp[], tileOf: (id: string) => { category: string } | undefined): Omit<NowCard, "media">[] =>
  live.flatMap(({ id, name }) => {
    if (!id) return []; // nothing that a tile started
    const own = tileOf(baseId(id));
    if (own) return [{ id, kind: "app", name, category: own.category }];
    return baseId(id).startsWith("media-") ? [{ id, kind: "app", name, category: "video" }] : [{ id, kind: "game", name, category: "games" }];
  });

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
