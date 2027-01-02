<!-- Controller task overview: Home is always first; app cards preserve the backend's MRU order.
     The page owns keyboard/gamepad routing and all IPC. -->
<script lang="ts">
  import { dialogFocus } from "./dialog";
  import { cardKey, type LiveApp } from "./backend";
  import { pad } from "./pad.svelte";
  import { pointerMoved, pointerRests } from "./pointer";

  let {
    apps,
    focus,
    onClose,
    iconFor,
    onfocus,
    onselect,
    onkill,
    onclose,
  }: {
    apps: LiveApp[];
    focus: number;
    /** the selected card's Close is selected, not the card itself */
    onClose: boolean;
    iconFor: (a: LiveApp) => string;
    onfocus: (i: number, onClose?: boolean) => void;
    onselect: (i: number) => void;
    onkill: (i: number) => void;
    onclose: () => void;
  } = $props();

  pointerRests();

  // Focus the highlighted action for keyboard/a11y, even after the last app disappears.
  $effect(() => {
    const i = focus;
    const action = onClose ? "data-deck-close" : "data-deck";
    const count = apps.length;
    queueMicrotask(() => {
      if (i > count) return;
      (document.querySelector(`[${action}="${i}"]`) as HTMLElement | null)?.focus();
      const card = document.querySelector(`[data-deck="${i}"]`) as HTMLElement | null;
      card?.scrollIntoView({ block: "nearest", inline: "nearest" });
    });
  });
</script>

<div class="deck-scrim" role="button" tabindex="-1" aria-label="Dismiss task overview"
     onclick={onclose} onkeydown={(e) => { if (e.key === "Escape") onclose(); }}></div>
