<!-- Controller task overview: Home is always first; app cards preserve the backend's MRU order.
     The page owns keyboard/gamepad routing and all IPC. -->
<script lang="ts">
  import type { LiveApp } from "./backend";
  import { pad } from "./pad.svelte";

  let {
    apps,
    focus,
    iconFor,
    onfocus,
    onselect,
    onkill,
    onclose,
  }: {
    apps: LiveApp[];
    focus: number;
    iconFor: (a: LiveApp) => string;
    onfocus: (i: number) => void;
    onselect: (i: number) => void;
    onkill: (i: number) => void;
    onclose: () => void;
  } = $props();

  // Focus the highlighted action for keyboard/a11y, even after the last app disappears.
  $effect(() => {
    const i = focus;
    const count = apps.length;
    queueMicrotask(() => {
      if (i > count) return;
      const active = document.activeElement as HTMLElement | null;
      // Tabbing to Close updates the selected card but must not steal keyboard focus back
      // to Open; gamepad navigation still focuses the newly highlighted Open action.
      if (active?.dataset.deckClose !== String(i)) {
        const card = document.querySelector(`[data-deck="${i}"]`) as HTMLElement | null;
        card?.focus();
      }
      const card = document.querySelector(`[data-deck="${i}"]`) as HTMLElement | null;
      card?.scrollIntoView({ block: "nearest", inline: "nearest" });
    });
  });
</script>

<div class="deck-scrim" role="button" tabindex="-1" aria-label="Dismiss task overview"
     onclick={onclose} onkeydown={(e) => { if (e.key === "Escape") onclose(); }}></div>
<!-- ARIA in HTML allows role=dialog on <section>; kept a section so `section.deck` selectors stay. -->
<!-- svelte-ignore a11y_no_noninteractive_element_to_interactive_role -->
<section class="deck" role="dialog" aria-modal="true" aria-label="Task overview">
  <h2>Recent apps</h2>
  <div class="deck-row">
    <div class="deck-card" class:sel={focus === 0}>
      <button class="deck-open" data-deck={0} aria-label="Go Home" aria-current={focus === 0 ? "true" : undefined}
        onclick={() => onselect(0)} onmouseenter={() => onfocus(0)}>
        <span class="deck-icon" aria-hidden="true">⌂</span>
        <span class="deck-name">Home</span>
      </button>
    </div>
    {#each apps as a, i (a.group)}
      <div class="deck-card" class:sel={i + 1 === focus}>
        <button class="deck-open" data-deck={i + 1} aria-label="Open {a.name}" aria-current={i + 1 === focus ? "true" : undefined}
          onclick={() => onselect(i + 1)} onmouseenter={() => onfocus(i + 1)}>
          <span class="deck-icon" aria-hidden="true">{iconFor(a)}</span>
          <span class="deck-name">{a.name}</span>
        </button>
        <button class="deck-x" title="Close {a.name}" aria-label="Close {a.name}" data-deck-close={i + 1}
          onfocus={() => onfocus(i + 1)}
          onclick={(e) => { e.stopPropagation(); onkill(i + 1); }}>✕ <span class="close-label">Close</span></button>
      </div>
    {/each}
  </div>
  {#if apps.length === 0}
    <p class="deck-empty">No running apps. Choose Home or press {pad.hints.east} to go back.</p>
  {/if}
  <p class="deck-hint">← → choose · {pad.hints.south} / Enter open · {pad.hints.select} / Delete close app · {pad.hints.east} / Esc back</p>
</section>

<style>
  /* Dark enough that List rows or an open dialog behind do not show through the hint line. */
  .deck-scrim { position: fixed; inset: 0; z-index: 40; background: rgba(3,5,11,0.93); border: 0; }
  /* --u is one 1080p pixel, so the overview grows with the screen (it stopped at 1080p sizes, a
     15 px Close label on a 4K TV); never below today's size on a smaller window. */
  .deck { --u: calc(max(1px, min(100vh / 1080, 100vw / 1920)) * var(--scale)); position: fixed; inset: 0; z-index: 41; display: flex; flex-direction: column;
    align-items: center; justify-content: center; gap: 22px; pointer-events: none; color: #e7ecf6; }
  h2 { margin: 0; font-size: calc(25 * var(--u)); font-weight: 650; }
  .deck-row { display: flex; gap: 22px; padding: 22px 6vw; max-width: 100%; box-sizing: border-box; overflow-x: auto; /* FE-18: 100vw + padding ran off screen */
    align-items: center; pointer-events: auto; scrollbar-width: thin; }
  .deck-card { position: relative; flex: 0 0 auto; }
  .deck-open { display: flex; flex-direction: column; align-items: center; justify-content: center;
    gap: 14px; width: calc(240 * var(--u)); height: calc(150 * var(--u));
    border-radius: 18px; border: 2px solid rgba(255,255,255,0.25);
    background: linear-gradient(160deg, #141a26, #0c1119); color: #e7ecf6; cursor: pointer;
    transition: transform .16s cubic-bezier(.2,.7,.2,1), border-color .16s, box-shadow .16s; }
  .deck-card.sel .deck-open, .deck-open:focus-visible { transform: translateY(-8px) scale(1.03); border-color: var(--accent);
    box-shadow: 0 12px 36px color-mix(in srgb, var(--accent) 40%, transparent); outline: 2px solid var(--accent); outline-offset: 3px; }
  .deck-icon { font-size: calc(46 * var(--u)); line-height: 1; }
  .deck-name { font-size: calc(17 * var(--u)); font-weight: 600; max-width: 90%;
    overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .deck-x { position: absolute; top: -.6em; right: -.5em; min-width: 3.7em; min-height: 1.85em; padding: 0 .4em;
    border-radius: .95em; border: 2px solid rgba(255,255,255,0.5); background: #141a26;
    color: #fff; cursor: pointer; font-size: calc(15 * var(--u)); font-weight: 600; }
  .deck-x:focus-visible { outline: 3px solid var(--accent); outline-offset: 3px; }
  .deck-empty, .deck-hint { margin: 0; pointer-events: none; color: #c2cbdb; text-align: center;
    font-size: calc(14 * var(--u)); letter-spacing: .02em; }
  .deck-hint { padding: 0 5vw; }
  @media (prefers-reduced-motion: reduce) {
    .deck-open { transition: none !important; }
  }
</style>
