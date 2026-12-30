// Which keydowns are the auto-repeat of a held key.
//
// `KeyboardEvent.repeat` is not enough here. Enter opens an app, the app takes the focus, and the
// release of the key goes to the app. WebKitGTK still counts the key as down, so the next real
// press on Home arrives with `repeat` set, and holding Enter must not launch twice, so it was
// dropped: after every app, the first Enter on Home did nothing.

type Key = Pick<KeyboardEvent, "code" | "repeat">;

export class HeldKeys {
  private down = new Set<string>();

  /** Note a keydown. True if it only repeats a key that went down here and was not released. */
  press(e: Key): boolean {
    const repeat = e.repeat && this.down.has(e.code);
    this.down.add(e.code);
    return repeat;
  }
  release(e: Pick<Key, "code">) { this.down.delete(e.code); }
  /** The window lost the focus: releases from now on go elsewhere. */
  clear() { this.down.clear(); }
}

/** How long a repeat may wait for the page before it no longer counts (ms). */
export const REPEAT_WAIT_MS = 150;

/**
 * Whether a keydown waited longer than that to be handled. The system repeats a held key about
 * 25 times a second whether the page keeps up or not. When one move takes longer than that (a big
 * library painted in software at 4K), the repeats pile up and each one becomes a move later: a
 * two-second hold went on moving for nine seconds after the key was let go. A repeat that waited is
 * dropped, so the cursor moves as fast as the screen can follow and stops at the release. A real
 * press is never dropped. `timeStamp` is when the system saw the key, on the `performance.now()` clock.
 */
export function waited(e: Pick<KeyboardEvent, "timeStamp">, now = performance.now()): boolean {
  return now - e.timeStamp > REPEAT_WAIT_MS;
}
