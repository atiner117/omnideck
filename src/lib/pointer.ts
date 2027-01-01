// Did the pointer really move? (FE-2)
//
// The dialogs moved their cursor on `mouseenter`. The browser fires that for a pointer that is
// only resting there too: when the pad scrolls the next row under it, when a dialog opens under
// it, and when OmniDeck's window comes in front of an app. So holding Down in Add apps stopped a
// third of the way down, and an overview that opened with the pointer over "Close <game>" had that
// selected: A closed the game. Hover now follows only a mousemove whose position in the window
// differs from the last one seen (a scroll moves the page, not it).

let last: { x: number; y: number } | null = null;

/** A dialog opens: where the pointer is by then is no choice, so its first event only says where. */
export function pointerRests(): void {
  last = null;
}

export function pointerMoved(e: Pick<MouseEvent, "clientX" | "clientY">): boolean {
  const moved = !!last && (last.x !== e.clientX || last.y !== e.clientY);
  last = { x: e.clientX, y: e.clientY };
  return moved;
}
