<!-- Controls reference — the full keyboard/controller table that used to crowd the footer.
     Purely presentational; the page routes input (Esc/◯ close) and owns the open state. -->
<script lang="ts">
  import Modal from "./Modal.svelte";
  import { pad } from "./pad.svelte";

  let { inSession, onclose }: { inSession: boolean; onclose: () => void } = $props();

  const rows: Array<[string, string, string]> = $derived([
    ["Navigate", "← → ↑ ↓", "D-pad / left stick"],
    ["Select / launch", "Enter", pad.hints.south],
    ["Back / close", "Esc", pad.hints.east],
    ["Favorite", "F", pad.hints.west],
    ["Watched ⇄ unwatched (media library)", "W", pad.hints.west],
    ["Add apps & media", "A", pad.hints.north],
    ["Search", "/", pad.hints.select],
    ["Item info", "I", pad.hints.r1],
    ["Now Playing controls", "N", pad.hints.l1],
    ["Home", "H", pad.hints.start],
    ["Settings", "P", "—"],
    ["Frame diagnostics", "F3", "—"],
    ["Help", "? / F1", "Settings → System"],
    ["Power (sleep, restart, exit)", "—", "Settings → System"],
    ["Retry after a load error", "F5", pad.hints.start],
  ]);
  const sessionRows: Array<[string, string, string]> = $derived([
    ["Home ⇄ last app", "Ctrl+Alt+Home", `${pad.hints.guide} tap`],
    ["Recent apps / task overview", "Ctrl+Alt+Insert", `${pad.hints.guide} hold`],
    ["Close one app", "Overview: ↓ Enter", `Overview: ↓ ${pad.hints.south}, or ${pad.hints.select}`],
    ["Close all apps", "Ctrl+Alt+End", "—"],
    ["On-screen keyboard", "—", `${pad.hints.l3} (${pad.hints.r3} moves it)`],
  ]);
</script>

<Modal labelledby="dlg-help" backdropLabel="Close help" closeLabel="Close help" {onclose}>
  <h2 id="dlg-help">Controls</h2>
  <div class="helpgrid">
    <span class="hhead"></span><span class="hhead">Keyboard</span><span class="hhead">Controller</span>
    {#each rows as [action, kbd, button] (action)}
      <span class="haction">{action}</span><span class="hkey">{kbd}</span><span class="hkey">{button}</span>
    {/each}
    {#if inSession}
      <span class="hsect">While an app is running</span>
      {#each sessionRows as [action, kbd, button] (action)}
        <span class="haction">{action}</span><span class="hkey">{kbd}</span><span class="hkey">{button}</span>
      {/each}
    {/if}
  </div>
  <p class="phint">Esc/{pad.hints.east} close</p>
</Modal>

<style>
  .helpgrid { display: grid; grid-template-columns: 1fr auto auto; gap: .29em 1.25em; align-items: baseline; }
  .hhead, .hsect { color: var(--text-muted); font-size: .9em; text-transform: uppercase; letter-spacing: .08em; font-weight: 700; }
  .hsect { grid-column: 1 / -1; padding: .6em 0 .15em; margin-top: .25em; border-top: 1px solid var(--border); }
  .haction { font-weight: 550; }
  .hkey { color: color-mix(in srgb, var(--accent) 57%, currentColor); font-weight: 700; }
</style>
