<!--
  Poster grid for the library (appearance.layout = "grid" | "grid-compact").

  Dumb renderer: the page owns `focus` and all input routing (D-pad/stick/keyboard land in
  the page's moveItem/horiz, which use the 2D math in ./layouts.ts); this component only
  paints tiles and keeps the focused one scrolled into view. Focused-tile treatment mirrors
  the rail (accent ring + scale + full opacity). Tiles use content-visibility so a large
  library doesn't pay layout/paint for offscreen rows; art is windowed by the page.
-->
<script lang="ts">
  import type { Tile } from "$lib/tiles";
  import Icon from "$lib/Icon.svelte";
  import TileMark from "./TileMark.svelte";

  let {
    items,
    focus,
    cols,
    compact = false,
    art,
    appIcons,
    iconBg,
    favorites,
    onactivate,
    onarterror,
  }: {
    items: Tile[];
    focus: number;
    cols: number;
    compact?: boolean;
    art: Record<string, string>;
    appIcons: Record<string, string>;
    iconBg: Record<string, string>;
    favorites: string[];
    onactivate: (i: number) => void;
    onarterror: (key: string) => void;
  } = $props();

  let root = $state<HTMLElement | null>(null);
  // Unlike the rail this renders the FULL list, so per-tile favorites.includes() would be
  // O(items x favorites) every render pass — a Set makes the lookup O(1).
  let favSet = $derived(new Set(favorites));
  function tileName(t: Tile) {
    return t.kind === "app" ? t.app.name : t.game.name;
  }
  // Keep the focused tile visible ("nearest" = no jumpy centering; instant, so
  // reduced-motion users get no scroll animation either).
  $effect(() => {
    root?.querySelector(`[data-gi="${focus}"]`)?.scrollIntoView({ block: "nearest" });
  });
</script>

<div class="gwrap" class:compact bind:this={root} style="--gcols:{cols}">
  <div class="ggrid">
    {#each items as t, i (t.id)}
      {@const artId = t.kind === "game" ? t.game.id : `app:${t.app.id}`}
      {@const cover = art[artId]}
      {@const hasArt = !!cover || (t.kind === "app" && !!appIcons[t.app.id])}
      <button
        class="gtile"
        class:focused={i === focus}
        data-gi={i}
        onclick={() => onactivate(i)}
        aria-label={tileName(t)}
      >
        {#if cover}
          <img src={cover} alt="" decoding="async" loading="lazy" onerror={() => onarterror(artId)} />
        {:else if t.kind === "app" && appIcons[t.app.id]}
          <span class="gicon" style="background:{iconBg[t.app.id] ?? '#f4f5f8'}">
            <img class="appicon" src={appIcons[t.app.id]} alt="" decoding="async" loading="lazy" />
          </span>
        {:else}
          <span class="gfall">
            <span class="gmark"><TileMark tile={t} /></span>
            <span class="gfname">{tileName(t)}</span>
          </span>
        {/if}
        {#if hasArt}
          <span class="gname"><span class="gtext">{tileName(t)}</span>{#if favSet.has(t.id)}<Icon name="star" />{/if}</span>
        {:else if favSet.has(t.id)}
          <span class="gfav"><Icon name="star" /></span>
        {/if}
      </button>
    {/each}
  </div>
</div>

<style>
  .gwrap {
    height: 100%;
    overflow-y: auto;
    overflow-x: hidden;
    scrollbar-width: none; /* couch UI: no scrollbar chrome */
    /* breathing room so the focused tile's scale + ring never clip on the edges */
    padding: 10px 14px 10px 6px;
    box-sizing: border-box;
  }
  .gwrap::-webkit-scrollbar { display: none; }
  .ggrid {
    display: grid;
    grid-template-columns: repeat(var(--gcols), 1fr);
    gap: calc(0.9rem * var(--scale, 1));
    /* The focused tile grows by 3% on each side (4.5% of its width up and down, being 2:3),
       plus the ring. Tiles are a column wide, and a percentage here is of the width, so the
       room grows with them: at 3840 px the fixed 16 px left the ring cut off at the top of
       the first row and the left of the first column. */
    padding: calc(4.5% / var(--gcols) + 6px) calc(3% / var(--gcols) + 6px);
  }
  .compact .ggrid { gap: calc(0.55rem * var(--scale, 1)); }
  .gtile {
    position: relative;
    aspect-ratio: 2 / 3; /* Steam box-art portrait */
    border: 0;
    padding: 0;
    /* Design tokens with the original dark palette as fallback: identical standalone,
       theme-following once tokens.css (#41) defines them. Art overlays (.gname) stay
       hardcoded — they sit on artwork, not on the page surface. */
    background: var(--surface-card);
    border-radius: 12px;
    overflow: hidden;
    cursor: pointer;
    opacity: 0.82;
    box-shadow: 0 4px 14px #0007;
    transition: opacity 0.12s, transform 0.12s, box-shadow 0.12s;
    /* scrollIntoView({ block: "nearest" }) stops at the tile's edge, and the focused tile then
       grows past it: keep the same room as the padding above (vw, as a margin here takes no %). */
    scroll-margin: calc(4.5vw / var(--gcols) + 6px);
    /* skip layout/paint for offscreen rows in big libraries */
    content-visibility: auto;
    /* Deliberately no contain-intrinsic-size: a tile's width is definite (a 1fr grid track,
       independent of its contents) and `aspect-ratio` derives the height from it, so a
       skipped tile is already sized exactly — the placeholder is never consulted. Verified
       over a 500-tile library in both engines: ground truth, no declaration, and a
       deliberately wrong value all produce the identical scroll extent. The 240px that used
       to sit here was inert, and read as a real constraint that a reader would try to keep
       accurate. .lrow in ListView.svelte genuinely needs one; this doesn't. */
  }
  .compact .gtile { border-radius: 9px; }
  .gtile.focused {
    opacity: 1;
    transform: scale(1.06);
    box-shadow: 0 0 0 2px var(--accent), 0 8px 24px #000a; /* same ring as the rail's focused thumb */
    z-index: 1;
  }
  .gtile:hover { opacity: 1; }
  .gtile > img { position: absolute; inset: 0; width: 100%; height: 100%; object-fit: cover; }
  .gicon { position: absolute; inset: 0; display: grid; place-items: center; }
  .gicon img.appicon { width: 58%; height: 58%; object-fit: contain; }
  .gfall {
    position: absolute; inset: 0;
    display: flex; flex-direction: column; align-items: center; justify-content: center;
    gap: 8px; padding: 8px; box-sizing: border-box; background: var(--surface-card);
  }
  .gmark { width: 52%; aspect-ratio: 1; border-radius: 18%; overflow: hidden; font-size: calc(1.2rem * var(--scale, 1)); }
  .compact .gmark { font-size: calc(.82rem * var(--scale, 1)); }
  .gfname {
    color: var(--text-soft); font-weight: 600; text-align: center;
    font-size: calc(max(11px, min(1.39vh, .78vw)) * var(--scale, 1.6) / 1.6); line-height: 1.25;
    overflow: hidden; display: -webkit-box; -webkit-line-clamp: 3; line-clamp: 3; -webkit-box-orient: vertical;
    word-break: break-word;
  }
  .compact .gfname { font-size: calc(max(9px, min(1.11vh, .625vw)) * var(--scale, 1.6) / 1.6); -webkit-line-clamp: 2; line-clamp: 2; }
  .gtext { min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; } /* only the name is cut, not the star */
  /* name strip over art: visible on focus/hover only, so the grid stays clean */
  .gname {
    position: absolute; left: 0; right: 0; bottom: 0;
    padding: 18px 8px 7px;
    background: linear-gradient(transparent, #000d);
    color: #fff; font-weight: 700; text-align: left;
    font-size: clamp(12px, 1.1vw, 16px);
    display: flex; align-items: baseline; gap: .3em;
    opacity: 0; transition: opacity 0.12s;
  }
  .compact .gname { font-size: clamp(10px, 0.9vw, 13px); padding: 12px 6px 5px; }
  .gtile.focused .gname, .gtile:hover .gname { opacity: 1; }
  .gfav { position: absolute; top: 5px; right: 6px; font-size: 0.85em; filter: drop-shadow(0 1px 2px #000c); }
  .gtile:focus { outline: none; }
  .gtile:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  @media (prefers-reduced-motion: reduce) {
    .gtile { transition: none; }
  }
</style>
