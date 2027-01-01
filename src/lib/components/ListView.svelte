<!--
  Detailed list view for the library (appearance.layout = "list").

  Dumb renderer, same contract as GridView: the page owns `focus` and input routing
  (vertical nav is the rail's wrap, left/right stays the category axis); this component
  paints rows — thumb, name, a details subline (type/source) and last-played for games —
  and keeps the focused row scrolled into view.
-->
<script lang="ts">
  import { gameSourceLabel, type Tile } from "$lib/tiles";
  import Icon from "$lib/Icon.svelte";
  import TileMark from "./TileMark.svelte";
  import type { App } from "$lib/backend";

  let {
    items,
    focus,
    art,
    appIcons,
    iconBg,
    favorites,
    onactivate,
    onarterror,
  }: {
    items: Tile[];
    focus: number;
    art: Record<string, string>;
    appIcons: Record<string, string>;
    iconBg: Record<string, string>;
    favorites: string[];
    onactivate: (i: number) => void;
    onarterror: (key: string) => void;
  } = $props();

  let root = $state<HTMLElement | null>(null);
  // Full-list render (no window), so favorites lookups need to be O(1) — see GridView.
  let favSet = $derived(new Set(favorites));
  function tileName(t: Tile) {
    return t.kind === "app" ? t.app.name : t.game.name;
  }
  // One formatter for every row: toLocaleDateString builds a new one per call, and with a few
  // thousand games that alone took most of a second each time the list was drawn (FE-14).
  const played = new Intl.DateTimeFormat([], { year: "numeric", month: "short", day: "numeric" });
  function fmtPlayed(ts?: number): string {
    const day = new Date((ts ?? 0) * 1000);
    // A damaged time in a launcher's file is no date, and format() throws for that.
    return ts && !isNaN(+day) ? played.format(day) : "never played";
  }
  // Compact "where this comes from" line (mirrors the info sheet's appSource).
  function appDetail(a: App): string {
    const e = a.exec;
    if (a.id === "media-library") return "Browse your media server";
    if (e[0] === "flatpak") return `Flatpak · ${e[2] ?? ""}`;
    if (e[0] === "BROWSER") {
      const u = e.find((x) => x.startsWith("--app=") || x.startsWith("http://") || x.startsWith("https://"));
      return "Web app · " + (u ? u.replace(/^--app=/, "").replace(/^https?:\/\//, "").split("/")[0] : "browser");
    }
    return "Command · " + e.join(" ");
  }
  function detail(t: Tile): string {
    return t.kind === "game"
      ? `${gameSourceLabel(t.game)} game · ${t.game.installed ? "installed" : "not installed"}`
      : appDetail(t.app);
  }
  $effect(() => {
    root?.querySelector(`[data-li="${focus}"]`)?.scrollIntoView({ block: "nearest" });
  });
</script>

<div class="lwrap" bind:this={root}>
  {#each items as t, i (t.id)}
    {@const coverId = t.kind === "game" ? t.game.id : `app:${t.app.id}`}
    <button class="lrow" class:focused={i === focus} data-li={i} onclick={() => onactivate(i)}>
      <span class="lthumb" style={t.kind === "app" && appIcons[t.app.id] ? `background:${iconBg[t.app.id] ?? "#f4f5f8"}` : ""}>
        {#if art[coverId]}
          <img src={art[coverId]} alt="" decoding="async" loading="lazy" onerror={() => onarterror(coverId)} />
        {:else if t.kind === "app" && appIcons[t.app.id]}
          <img class="appicon" src={appIcons[t.app.id]} alt="" decoding="async" loading="lazy" />
        {:else}
          <TileMark tile={t} />
        {/if}
      </span>
      <span class="lmain">
        <span class="lname"><span class="ltext">{tileName(t)}</span>{#if favSet.has(t.id)}<span class="lfav" aria-label="Favorite" role="img"><Icon name="star" /></span>{/if}</span>
        <span class="ldetail">{detail(t)}</span>
      </span>
      {#if t.kind === "game"}
        <span class="lwhen">{fmtPlayed(t.game.last_played)}</span>
      {/if}
    </button>
  {/each}
</div>

<style>
  .lwrap {
    height: 100%;
    overflow-y: auto;
    overflow-x: hidden;
    scrollbar-width: none;
    padding: 6px 14px 6px 2px;
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .lwrap::-webkit-scrollbar { display: none; }
  .lrow {
    display: flex; align-items: center; gap: calc(0.9rem * var(--scale, 1));
    flex: 0 0 auto;
    border: 0; background: none; text-align: left; cursor: pointer;
    padding: calc(max(.35rem, .52vh) * var(--scale, 1)) 12px;
    border-radius: 12px;
    /* Theme tokens (FE-12): the names used here before (--text, --text-bright, --surface-3)
       were defined nowhere, so the dark fallbacks always applied and Light was unreadable. */
    color: var(--text-soft); opacity: 0.72;
    transition: opacity 0.12s, background 0.12s, transform 0.12s;
    content-visibility: auto;
    /* Placeholder for the rows content-visibility skips. NOTE this is a CONTENT-box height —
       the padding above is added on top of it, so measuring a row with getBoundingClientRect
       (a border box) and pasting that number here over-states it by the full 17.92px of
       padding. The content box is the thumb, which is also what governs an unfocused row.
       Tracking --scale matters: a flat value is only ever right at the scale it was measured
       at, and the rows are 1.8x taller at huge than at small.
       Measured over a 500-row library against a fully-laid-out control, this lands the scroll
       extent within 1.6% in both engines (the flat 64px it replaced: 4.4%). The residual is
       the text column out-growing the thumb by a couple of px at TV widths, where its clamps
       max out — not worth a fitted constant that would drift at other viewport widths.
       Sizes follow the screen height past 1080p (they used to stop there: 22 px details at 4K). */
    contain-intrinsic-size: auto calc(max(2.6rem, 3.85vh) * var(--scale, 1));
  }
  .lrow.focused {
    opacity: 1; color: var(--text-soft);
    /* text-tinted wash ≈ the old #ffffff10 on dark, stays visible on light surfaces */
    background: color-mix(in srgb, var(--text-soft) 6%, transparent);
    box-shadow: inset 0 0 0 2px var(--accent); /* the rail's accent ring, row-shaped */
    transform: translateX(6px);
  }
  .lrow:hover { opacity: 1; }
  .lthumb {
    width: calc(max(2.6rem, 3.85vh) * var(--scale, 1)); height: calc(max(2.6rem, 3.85vh) * var(--scale, 1));
    border-radius: 9px; flex: 0 0 auto; overflow: hidden;
    display: grid; place-items: center;
    background: var(--surface-card); box-shadow: 0 4px 14px #0007;
  }
  .lthumb img { width: 100%; height: 100%; object-fit: cover; }
  .lthumb img.appicon { object-fit: contain; padding: 16%; box-sizing: border-box; }
  .lthumb { font-size: calc(max(.95rem, 1.41vh) * var(--scale, 1)); }
  .lmain { display: flex; flex-direction: column; gap: 2px; min-width: 0; flex: 1 1 auto; }
  .lname {
    font-size: calc(max(14px, min(1.85vh, 1.04vw)) * var(--scale, 1)); font-weight: 600;
    display: flex; align-items: baseline;
  }
  /* Only the name is cut, or a long one takes the star of a favourite with it. */
  .ltext { min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .lrow.focused .lname { font-weight: 800; }
  .lfav { flex: 0 0 auto; font-size: 0.8em; margin-left: 8px; color: #ffd27d; }
  .ldetail {
    color: var(--text-muted, #8a96ab); font-size: calc(max(11px, min(1.3vh, .73vw)) * var(--scale, 1));
    white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
  }
  .lwhen {
    flex: 0 0 auto; color: var(--text-muted, #8a96ab); font-variant-numeric: tabular-nums;
    font-size: calc(max(11px, min(1.3vh, .73vw)) * var(--scale, 1));
  }
  .lrow:focus { outline: none; }
  .lrow:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
  @media (prefers-reduced-motion: reduce) {
    .lrow { transition: none; }
  }
</style>
