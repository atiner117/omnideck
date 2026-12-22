import { expect, it, vi } from "vitest";
import { padWake, registerPadWake } from "./saver";

it("reports whether pad input only woke the screen, and forgets an unmounted overlay", () => {
  expect(padWake()).toBe(false); // no overlay: input always acts
  const first = vi.fn(() => true);
  const offFirst = registerPadWake(first);
  expect(padWake()).toBe(true);
  const offSecond = registerPadWake(() => false);
  offFirst(); // a stale cleanup (HMR) must not drop the newer overlay
  expect(padWake()).toBe(false);
  expect(first).toHaveBeenCalledOnce();
  offSecond();
  expect(padWake()).toBe(false);
});
