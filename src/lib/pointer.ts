// Did the pointer really move? (FE-2)
//
// The list dialogs moved their cursor on `mouseenter`. When the pad scrolls a list under a
// pointer that is resting over it (dialogs open mid-screen, and on the TV the navpad's right
// stick leaves a real pointer wherever it was), the next row slides under the pointer, the
// browser fires mouseenter/mousemove for it, and the cursor jumped back to that row: holding
// Down in Add apps stopped a third of the way down. Hover now follows only a mousemove whose
// position in the window differs from the last one seen (a scroll moves the page, not it).

let last: { x: number; y: number } | null = null;

export function pointerMoved(e: Pick<MouseEvent, "clientX" | "clientY">): boolean {
  const moved = !last || last.x !== e.clientX || last.y !== e.clientY;
  last = { x: e.clientX, y: e.clientY };
  return moved;
}
