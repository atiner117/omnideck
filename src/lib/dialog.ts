// a11y: move focus into a dialog when it opens (so screen readers announce it), and restore
// focus to the opener when it closes. No Tab-trap on purpose — nav is controller-first via
// arrow keys, and the catalog binds Tab to its sort toggle; a hard trap would fight both.
// Used by <Modal> and the first-run wizard (which has its own full-screen shell).
import { tick } from "svelte";

/** The opener of a dialog that has just closed, until the focus is back on it. */
let back: HTMLElement | null = null;

export function dialogFocus(node: HTMLElement) {
  // A dialog that takes over from another one (Power, then "Restart?") has the same opener.
  const prev = back ?? (document.activeElement as HTMLElement | null);
  back = null;
  node.focus();
  return {
    destroy() {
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
