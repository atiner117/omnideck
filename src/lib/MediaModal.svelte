<!-- Media library browser (Jellyfin): Continue Watching / Latest / libraries at the root,
     then drill into libraries → series → seasons → episodes; Enter on a playable row hands
     it to mpv. Purely presentational (the Wizard doctrine): the page owns the view stack,
     focus, and all input routing; pointer intents come back through the on* callbacks.
     Row styling comes from the shared modal vocabulary in Modal.svelte; the poster thumb
     is the one media-specific addition (2:3, served via omnideck://). -->
<script lang="ts">
  import { pointerMoved } from "./pointer";
  import Modal from "./Modal.svelte";
  import { pad } from "./pad.svelte";

  export type MediaRow = {
    id: string;
    name: string;
    sub: string;
    group?: string;
    browse: boolean;
    /** Jellyfin resume point in seconds — playable rows only; absent = start from the top. */
    startSecs?: number;
    /** Server-side fully-watched flag; renders the ✓ marker. */
    played?: boolean;
    /** `sub` with the progress decoration stripped — what the row switches to after a
     *  watched-toggle succeeds, since the server clears the resume point with the flag.
     *  Playable rows only (browse rows can't be toggled). */
    subPlain?: string;
  };

  let {
    title,
    rows,
    focus,
    posters,
    loading,
    depth,
    onfocus,
    onactivate,
    onclose,
  }: {
    title: string;
    rows: MediaRow[];
    focus: number;
    posters: Record<string, string>;
    loading: boolean;
    depth: number;
    onfocus: (i: number) => void;
    onactivate: () => void;
    onclose: () => void;
  } = $props();

  // The focused row drives the hint line's verbs. Mark-watched is offered on playable rows
  // only — the page deliberately refuses it on a series/season (see MediaNav.toggleWatched),
  // so advertising it there would promise something Enter's neighbour won't do.
  const cur = $derived(rows[focus]);
</script>

<Modal labelledby="dlg-media" backdropLabel="Close media library" closeLabel="Close media library" {onclose}>
  <h2 id="dlg-media">{title}</h2>
  {#if loading}
    <div class="cgroup">loading…</div>
  {:else if !rows.length}
    <div class="cgroup">nothing here</div>
  {/if}
  <div class="catlist">
    {#each rows as r, i (`${r.group ?? ""}:${r.id}`)}
      {#if r.group && rows[i - 1]?.group !== r.group}<div class="cgroup">{r.group}</div>{/if}
      <button type="button" class="crow" class:focused={i === focus} data-med={i}
        onmousemove={(e) => pointerMoved(e) && onfocus(i)} onclick={() => { onfocus(i); onactivate(); }}>
        <span class="mposter">{#if posters[r.id]}<img src={posters[r.id]} alt="" loading="lazy" />{:else}{r.browse ? "📁" : "🎬"}{/if}</span>
        <span class="cname">{r.name}</span>
        <!-- Always rendered: .cstate reserves min-width 3em, so a conditional span would
             shift the sub-label left the moment the ✓ toggles on the focused row. -->
        {#if r.played}<span class="cstate on" role="img" aria-label="watched">✓</span>{:else}<span class="cstate" aria-hidden="true"></span>{/if}
        <span class="ccat">{r.sub}</span>
      </button>
    {/each}
  </div>
  <p class="phint">Esc/{pad.hints.east} {depth > 1 ? "back" : "close"} · ↑↓ select · Enter/{pad.hints.south} {cur?.browse ? "open" : "play"}{#if cur && !cur.browse} · W/{pad.hints.west} {cur.played ? "unwatch" : "watched"}{/if}</p>
</Modal>

<style>
  /* Poster thumb: 2:3 like real box art (the shared .cicon is square, built for icons). */
  .mposter { font-size: 1em; width: 1.85em; height: 2.75em; border-radius: .3em; flex: 0 0 auto; overflow: hidden; display: grid; place-items: center; background: #22304a; }
  .mposter img { width: 100%; height: 100%; object-fit: cover; }
</style>
