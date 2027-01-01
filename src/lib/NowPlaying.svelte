<script lang="ts">
  // Now Playing card stack (bottom right): one card per launch-tracked entry, enriched
  // with live MPRIS metadata when the entry is a media app, plus a standalone card for
  // media OmniDeck didn't launch. Pure presentation — the control set (and its IPC) comes
  // from $lib/npActions, shared with the page's pad-navigable transport overlay; the
  // launch list itself lives in the page (it's shared with launch/exit tracking).
  import { cardActions, type NowCard } from "$lib/npActions";
  import Icon from "$lib/Icon.svelte";

  let {
    cards,
    inSession,
    inert,
    ondismiss,
    onerror,
  }: {
    cards: NowCard[];
    /** gamescope session? gates the ⇄ switch button (desktop WMs manage their own windows) */
    inSession: boolean;
    /** a dialog is open: Tab went from its last button to the cards behind it, Close among theirs */
    inert: boolean;
    ondismiss: (id: string) => void;
    onerror: (ctx: string, e: unknown) => void;
  } = $props();
</script>

{#if cards.length}
  <div class="nowstack" {inert}>
    {#each cards as c (c.id)}
      {@const actions = cardActions(c, { inSession, onerror, ondismiss })}
      <div class="nowplaying">
        {#if c.media && c.media.status === "Playing"}<span class="np-eq"><i></i><i></i><i></i></span>
        {:else if c.media}<span class="np-icon"><Icon name="pause" /></span>
        {:else}<span class="np-spinner"></span>{/if}
        <span class="np-label">
          {c.media ? (c.media.status === "Playing" ? "Now playing" : "Paused") : c.kind === "game" ? "Game running" : "Running"}<br />
          {#if c.media && c.media.title}<b>{c.media.title}</b>{#if c.media.artist}<span class="np-sub">{` — ${c.media.artist}`}</span>{/if}
          {:else}<b>{c.name}</b>{/if}
        </span>
        {#if c.media}
          <span class="np-controls">
            {#each actions.filter((a) => a.kind === "media") as act (act.aria)}
              <button class="np-c" title={act.title} aria-label={act.aria} onclick={act.run}><Icon name={act.icon} /></button>
            {/each}
          </span>
        {/if}
        {#each actions.filter((a) => a.kind === "app") as act (act.aria)}
          <button class="np-c" title={act.title} aria-label={act.aria} onclick={act.run}><Icon name={act.icon} /></button>
        {/each}
        {#each actions.filter((a) => a.kind === "dismiss") as act (act.aria)}
          <button class="np-x" title={act.title} aria-label={act.aria} onclick={act.run}><Icon name={act.icon} /></button>
        {/each}
      </div>
    {/each}
  </div>
{/if}

<style>
  .nowstack { position: fixed; z-index: 9; right: 4vw; bottom: 10vh; display: flex; flex-direction: column; gap: .5em; align-items: flex-end; font-size: max(15px, min(2.1vh, 1.2vw)); }
  .nowplaying { display: flex; align-items: center; gap: .75em; background: color-mix(in srgb, var(--surface-card) 94%, transparent); border: 1px solid color-mix(in srgb, var(--accent) 55%, transparent); border-radius: .8em; padding: .65em .9em; box-shadow: 0 .8em 2em #0007; max-width: 43vw; }
  .np-spinner { width: 1em; height: 1em; border-radius: 50%; border: .14em solid var(--border); border-top-color: var(--accent); animation: np-spin 0.9s linear infinite; flex: 0 0 auto; }
  @keyframes np-spin { to { transform: rotate(360deg); } }
  .np-icon { display: flex; color: var(--accent); flex: 0 0 auto; }
  .np-eq { display: flex; align-items: flex-end; gap: .12em; height: 1em; flex: 0 0 auto; }
  /* Stepped (about 7 updates a second, all three bars together): a smooth height animation made
     the deck repaint every frame for as long as music played (~20 % of a core at 4K). */
  .np-eq i { width: .18em; height: .55em; background: var(--accent); border-radius: .1em; animation: np-eq 0.9s steps(3) infinite; }
  .np-eq i:nth-child(2) { height: 1em; animation-delay: 0.3s; }
  .np-eq i:nth-child(3) { animation-delay: 0.6s; }
  @keyframes np-eq { 0%, 100% { height: .3em; } 50% { height: 1em; } }
  .np-label { color: var(--text-muted); line-height: 1.3; min-width: 0; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
  .np-label b { color: var(--text-soft); font-size: 1.1em; }
  .np-controls { display: flex; gap: .3em; flex: 0 0 auto; }
  .np-c, .np-x { display: grid; place-items: center; padding: 0; background: var(--surface); border: 1px solid var(--border); color: var(--text-soft); border-radius: .4em; width: 2em; height: 2em; cursor: pointer; font-size: inherit; flex: 0 0 auto; }
  .np-c:hover, .np-x:hover { border-color: var(--accent); }
  .np-c:focus, .np-x:focus { outline: none; }
  .np-c:focus-visible, .np-x:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  @media (prefers-reduced-motion: reduce) {
    .np-spinner, .np-eq i { animation: none; }
  }
</style>
