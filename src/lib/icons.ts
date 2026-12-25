// Monochrome stroke glyphs (24×24, stroke=currentColor) for chrome: category rail, header
// buttons, power menu. Replaces the emoji set — emoji render inconsistently across fonts
// and clash with the 10-foot look. TileMark handles missing library art. Rendered by Icon.svelte.
export const ICONS = {
  home: '<path d="m3 9.5 9-7 9 7V20a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/><path d="M9 22v-8h6v8"/>',
  games: '<path d="M8 5.5h8c3 0 4.2 2.2 4.8 5l1.1 5.6c.6 3.2-2.3 4.5-4.3 2.4L15 15.7H9l-2.6 2.8c-2 2.1-4.9.8-4.3-2.4l1.1-5.6c.6-2.8 1.8-5 4.8-5Z"/><path d="M5.8 10.7h4M7.8 8.7v4M15 11.8h.01M17.6 9.5h.01"/>',
  video: '<rect x="2" y="4.5" width="20" height="15" rx="3"/><path d="m10 9 5 3-5 3z" fill="currentColor" stroke-width="1.3"/>',
  mark: '<path d="m2 9 10-6 10 6-10 6zM2 15l10 6 10-6"/>',
  star: '<path fill="currentColor" stroke-width="1.2" d="m12 2 3 6.5 7 1-5.1 5 1.3 7-6.2-3.4-6.2 3.4 1.3-7L2 9.5l7-1z"/>',
  cross: '<path d="m6 6 12 12M6 18 18 6"/>',
  play: '<path fill="currentColor" d="M6 4v16l13-8z"/>',
  pause: '<path stroke-width="4" d="M8 5v14M16 5v14"/>',
  previous: '<path d="M5 5v14"/><path fill="currentColor" d="M19 5v14L8 12z"/>',
  next: '<path d="M19 5v14"/><path fill="currentColor" d="M5 5v14l11-7z"/>',
  swap: '<path d="M3 8h17l-4-4M21 16H4l4 4"/>',
  return: '<path d="M20 5v6a4 4 0 0 1-4 4H4m5-5-5 5 5 5"/>',
  square: '<rect x="5" y="5" width="14" height="14" rx="1"/>',
  sliders: '<path d="M3 7h3m6 0h9M3 17h9m6 0h3"/><circle cx="9" cy="7" r="3"/><circle cx="15" cy="17" r="3"/>',
  contrast: '<circle cx="12" cy="12" r="9"/><path fill="currentColor" stroke="none" d="M12 3a9 9 0 0 1 0 18Z"/>',
  type: '<path d="M3 19 9 5l6 14M5 15h8M16 11h6m-3 0v8"/>',
  color: '<path d="M12 2c-3 4-7 9-7 13a7 7 0 0 0 14 0c0-4-4-9-7-13Z"/><path d="M9 15q0 3 3 3"/>',
  bounds: '<path d="M3 9V4h5m8 0h5v5M3 15v5h5m8 0h5v-5"/><rect x="8" y="9" width="8" height="6" rx="1"/>',
  waves: '<path d="M2 9q5-5 10 0t10 0M2 15q5-5 10 0t10 0"/>',
  chevron: '<path d="m9 5 7 7-7 7"/>',
  music: '<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/>',
  apps: '<rect width="7" height="7" x="3" y="3" rx="1.5"/><rect width="7" height="7" x="14" y="3" rx="1.5"/><rect width="7" height="7" x="14" y="14" rx="1.5"/><rect width="7" height="7" x="3" y="14" rx="1.5"/>',
  settings: '<path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z"/><circle cx="12" cy="12" r="3"/>',
  search: '<circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/>',
  plus: '<path d="M5 12h14M12 5v14"/>',
  power: '<path d="M12 2v10"/><path d="M18.4 6.6a9 9 0 1 1-12.77.04"/>',
  exit: '<path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"/><path d="m16 17 5-5-5-5"/><path d="M21 12H9"/>',
  moon: '<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"/>',
  restart: '<path d="M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/>',
  help: '<circle cx="12" cy="12" r="10"/><path d="M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3"/><path d="M12 17h.01"/>',
} as const;

export type IconName = keyof typeof ICONS;
