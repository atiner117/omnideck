<script lang="ts">
  // OLED burn-in screensaver overlay (roadmap #1, frontend half). Self-contained and
  // layout-mounted so it never touches +page.svelte: a fixed full-viewport layer above
  // everything that walks three stages while the user is idle —
  //   dim   (default 60 s):  fade the whole UI down behind a dark veil
  //   art   (default 180 s): near-black with a slow accent-gradient drift (the rails,
  //                          clock and Now Playing card are fully covered — nothing
  //                          static keeps burning)
  //   blank (default 600 s): true black + a small clock that changes position each
  //                          minute (the classic OLED pixel-shuffle)
  // Any input instantly restores. From the blank stage on it also engages idle power save
  // (`power_save`, independent of `enabled`): every animation on the page is paused and the
  // backend turns gamescope's adaptive sync off, so the GPU can leave its top power state —
  // a black veil alone does not, the wallpaper keeps painting underneath it (power_save.rs).
  // Timings/enable come from the `[screensaver]` config
  // table when the backend ships it (read defensively — this component works with or
  // without that backend: it also runs its own DOM+gamepad idle timer, so keyboard and
  // mouse idle count on desktops where the backend only watches the pad).
  import { onMount } from "svelte";
  import { listen } from "@tauri-apps/api/event";
  import * as api from "$lib/backend";
  import { registerPadWake } from "$lib/saver";

  type SaverConf = { enabled: boolean; idle_dim_secs: number; ken_burns_secs: number; blank_secs: number; power_save: boolean };
  const DEFAULTS: SaverConf = { enabled: true, idle_dim_secs: 60, ken_burns_secs: 180, blank_secs: 600, power_save: true };

  let conf = $state<SaverConf>(DEFAULTS);
  let accent = $state("#4cc2ff");
  let stage = $state<"off" | "dim" | "art" | "blank">("off");
  let playing = $state(false); // MPRIS says media is playing → never engage
  let clockText = $state("");
  let clockPos = $state({ x: 42, y: 46 }); // vw/vh percent-ish coordinates
  let reduced = $state(false);

  let lastActive = Date.now();
  let lastLocal = -Infinity; // last keyboard/mouse input, which the backend cannot see
  let lastTick = Date.now();
  // Ticks are 1 s apart; a gap this long means the machine was suspended, not that nobody was here.
  const RESUME_GAP_MS = 30_000;
  let lastShuffle = 0;

  // Idle power save. `powerSave` is what the page shows (animations paused); `vrrOff` is the
  // backend's answer. The backend declines while a launched app is in front (its VRR is not
  // ours to touch), so an engaged-but-declined state re-asks now and then — the app may
  // have closed by itself. Calls go through one promise chain: an engage still in flight
  // must never land after the wake that cancels it.
  const POWER_SAVE_RETRY_MS = 30_000;
  let powerSave = false;
  let vrrOff = false;
  let lastAsk = 0;
  let calls: Promise<unknown> = Promise.resolve();

  function askBackend(on: boolean) {
    lastAsk = readClock();
    calls = calls.then(() =>
      api.setPowerSave(on).then(
        (off) => (vrrOff = on && off),
        () => (vrrOff = false), // no backend (browser dev / older build): page-side only
      ),
    );
  }

  function setPowerSave(on: boolean) {
    if (on === powerSave) {
      if (on && !vrrOff && readClock() - lastAsk >= POWER_SAVE_RETRY_MS) askBackend(true);
      return;
    }
    powerSave = on;
    if (on) document.documentElement.dataset.powerSave = "";
    else delete document.documentElement.dataset.powerSave;
    askBackend(on);
  }

  /** The time. If the clock was set back since the last look (time sync after boot, Windows on the
   *  same machine), what we remember moves with it, or the saver stays away, and its clock stands
   *  still, for that long. Everything here reads it this way: a press that noted the new time by
   *  itself would have the step taken off as well, and count as hours without one. */
  function readClock(): number {
    const now = Date.now();
    if (now < lastTick) {
      const back = lastTick - now;
      lastActive -= back;
      lastLocal -= back;
      lastShuffle -= back;
      lastAsk -= back;
      lastTick = now;
    }
    return now;
  }

  /** Back to the live UI. Returns whether the overlay was covering it. */
  function wake(): boolean {
    const covered = stage !== "off";
    lastActive = readClock();
    stage = "off";
    setPowerSave(false);
    return covered;
  }

  function shuffleClock(now: number) {
    lastShuffle = now;
    clockText = new Date().toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
    // Keep the clock inside a comfortable band (10–75%) so it never clips.
    clockPos = { x: 10 + Math.random() * 65, y: 10 + Math.random() * 65 };
  }

  function tick() {
    const now = readClock();
    if (playing || now - lastTick > RESUME_GAP_MS) lastActive = now; // never dim a movie or a fresh resume
    lastTick = now;
    const idle = (now - lastActive) / 1000;
    const next = !conf.enabled ? "off"
      : idle >= conf.blank_secs ? "blank" : idle >= conf.ken_burns_secs ? "art" : idle >= conf.idle_dim_secs ? "dim" : "off";
    if (next !== stage) stage = next;
    // Refresh + reposition the blank-stage clock once a minute (pixel shuffle).
    if (stage === "blank" && now - lastShuffle >= 60_000) shuffleClock(now);
    setPowerSave(conf.power_save && idle >= conf.blank_secs);
  }

  // While engaged, the waking key/click must only WAKE — swallow it before the page's
  // input router navigates the XMB or a button underneath gets clicked. The pad does the
  // same through registerPadWake (saver.ts).
  function onWindowKey(e: KeyboardEvent) {
    lastLocal = readClock();
    if (wake()) {
      e.preventDefault();
      e.stopPropagation();
    }
    wakingPress = false; // a click that Enter makes on a button is no part of an older press
  }
  function onWindowPointer() {
    lastLocal = readClock();
    wake();
  }
  // The cover lets the pointer through, so the click that follows a waking press landed on the
  // tile under it and started it (XF-12). It is kept from the page; the next press is meant.
  let wakingPress = false;
  function onWindowPress() {
    wakingPress = stage !== "off";
    onWindowPointer();
  }
  // The press itself too: it puts the focus on the button under it, and in the overview the focus
  // selects. A click that woke the screen over "Close" left Close selected.
  function onWindowMouseDown(e: MouseEvent) {
    if (!wakingPress) return;
    e.preventDefault();
    e.stopPropagation();
  }
  function onWindowClick(e: MouseEvent) {
    if (!wakingPress) return;
    wakingPress = false;
    e.preventDefault();
    e.stopPropagation();
  }
  function onWindowWheel(e: WheelEvent) {
    if (stage !== "off") e.stopPropagation(); // nor does a waking turn of the wheel move the cursor
    onWindowPointer();
  }

  onMount(() => {
    reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    shuffleClock(Date.now());

    // Config: the `[screensaver]` table exists once the backend half lands; until then
    // (or on parse trouble) the defaults above apply. Read defensively on purpose.
    api
      .getConfig()
      .then((cfg) => {
        accent = cfg.settings?.accent || accent;
        const ss = (cfg as unknown as Record<string, unknown>).screensaver as Partial<SaverConf> | undefined;
        if (ss && typeof ss === "object") conf = { ...DEFAULTS, ...ss };
      })
      .catch(() => {}); // no config → defaults; the overlay must never break boot

    // The first state is asked for once the media listener below is in place, and taken only if
    // no event came in meanwhile: a slow first answer must not undo a newer one (XF-17).
    let mediaEvents = 0;
    const onMedia = api.onMediaChanged((e) => {
      mediaEvents++;
      playing = e.payload.some((p) => p.status === "Playing");
      if (playing) wake();
    });
    onMedia.then(() => {
      const seen = mediaEvents;
      api.mediaNowPlaying().then((all) => { if (mediaEvents === seen) playing = all.some((p) => p.status === "Playing"); }).catch(() => {});
    }).catch(() => {});

    const unsubs: Array<Promise<() => void>> = [
      // Backend idle detection (gamepad thread) — trust it when present.
      // It only knows the pad: someone on the keyboard or mouse is not idle.
      listen("idle", () => {
        const dimAt = readClock() - conf.idle_dim_secs * 1000;
        if (!playing && lastLocal < dimAt) lastActive = Math.min(lastActive, dimAt);
      }),
      listen("active", () => void wake()),
      // While a Steam game is in front the backend forwards no pad input and never goes idle,
      // so nothing above resets our timer. Coming back to the deck is what does.
      api.onAppExited(() => void wake()),
      api.onGuideTap(() => void wake()),
      api.onGuideHold(() => void wake()),
      // Never dim over a movie: MPRIS pushes state changes, no polling (registered above).
      onMedia,
    ];

    // Pad input also resets the timer (keyboards/mice are covered by the window listeners).
    const offPad = registerPadWake(wake);
    window.addEventListener("focus", wake);
    window.addEventListener("keydown", onWindowKey, true);
    window.addEventListener("pointerdown", onWindowPress, true);
    window.addEventListener("mousedown", onWindowMouseDown, true);
    window.addEventListener("click", onWindowClick, true);
    window.addEventListener("pointermove", onWindowPointer, true);
    window.addEventListener("wheel", onWindowWheel, true);

    const timer = setInterval(tick, 1000);
    return () => {
      clearInterval(timer);
      setPowerSave(false);
      offPad();
      window.removeEventListener("focus", wake);
      window.removeEventListener("keydown", onWindowKey, true);
      window.removeEventListener("pointerdown", onWindowPress, true);
      window.removeEventListener("mousedown", onWindowMouseDown, true);
      window.removeEventListener("click", onWindowClick, true);
      window.removeEventListener("pointermove", onWindowPointer, true);
      window.removeEventListener("wheel", onWindowWheel, true);
      for (const u of unsubs) u.then((f) => f()).catch(() => {});
    };
  });
