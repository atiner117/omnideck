// Errors nothing caught, into OmniDeck's log. WebKit keeps them to itself, so what broke the
// page on a TV could not be found out afterwards.
import { pageError } from "./backend";

const MOST = 20; // an error in a loop must not fill the log

export function describe(e: unknown): string {
  if (!(e instanceof Error)) return String(e);
  // WebKit's stack has no message in it, Chromium's starts with it.
  const stack = (e.stack ?? "").replace(`${e.name}: ${e.message}`, "").trim();
  return `${e.name}: ${e.message}\n${stack}`.trim().slice(0, 1500);
}

export function logPageErrors(target: Window = window): void {
  let sent = 0;
  const send = (e: unknown) => { if (sent++ < MOST) pageError(describe(e)).catch(() => {}); };
  target.addEventListener("error", (e) => { if (e.error ?? e.message) send(e.error ?? e.message); });
  target.addEventListener("unhandledrejection", (e) => send(e.reason));
}
