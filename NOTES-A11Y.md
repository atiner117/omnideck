# NOTES-A11Y.md — accessibility

> OmniDeck is controller-first on a TV, so the primary paths are the gamepad and the arrow keys.
> This is a quality bar: a change must not take away what is listed as done. First written
> 2026-06-27; checked against the code on 2026-12-31.

## Done — keep it so
- **Dialogs** are `role="dialog" aria-modal="true"` with a name; the focus moves in when one opens and
  back to its opener when it closes (`Modal.svelte`, `dialog.ts`; the wizard and the overview too).
- **Rows, keys and tiles are real buttons**, so Tab, Enter and Space reach them. Enter on a button that
  Tab reached presses that button, not the dialog's main action (`onKey` in `+page.svelte`).
- **Keyboard focus is visible**: a component that removes the default outline sets an accent ring on
  `:focus-visible`.
- **Icon buttons have an `aria-label`**: the header, Now Playing, the ✕ of a dialog, the overview.
- **Reduced motion**: every component that moves has a `prefers-reduced-motion` rule. Give a new
  animation one too; `e2e/screenshots.spec.ts` checks the waves and the rail.
- **Errors are announced**: the error toast is `role="alert"`.
- **Sizes**: text in dialogs is at least 2 % of the screen height at Size Medium, at 1080p and 4K
  (`e2e/dialogs.spec.ts`).
- Text is always interpolated, never `{@html}`.

## Open
1. **No Tab trap in dialogs** — `medium`. `aria-modal` alone does not make the page behind inert:
   Shift+Tab from a dialog reaches a tile, and Space launches it. A hard trap would fight the catalog,
   which uses Tab for its sort order; `inert` on everything behind the dialog does not.
2. **Small text below 4.5:1** — `low`. `--text-label` (category captions in Search, group headings in
   Add apps) is 3.4 to 4.1:1 on a focused row in the dark themes; in Light the typed query and the
   special on-screen keys are about 2:1.
3. **Controls without a name** — `low`. The on-screen keyboard's space, delete, clear and search keys
   are symbols only, and so are the two colour wheels in Settings.
4. **Arrow keys never move the native focus** — `low`, on purpose: `onKey` prevents their default
   for the launcher's own cursor. Whoever uses a screen reader has to use Tab.
