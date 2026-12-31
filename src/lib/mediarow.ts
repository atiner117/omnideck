// Pure row-labeling logic for the media modal (extracted from MediaNav.row() so the
// sub-label rules are unit-testable — same pattern as nav.ts/osk.ts/layouts.ts).
//
// The resume rules live HERE, once:
//   - browse rows (a series/season/folder) have no position of their own to resume from,
//     so they get neither a seek target nor a remaining-time label — Jellyfin does
//     populate aggregate UserData on containers, and a "min left" label on a 📁 row
//     would promise something activate() deliberately refuses to do (it drills in);
//   - on a resumable row, what's LEFT is the useful number — and that includes
//     episodes, which carry a series name AND are the dominant Continue Watching
//     content ("43% · Some Show · 18 min left");
//   - both runtime_mins and position_secs are independently floored upstream, so a
//     nearly-finished item can compute 0 minutes left while a real position remains —
//     render "<1 min left" rather than falling back to the total runtime, which would
//     make the row look untouched on the one row that's about to resume into credits.
import type { MediaItem } from "./bindings/MediaItem";

/** Item kinds that drill down instead of playing — the FALLBACK classifier, used only when
 *  the server didn't send IsFolder. Module-level, no per-row array allocation.
 *
 *  This list being an *allowlist* is why `isBrowse` exists: anything not named here fell
 *  through as playable, so an unlisted container kind became mark-watchable. Widened beyond
 *  the original five to the container kinds Jellyfin can actually return, but the name list
 *  can never be complete — `is_folder` is the real gate. */
export const BROWSE_KINDS = new Set([
  "Series", "Season", "Folder", "BoxSet", "CollectionFolder",
  "AggregateFolder", "UserView", "Playlist", "PlaylistsFolder", "ManualPlaylistsFolder",
  "MusicAlbum", "MusicArtist", "PhotoAlbum", "ChannelFolderItem",
]);

/** Does activating this row drill down (true) or play it (false)?
 *
 *  Prefer the server's own container flag; the name list is only a fallback for a response
 *  that omitted it. Getting this wrong in the "playable" direction is the costly one — it
 *  hands a folder id to mpv AND opens the row to mark-watched, which on a container clears
 *  every child's resume point with no undo (see MediaNav.toggleWatched). */
export function isBrowse(i: MediaItem): boolean {
  return i.is_folder ?? BROWSE_KINDS.has(i.kind);
}

/** The row's resume point in seconds, or undefined when activating should play from the
 *  top (browse rows never resume). ts-rs types u64 as bigint, so arithmetic needs Number. */
export function rowStartSecs(i: MediaItem, browse: boolean): number | undefined {
  return !browse && i.position_secs != null ? Number(i.position_secs) : undefined;
}

/** "S2 E5", or nothing when the server gives no episode number. */
export function episodeLabel(i: MediaItem): string {
  if (i.episode == null) return "";
  return i.season == null ? `E${i.episode}` : `S${i.season} E${i.episode}`;
}

/** The show of an episode, with its number: "Some Show · S2 E5". Empty for anything else. */
export function showLabel(i: MediaItem): string {
  return i.series ? [i.series, episodeLabel(i)].filter(Boolean).join(" · ") : "";
}

/** The sub-label under the row name: watched %, series, and remaining/total runtime. */
export function rowSub(i: MediaItem, browse: boolean): string {
  const pct = i.played_pct ? `${Math.round(i.played_pct)}% · ` : "";
  const runtime = i.runtime_mins != null ? Number(i.runtime_mins) : undefined;
  const startSecs = rowStartSecs(i, browse);
  if (startSecs !== undefined && runtime !== undefined) {
    const left = runtime - Math.floor(startSecs / 60);
    const leftLabel = left > 0 ? `${left} min left` : "<1 min left";
    return i.series ? `${pct}${showLabel(i)} · ${leftLabel}` : `${pct}${leftLabel}`;
  }
  const mins = runtime ? `${runtime} min` : i.kind.toLowerCase();
  return i.series ? `${pct}${showLabel(i)}` : `${pct}${mins}`;
}

/** The sub-label with all watch-progress decoration stripped — what a row should read
 *  after a mark-watched/unwatched toggle succeeds: Jellyfin clears the item's resume
 *  point and progress server-side when the flag changes, so the "%" prefix and
 *  "N min left" are stale the moment the server confirms. */
export function rowSubPlain(i: MediaItem): string {
  const runtime = i.runtime_mins != null ? Number(i.runtime_mins) : undefined;
  const mins = runtime ? `${runtime} min` : i.kind.toLowerCase();
  // Truthiness, not ??, to match rowSub: a SeriesName of "" must fall through to the
  // runtime, not blank the whole sub-line.
  return showLabel(i) || mins;
}
