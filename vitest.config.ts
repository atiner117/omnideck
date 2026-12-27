import { defineConfig } from "vitest/config";
import { svelte } from "@sveltejs/vite-plugin-svelte";

// Minimal, standalone vitest config (not the SvelteKit vite.config). Most of the suite is
// pure TypeScript logic extracted from the page; the Svelte plugin is here only so rune
// modules (`*.svelte.ts`, e.g. medianav) compile and their state logic can be tested in node.
// Add `environment: "jsdom"` here when component tests arrive.
export default defineConfig({
  plugins: [svelte()],
  test: {
    include: ["src/**/*.test.ts"],
    environment: "node",
  },
});
