/**
 * When to ask again for a picture that did not come.
 *
 * "No picture" and "no network" look the same here, and a TV is often up before its Wi-Fi. Asking
 * once per session left such a tile blank until OmniDeck was restarted. Asking on every move would
 * send a request per step for everything that has no picture. So: again after `first` ms, and each
 * time that fails after twice as long, up to an hour.
 */
export class AskAgain {
  private asked = new Map<string, { at: number; wait: number }>();
  /** `first` must be longer than one request can take, or a slow one is sent twice. */
  constructor(private first: number, private now = () => performance.now()) {}

  /** May `id` be asked for now? If so, that counts as asked. */
  take(id: string): boolean {
    const last = this.asked.get(id);
    if (last && this.now() - last.at < last.wait) return false;
    this.asked.set(id, { at: this.now(), wait: last ? Math.min(last.wait * 2, 3_600_000) : this.first });
    return true;
  }
  clear() { this.asked.clear(); }
}
