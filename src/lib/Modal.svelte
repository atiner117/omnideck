<!-- Shared modal shell: backdrop (click = close), centered dialog with a11y semantics
     (role=dialog, aria-modal, focus moved in on open / restored on close), and the ✕ close
     button. Content comes in as a snippet and renders in the caller's style scope; give the
     dialog's <h2> the id you pass as `labelledby`. The confirm dialog hides the ✕
     (showClose={false}) — its two explicit buttons are the whole point. -->
<script lang="ts">
  import type { Snippet } from "svelte";
  import { dialogFocus } from "./dialog";
  import { pointerRests } from "./pointer";

  let {
    labelledby,
    backdropLabel,
    closeLabel = "Close (Esc)",
    showClose = true,
    onclose,
    children,
  }: {
    labelledby: string;
    backdropLabel: string;
    closeLabel?: string;
    showClose?: boolean;
    onclose: () => void;
    children: Snippet;
  } = $props();

  pointerRests();
</script>

<button class="prefs-backdrop" aria-label={backdropLabel} onclick={onclose}></button>
<div class="prefs" class:sheet={labelledby === "dlg-help" || labelledby === "dlg-info"}
  role="dialog" aria-modal="true" aria-labelledby={labelledby} tabindex="-1" use:dialogFocus>
  {#if showClose}
    <button class="prefs-close" title={closeLabel} aria-label={closeLabel} onclick={onclose}>✕</button>
  {/if}
  {@render children()}
</div>

<style>
  /* One size rule for every dialog (FE-13). Everything below is in em on top of a base that
     follows the screen like the rest of the 10-foot UI: 2.22% of the height (24 px at 1080p,
     48 px at 4K), narrower windows by width, never under 14 px, times the Size setting
     (`--scale` on <main>, 1.6 = Medium). Fixed px used to stop it at 1080p sizes, so at 4K a
     hint was 13 px, 0.6% of the screen. The information sheet already worked this way. */
  .prefs-backdrop { position: fixed; inset: 0; background: rgba(4,6,10,.6); border: 0; padding: 0; cursor: pointer; z-index: 10; }
  .prefs {
    position: fixed; z-index: 11; top: 50%; left: 50%; transform: translate(-50%, -50%);
    /* % not vh/vw: with overscan set, <main> (inset, transformed) is the containing block, so %
       keeps the dialog inside the safe area (FE-18); vh ran past it from 5% overscan up. */
    box-sizing: border-box; width: min(44em, 94%); max-height: 94%; overflow-y: auto;
    font-size: calc(max(14px, min(2.22vh, 1.34vw)) * var(--scale, 1.6) / 1.6); line-height: 1.25;
    background: #121826; border: 1px solid color-mix(in srgb, var(--accent) 40%, transparent); border-radius: 1em;
    padding: 1.2em 1.5em; box-shadow: 0 30px 80px #000c; display: flex; flex-direction: column; gap: .2em;
  }
  /* Help and the information sheet must fit one screen with nothing to scroll (a pad has no way
     to scroll them), so they follow the screen but not the Size setting. */
  .prefs.sheet { font-size: max(14px, min(2.22vh, 1.34vw)); }
  /* Search carries seven rows of on-screen keys: at Large and Huge (and sooner with overscan) they
     took the whole height and not one result was left in view. Its text stops growing where the
     keys, the hint and at least three results still fit the safe area. */
  .prefs:has(:global(.osk)) {
    font-size: min(calc(max(14px, min(2.22vh, 1.34vw)) * var(--scale, 1.6) / 1.6), calc((100vh - 2vh * var(--overscan, 0)) * .024));
  }
  .prefs :global(h2) { margin: 0 1.6em .4em 0; font-size: 1.45em; overflow-wrap: anywhere; }
  /* Shared modal-content vocabulary (same :global-under-.prefs idiom as h2 above): list
     rows, group headers, the search/status line, hints, and the OSK grid. Lives here so
     every dialog — extracted (SearchModal, CatalogModal) or still in the page (power,
     info) — draws from one set of rules instead of per-component copies. The smallest text
     (labels, hints) is .9em: 2% of the screen height at Medium, the couch bar the e2e test holds. */
  .prefs :global(.catlist) { max-height: 60vh; overflow-y: auto; display: flex; flex-direction: column; gap: .1em; margin: .2em 0; }
  .prefs :global(.crow) { display: flex; align-items: center; gap: .6em; padding: .4em .55em; border-radius: .45em; border: 2px solid transparent; cursor: pointer; background: none; color: inherit; font: inherit; width: 100%; text-align: left; }
  .prefs :global(.crow.focused) { background: var(--surface); border-color: var(--accent); }
  .prefs :global(.cicon) { width: 1.6em; height: 1.6em; border-radius: .38em; display: grid; place-items: center; font-size: 1em; flex: 0 0 auto; }
  .prefs :global(.cicon img.appicon) { width: 70%; height: 70%; object-fit: contain; }
  .prefs :global(.cname) { flex: 1; font-size: 1em; font-weight: 600; }
  .prefs :global(.ccat) { color: var(--text-label); font-size: .9em; text-transform: uppercase; letter-spacing: .06em; }
  .prefs :global(.cstate) { color: var(--text-dim); font-weight: 700; font-size: .95em; min-width: 3em; text-align: right; }
  .prefs :global(.cstate.on) { color: #6ee7a8; }
  .prefs :global(.cgroup) { color: var(--text-label); font-size: .9em; text-transform: uppercase; letter-spacing: .12em; font-weight: 700; padding: .6em .5em .2em; }
  .prefs :global(.cgroup:first-child) { padding-top: .1em; }
  .prefs :global(.chead) { display: flex; align-items: center; justify-content: space-between; gap: .6em; padding-right: 2.2em; }
  .prefs :global(.sortbtn) { background: var(--surface); border: 1px solid color-mix(in srgb, var(--accent) 40%, transparent); color: var(--text-soft); border-radius: 999px; padding: .2em .7em; cursor: pointer; font-size: .9em; font-weight: 700; }
  .prefs :global(.csearch) { color: #93a0b6; font-size: .95em; padding: .2em .1em .3em; }
  .prefs :global(.csearch.active) { color: var(--accent); font-weight: 700; }
  .prefs :global(.phint) { color: var(--text-muted); font-size: .9em; margin: .6em 0 0; }
  .prefs :global(.confirm-btns) { display: flex; gap: .7em; flex-wrap: wrap; justify-content: flex-end; margin: .65em 0 0; }
  .prefs :global(.cbtn) { background: var(--surface); border: 1px solid var(--border); color: var(--text-soft); border-radius: .5em; padding: .55em 1em; cursor: pointer; font-size: 1em; font-weight: 700; }
  .prefs :global(.cbtn:hover) { border-color: var(--accent); }
  .prefs :global(.cbtn.danger) { background: var(--accent); color: #04121f; border-color: transparent; }
  /* Controller focus on a button row (info sheet, launcher form): the pad never moves DOM focus. */
  .prefs :global(.cbtn.padfocus) { outline: 2px solid var(--accent); outline-offset: 2px; }
  /* Only the focused button is filled: an always-filled Launch looked like the selected one. */
  .prefs :global(.confirm-btns:has(.padfocus) .cbtn.danger:not(.padfocus)) { background: var(--surface); color: var(--text-soft); border-color: var(--border); }
  .prefs :global(.confirm-btns .cbtn.padfocus) { background: var(--accent); color: #04121f; border-color: transparent; }
  .prefs :global(.osk) { display: grid; grid-template-columns: repeat(6, 1fr); gap: .3em; margin: .4em 0 .2em; transition: opacity .15s; }
  .prefs :global(.osk.dim) { opacity: 0.35; }
  /* This is the one animated surface the page-level reduced-motion rules can't reach
     (component-scoped), and Modal is the shared shell for every dialog. */
  @media (prefers-reduced-motion: reduce) {
    .prefs :global(.osk) { transition: none; }
  }
  .prefs :global(.oskkey) { background: var(--surface-card); border: 2px solid var(--border); color: #dde5f0; border-radius: .35em; padding: .4em 0; font-size: 1.1em; font-weight: 700; cursor: pointer; text-transform: uppercase; }
  .prefs :global(.oskkey.special) { color: var(--accent); background: #11192b; }
  .prefs :global(.oskkey.focused) { border-color: var(--accent); background: var(--surface); color: #fff; box-shadow: 0 0 0 2px color-mix(in srgb, var(--accent) 60%, transparent); }
  .prefs :global(.oskkey:hover) { border-color: var(--accent); }
  /* Same focus policy as the page: rows/keys already show focus via .focused — no default
     ring, accent ring for keyboard users only. */
  .prefs :global(.crow:focus), .prefs :global(.oskkey:focus), .prefs :global(.sortbtn:focus), .prefs :global(.cbtn:focus) { outline: none; }
  .prefs :global(.crow:focus-visible), .prefs :global(.oskkey:focus-visible), .prefs :global(.sortbtn:focus-visible), .prefs :global(.cbtn:focus-visible) { outline: 2px solid var(--accent); outline-offset: 2px; }
  .prefs-close { position: absolute; top: 1em; right: 1em; width: 2em; height: 2em; border-radius: .5em; background: var(--surface); border: 1px solid var(--border); color: var(--text-muted); cursor: pointer; font-size: 1em; line-height: 1; }
  .prefs-close:hover { border-color: var(--accent); color: #fff; }
  /* Same focus policy as the page: no default ring (the accent border/hover shows state for
     pointer users), a clear accent ring for keyboard users only. */
  .prefs-close:focus { outline: none; }
  .prefs-close:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
</style>
