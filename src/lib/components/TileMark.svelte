<script lang="ts">
  import Icon from "$lib/Icon.svelte";
  import type { Tile } from "$lib/tiles";

  let { tile }: { tile: Tile } = $props();
  const colors = ["#287f97", "#935fbc", "#bd7043", "#438569", "#476fbc", "#ae4b6c"];
  const name = $derived(tile.kind === "game" ? tile.game.name : tile.app.name);
  const initials = $derived(name.trim().split(/\s+/).slice(0, 2).map(word => [...word][0]).join("").toUpperCase());
  const tint = $derived(tile.kind === "app" && tile.app.accent
    ? tile.app.accent : colors[(name.charCodeAt(0) + name.length) % colors.length]);
</script>

<span class="mark" aria-hidden="true" style:--tint={tint}>
  {#if tile.id === "media-library"}
    <Icon name="video" size="1.45em" />
  {:else if tile.kind === "app" && tile.id.startsWith("custom-") && tile.app.icon}
    {tile.app.icon}
  {:else}
    {initials}
  {/if}
</span>

<style>
  .mark {
    width: 100%; height: 100%; display: grid; place-items: center; color: white;
    font-weight: 750; letter-spacing: -.045em; text-shadow: 0 .06em .25em #0008;
    background: linear-gradient(145deg, #ffffff26, transparent 45%, #0006),
      linear-gradient(42deg, transparent 54%, #ffffff12 54%, transparent 85%),
      color-mix(in srgb, var(--tint) 80%, #0a152b);
  }
</style>
