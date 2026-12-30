// Streaming enhancement choices for web tiles (backend: src-tauri/src/enhance.rs).
import type { App } from "./bindings/App";
import type { Enhancement } from "./bindings/Enhancement";

const MODES: Enhancement[] = ["off", "auto", "nis", "fsr", "sgsr"];

/** Same rule as the backend's `for_tile`: browser tiles only, and not cloud gaming. */
export const canEnhance = (app: Pick<App, "exec">, category: string) =>
  app.exec[0] === "BROWSER" && category !== "games";

export const nextEnhancement = (mode: Enhancement): Enhancement =>
  MODES[(MODES.indexOf(mode) + 1) % MODES.length];

export const enhancementLabel = (mode: Enhancement) =>
  mode === "off" ? "Off" : mode === "auto" ? "Auto" : mode.toUpperCase();