</script>

{#if stage !== "off"}
  <div
    class="saver s-{stage}"
    class:reduced
    style="--sv-accent: {accent}"
    aria-hidden="true"
    data-testid="screensaver"
  ></div>
  {#if stage === "blank"}
    <div class="sv-clock" style="left: {clockPos.x}vw; top: {clockPos.y}vh" aria-hidden="true">{clockText}</div>
  {/if}
{/if}

<style>
  .saver {
    position: fixed;
    inset: 0;
    z-index: 200; /* above every modal/card — the point is covering ALL static pixels */
    background: #000;
    opacity: 0;
    animation: sv-fade 2s ease forwards;
    pointer-events: none; /* input goes to the window listeners; nothing here to click */
  }
  .s-dim {
    --sv-target: 0.82;
  }
  .s-art,
  .s-blank {
    --sv-target: 1;
  }
  @keyframes sv-fade {
    to {
      opacity: var(--sv-target, 0.82);
    }
  }
  /* Stage b: a very dark, slowly drifting accent wash — visibly "alive" so it reads as a
     screensaver rather than a crash, but at ~6% intensity nothing static remains. */
  .s-art::after {
    content: "";
    position: absolute;
    inset: -20%;
    background: radial-gradient(
      42% 42% at 50% 50%,
      color-mix(in srgb, var(--sv-accent) 14%, transparent),
      transparent 70%
    );
    /* One step a second, not a frame per vblank: the deck paints in software, and a smooth
       drift repainted this full-screen wash 60 times a second (a whole core at 4K) for the
       entire art stage. On a wash this soft and dark a 1 s step looks the same. */
    animation: sv-drift 48s steps(48) infinite alternate;
  }
  .reduced.s-art::after {
    animation: none; /* prefers-reduced-motion: static wash, still covers the pixels */
  }
  @keyframes sv-drift {
    from {
      transform: translate(-8%, -6%) scale(1);
    }
    to {
      transform: translate(8%, 6%) scale(1.15);
    }
  }
  /* Idle power save: freeze every animation on the page (the Waves wallpaper drifts forever
     otherwise, repainting every vblank under the veil). The veil itself is exempt so its
     2 s fade-in still completes, then nothing on screen changes but the minute clock. */
  :global(:root[data-power-save] *:not(.saver)),
  :global(:root[data-power-save] *:not(.saver)::before),
  :global(:root[data-power-save] *:not(.saver)::after) {
    animation-play-state: paused !important;
  }
  .sv-clock {
    position: fixed;
    z-index: 201;
    color: #9aa7b8;
    font-size: 2.2vmin;
    font-variant-numeric: tabular-nums;
    letter-spacing: 0.08em;
    opacity: 0.55;
    pointer-events: none;
    user-select: none;
  }
</style>
