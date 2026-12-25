<!-- Live wallpaper: the PSP/XMB-style wave — two accent-tinted silk ribbons drifting across
     the lower half. The motion is a pure CSS transform on static SVGs (no per-frame JS), so
     it follows the compositor's cadence. Where the webview paints on the CPU (`software`) the
     drift would keep whole cores busy for as long as the deck is on screen, so it is one canvas
     snapshot instead. A short startup probe watches requestAnimationFrame and does the same if
     most frames take >24 ms. Paused while hidden;
     static under prefers-reduced-motion. Sits between the base color/image and the fade. -->
<script lang="ts">
  import { onMount } from "svelte";

  const rear = "M0 60 C300 50 400 380 810 150 S1120 50 1200 70";
  const front = "M0 195 C310 12 475 345 810 172 S1100 150 1200 145";
  // `concealed`: fade the wave out (and stop its drift) while a game's hero art is the
  // background, so the ribbons never paint over the artwork; with `waves-plain`, also over a
  // custom image or an app's color wash (wavesConcealed in settings-defs.ts). Kept mounted so
  // the startup frame probe and the canvas fallback are not redone on every focus change.
  let { accent, concealed = false, software = false }: { accent: string; concealed?: boolean; software?: boolean } = $props();
  let paused = $state(false);
  let slowFrames = $state(false);
  const limited = $derived(software || slowFrames);
  let cache: HTMLCanvasElement | undefined = $state();

  $effect(() => {
    const canvas = cache;
    const ctx = canvas?.getContext("2d");
    if (!canvas || !ctx) return;
    canvas.width = Math.min(3840, canvas.clientWidth);
    canvas.height = Math.min(2160, canvas.clientHeight);
    ctx.scale(canvas.width / 1600, canvas.height / 900);
    const glow = ctx.createRadialGradient(1250, 450, 0, 1250, 450, 1050);
    glow.addColorStop(0, accent + "44");
    glow.addColorStop(1, accent + "00");
    ctx.fillStyle = glow;
    ctx.fillRect(0, 0, 1600, 900);
    ctx.transform(1.6, 0, 0, 1.28, -160, 266);
    const silk = ctx.createLinearGradient(0, 70, 0, 420);
    silk.addColorStop(0, accent + "77");
    silk.addColorStop(1, accent + "00");
    ctx.fillStyle = silk;
    ctx.strokeStyle = accent + "aa";
    for (const path of [rear, front]) {
      ctx.fill(new Path2D(path + " V420 H0Z"));
      ctx.stroke(new Path2D(path));
      ctx.translate(0, 24);
    }
  });

  onMount(() => {
    let frame = 0, last = 0, samples = 0, slow = 0;
    const sample = (time: number) => {
      if (last && time - last > 24) slow++;
      last = time;
      if (++samples < 13) frame = requestAnimationFrame(sample);
      else slowFrames = slow >= 8;
    };
    const sync = () => {
      paused = document.hidden;
      cancelAnimationFrame(frame);
      last = 0;
      if (!paused && !software && samples < 13 && !matchMedia("(prefers-reduced-motion: reduce)").matches) {
        frame = requestAnimationFrame(sample);
      }
    };
    sync();
    document.addEventListener("visibilitychange", sync);
    return () => {
      document.removeEventListener("visibilitychange", sync);
      cancelAnimationFrame(frame);
    };
  });
</script>

<div class="waves" class:paused class:limited class:concealed aria-hidden="true">
  {#if limited}
    <canvas bind:this={cache} width="1600" height="900"></canvas>
  {:else}
  <svg viewBox="0 0 1200 420" preserveAspectRatio="none">
    <defs>
      <linearGradient id="silk" x2="0" y2="1">
        <stop stop-color="currentColor" stop-opacity=".68" />
        <stop offset=".36" stop-color="currentColor" stop-opacity=".22" />
        <stop offset="1" stop-color="currentColor" stop-opacity="0" />
      </linearGradient>
      <linearGradient id="edge">
        <stop stop-color="currentColor" stop-opacity=".3" />
        <stop offset=".4" stop-color="currentColor" stop-opacity=".05" />
        <stop offset=".72" stop-color="white" stop-opacity=".85" />
        <stop offset="1" stop-color="currentColor" stop-opacity=".35" />
      </linearGradient>
    </defs>
    <path d="{rear} V420 H0Z" fill="url(#silk)" opacity=".55" />
    <path d={rear} fill="none" stroke="url(#edge)" />
  </svg>
  <svg viewBox="0 0 1200 420" preserveAspectRatio="none">
    <path d="{front} V420 H0Z" fill="url(#silk)" />
    <g fill="none" stroke="url(#edge)">
      <path d={front} />
      {#each [1, 2, 3, 4, 5, 6] as line}
        <path d="M0 {195 + line * 8} C310 {12 - line * 8} 475 {345 + line * 12} 810 {172 - line * 3} S1100 {150 + line * 13} 1200 145" opacity={0.48 / line} />
      {/each}
    </g>
  </svg>
  {/if}
</div>

<style>
  .waves {
    position: absolute; inset: 0; overflow: hidden; pointer-events: none; color: var(--accent);
    background: radial-gradient(ellipse 76% 50% at 82% 53%, color-mix(in srgb, currentColor 32%, transparent), transparent),
      radial-gradient(ellipse 65% 70% at 30% 28%, color-mix(in srgb, currentColor 15%, transparent), transparent);
  }
  svg { position: absolute; left: -10%; width: 120%; height: 60%; top: 29%; animation: drift 17s ease-in-out infinite alternate; }
  svg + svg { top: 32%; animation: drift 13s ease-in-out infinite alternate-reverse; }
  @keyframes drift {
    from { transform: translate3d(-7%, -4%, 0) scaleY(.92); }
    to { transform: translate3d(7%, 4%, 0) scaleY(1.08); }
  }
  .paused svg { animation-play-state: paused; }
  .waves { transition: opacity .35s ease; }
  .concealed { opacity: 0; }
  .concealed svg { animation-play-state: paused; }
  .limited { background: none; }
  canvas { width: 100%; height: 100%; }
  @media (prefers-reduced-motion: reduce) { .waves svg { animation: none; } .waves { transition: none; } }
  :global([data-theme="high-contrast"]) .waves:not(.concealed) { opacity: .25; }
</style>
