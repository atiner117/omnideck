// The button names of the pad in use, for every on-screen hint: `{pad.hints.south}`.
import * as api from "./backend";
import type { PadStyle } from "./backend";
import { padHints } from "./padHints";

class Pad {
  style = $state<PadStyle | null>(null);
  readonly hints = $derived(padHints(this.style));
}

export const pad = new Pad();

/** Follow the backend; resolves to the function that stops it. */
export async function followPad(): Promise<() => void> {
  let heard = false;
  const off = await api.onPadStyle((e) => { heard = true; pad.style = e.payload; });
  // The pads are found before the page listens, so ask once too. An event is newer than the answer.
  api.padStyle().then((s) => { if (!heard) pad.style = s; })
    .catch((e) => console.debug("[omnideck] pad style fetch failed", e));
  return off;
}