<!-- ARIA in HTML allows role=dialog on <section>; kept a section so `section.deck` selectors stay. -->
<!-- svelte-ignore a11y_no_noninteractive_element_to_interactive_role -->
<section class="deck" role="dialog" aria-modal="true" aria-label="Task overview" use:dialogFocus>
  <h2>Recent apps</h2>
  <div class="deck-row">
    <div class="deck-card" class:sel={focus === 0}>
      <button class="deck-open" data-deck={0} aria-label="Go Home" aria-current={focus === 0 ? "true" : undefined}
        onclick={() => onselect(0)} onmousemove={(e) => pointerMoved(e) && onfocus(0)}>
        <span class="deck-icon" aria-hidden="true">⌂</span>
        <span class="deck-name">Home</span>
      </button>
    </div>
    {#each apps as a, i (cardKey(a))}
      <div class="deck-card" class:sel={i + 1 === focus && !onClose} class:closing={i + 1 === focus && onClose}>
        <button class="deck-open" data-deck={i + 1} aria-label="Open {a.name}" aria-current={i + 1 === focus ? "true" : undefined}
          onclick={() => onselect(i + 1)} onmousemove={(e) => pointerMoved(e) && onfocus(i + 1)}
          onfocus={() => { if (onClose && i + 1 === focus) onfocus(i + 1); }}>
          <span class="deck-icon" aria-hidden="true">{iconFor(a)}</span>
          <span class="deck-name">{a.name}</span>
        </button>
        <!-- Names its app: "Close" alone read as closing this menu. No ✕ on it: on a PlayStation
             pad that is the button that opens the card. -->
        <button class="deck-x" class:sel={onClose && i + 1 === focus} title="Close {a.name}" aria-label="Close {a.name}" data-deck-close={i + 1}
          onfocus={() => onfocus(i + 1, true)} onmousemove={(e) => pointerMoved(e) && onfocus(i + 1, true)}
          onclick={(e) => { e.stopPropagation(); onkill(i + 1); }}><span>Close {a.name}</span></button>
      </div>
    {/each}
  </div>
  {#if apps.length === 0}
    <p class="deck-empty">No running apps. Choose Home or press {pad.hints.east} to go back.</p>
  {/if}
  {#if onClose && apps[focus - 1]}
    <p class="deck-hint">{pad.hints.south} / Enter close {apps[focus - 1].name} · ↑ back to its card · {pad.hints.east} / Esc back</p>
  {:else}
  <p class="deck-hint">← → choose · {pad.hints.south} / Enter open · ↓ then {pad.hints.south}, {pad.hints.select} / Delete close app · {pad.hints.east} / Esc back</p>
  {/if}
</section>

<style>
  /* Dark enough that List rows or an open dialog behind do not show through the hint line. */
  .deck-scrim { position: fixed; inset: 0; z-index: 40; background: rgba(3,5,11,0.93); border: 0; }
  /* --u is one 1080p pixel, so the overview grows with the screen (it stopped at 1080p sizes, a
     15 px Close label on a 4K TV); never below today's size on a smaller window. */
  .deck { --u: calc(max(1px, min(100vh / 1080, 100vw / 1920)) * var(--scale)); position: fixed; inset: 0; z-index: 41; display: flex; flex-direction: column;
    align-items: center; justify-content: center; gap: 22px; pointer-events: none; color: #e7ecf6; }
  h2 { margin: 0; font-size: calc(25 * var(--u)); font-weight: 650; }
  .deck-row { display: flex; gap: calc(24 * var(--u)); padding: calc(22 * var(--u)) 6vw; scroll-padding: 0 6vw; max-width: 100%; box-sizing: border-box; overflow-x: auto; /* FE-18: 100vw + padding ran off screen */
    align-items: stretch; pointer-events: auto; scrollbar-width: thin; }
  /* One frame around an app and its Close, so the two read as one thing. */
  .deck-card { display: flex; flex-direction: column; flex: 0 0 auto; width: calc(280 * var(--u)); box-sizing: border-box;
    border-radius: 18px; border: 2px solid rgba(255,255,255,0.25); overflow: hidden;
    background: linear-gradient(160deg, #141a26, #0c1119);
    transition: transform .16s cubic-bezier(.2,.7,.2,1), border-color .16s, box-shadow .16s; }
  .deck-card.sel, .deck-card.closing { --lit: var(--accent); transform: translateY(-8px) scale(1.03); border-color: var(--lit);
    box-shadow: 0 12px 36px color-mix(in srgb, var(--lit) 40%, transparent); outline: 2px solid var(--lit); outline-offset: 3px; }
  .deck-card.closing { --lit: #e0503f; }
  .deck-open { flex: 1; display: flex; flex-direction: column; align-items: center; justify-content: center;
    gap: 14px; width: 100%; min-height: calc(150 * var(--u)); padding: 0; border: 0; background: none; color: #e7ecf6; cursor: pointer; }
  .deck-icon { font-size: calc(46 * var(--u)); line-height: 1; }
  .deck-name { font-size: calc(17 * var(--u)); font-weight: 600; max-width: 90%;
    overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  /* The bottom of its card, where Down goes, and as wide: a corner button was easy to miss with a
     pointer, and a click next to it on the backdrop goes back to the app. */
  .deck-x { width: 100%; min-height: 2.9em; padding: 0 .8em; border: 0; border-top: 2px solid rgba(255,255,255,0.16);
    background: rgba(255,255,255,0.05); color: #c2cbdb; cursor: pointer; font-size: calc(15 * var(--u)); font-weight: 600; }
  .deck-x span { display: block; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .deck-x.sel { background: #b3271a; border-top-color: #e0503f; color: #fff; }
  /* Tab can be on another card than the lit one; the frame clips an outline outside the button. */
  .deck-open:focus-visible, .deck-x:focus-visible { outline: 3px solid var(--accent); outline-offset: -6px; border-radius: 14px; }
  .deck-card.sel .deck-open:focus-visible, .deck-x.sel:focus-visible { outline: none; border-radius: 0; }
  .deck-empty, .deck-hint { margin: 0; pointer-events: none; color: #c2cbdb; text-align: center;
    font-size: calc(14 * var(--u)); letter-spacing: .02em; }
  .deck-hint { padding: 0 5vw; }
  @media (prefers-reduced-motion: reduce) {
    .deck-card { transition: none !important; }
  }
</style>
