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
