<script lang="ts">
  // First-run wizard (3 steps: welcome → accent → controls). Purely presentational —
  // stepping/accent changes are driven by the page's unified keyboard+gamepad routing,
  // which must own every open overlay to gate base navigation correctly.
  import { dialogFocus } from "$lib/dialog";
  import { pad } from "$lib/pad.svelte";

  let {
    step,
    tier,
    gamesCount,
    catalogCount,
    accents,
    accent,
  }: {
    step: number;
    tier: string | null;
    gamesCount: number;
    catalogCount: number;
    accents: string[];
    accent: string;
  } = $props();
</script>

<div class="wizard" role="dialog" aria-modal="true" aria-label="OmniDeck setup" tabindex="-1" use:dialogFocus>
  {#if step === 0}
    <div class="wstep">
      <div class="wlogo">OMNIDECK</div><h2>Welcome 👋</h2>
      <p class="wlead">Your living-room launcher for games, streaming, music, and your own media.</p>
      <ul class="wfacts"><li>Mode: <b>{tier ?? "…"}</b></li><li>Games: <b>{gamesCount}</b></li><li>Apps to add: <b>{catalogCount}</b></li></ul>
      <div class="wnav">Press <b>Enter / {pad.hints.south}</b> to continue</div>
    </div>
  {:else if step === 1}
    <div class="wstep">
      <h2>Pick a theme</h2><p class="wlead">Choose an accent — change it anytime in Settings.</p>
      <div class="wswatches">{#each accents as a}<span class="wsw" class:sel={accent === a} style="background:{a}"></span>{/each}</div>
      <div class="wnav"><b>◀ ▶</b> change · <b>Enter / {pad.hints.south}</b> next · <b>Esc / {pad.hints.east}</b> back</div>
    </div>
  {:else}
    <div class="wstep">
      <h2>You're set! 🎮</h2>
      <ul class="wfacts"><li><b>← →</b> category · <b>↑ ↓</b> items</li><li><b>Enter / {pad.hints.south}</b> launch · <b>{pad.hints.west} / F</b> favorite</li><li><b>{pad.hints.north} / A key</b> add apps · <b>{pad.hints.start} / H</b> home · <b>P</b> settings · <b>/ or {pad.hints.select}</b> search · <b>i / {pad.hints.r1}</b> info</li><li><b>? / F1</b> shows this anytime (bottom-right → help)</li></ul>
      <div class="wnav">Press <b>Enter / {pad.hints.south}</b> to start</div>
    </div>
  {/if}
</div>

<style>
  .wizard { position: fixed; inset: 0; z-index: 20; display: grid; place-items: center; background: radial-gradient(1200px 800px at 50% 30%, #1a2236 0%, var(--surface-deep) 70%); }
  .wstep { --u: max(.7px, min(100vh / 1080, 100vw / 1920)); width: min(calc(640 * var(--u)), 90vw); text-align: center; display: flex; flex-direction: column; align-items: center; gap: calc(16 * var(--u)); padding: calc(32 * var(--u)); }
  .wlogo { font-size: calc(48 * var(--u)); font-weight: 800; letter-spacing: 4px; color: var(--accent); }
  .wstep h2 { margin: 0; font-size: calc(44 * var(--u)); }
  .wlead { margin: 0; color: #aab6c9; font-size: calc(22 * var(--u)); max-width: 34em; line-height: 1.5; }
  .wfacts { list-style: none; padding: 0; margin: 6px 0; display: flex; flex-direction: column; gap: calc(8 * var(--u)); color: var(--text-soft); font-size: calc(22 * var(--u)); }
  .wfacts b { color: #fff; }
  .wswatches { display: flex; gap: calc(16 * var(--u)); margin: calc(8 * var(--u)) 0; }
  .wsw { width: calc(56 * var(--u)); height: calc(56 * var(--u)); border-radius: calc(14 * var(--u)); border: 3px solid transparent; box-shadow: 0 6px 20px #0008; }
  .wsw.sel { border-color: #fff; transform: scale(1.12); }
  .wnav { margin-top: calc(14 * var(--u)); color: var(--text-muted); font-size: calc(22 * var(--u)); }
  .wnav b { color: var(--accent); }
  /* The colours above are light-on-dark; the theme shim in themes.css does not reach this
     component, so on Light the values and every key name were white on white. */
  :global(:root[data-theme="light"]) .wizard { background: radial-gradient(1200px 800px at 50% 30%, var(--surface) 0%, var(--surface-deep) 70%); }
  :global(:root[data-theme="light"]) .wlead { color: var(--text-muted); }
  :global(:root[data-theme="light"]) .wfacts b { color: #0c1320; }
  :global(:root[data-theme="light"]) .wsw.sel { border-color: #16202e; }
</style>
