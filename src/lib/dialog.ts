// a11y: move focus into a dialog when it opens (so screen readers announce it), and restore
// focus to the opener when it closes. No Tab-trap on purpose — nav is controller-first via
// arrow keys, and the catalog binds Tab to its sort toggle; a hard trap would fight both.
// Used by <Modal>, the overview and the first-run wizard (which have shells of their own).
import { tick } from "svelte";

/** The opener of a dialog that has just closed, until the focus is back on it. */
let back: HTMLElement | null = null;

/** The open dialogs, the one on top last. Only that one can be reached: Tab went from Help into the
 * list behind it, and Space pressed a row that nobody saw. */
const open: HTMLElement[] = [];
function onlyTheTop() {
  for (const d of open) {
    d.inert = d !== open.at(-1);
    const backdrop = d.previousElementSibling;
    if (backdrop instanceof HTMLElement && backdrop.matches(".prefs-backdrop, .deck-scrim")) backdrop.inert = d.inert;
  }
}

export function dialogFocus(node: HTMLElement) {
  // A dialog that takes over from another one (Power, then "Restart?") has the same opener.
  const prev = back ?? (document.activeElement as HTMLElement | null);
  back = null;
  open.push(node);
  onlyTheTop();
  node.focus();
  return {
    destroy() {
      open.splice(open.indexOf(node), 1);
      onlyTheTop();
      // The page behind a dialog is inert, and an inert button takes no focus: wait until it no
      // longer is. Not if something else has the focus by then.
      back = prev;
      void tick().then(() => {
        const to = back;
        back = null;
        if (!document.activeElement || document.activeElement === document.body) to?.focus?.();
      });
    },
  };
}
