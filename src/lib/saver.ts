// The one link between the screensaver overlay (layout-mounted) and the page's pad handler.
// Both need every pad event, and Tauri does not promise an order between two listeners: if the
// overlay woke first, the page would see "not blanked" and act on a press meant only to wake the
// screen. So the page owns the pad listener and asks here before acting.
let wake: () => boolean = () => false;

/** The overlay registers its wake function, which returns whether the UI was covered. */
export function registerPadWake(fn: () => boolean): () => void {
  wake = fn;
  return () => {
    if (wake === fn) wake = () => false;
  };
}

/** Report pad input. True = the screensaver was covering the UI, so this input only woke it. */
export const padWake = (): boolean => wake();
