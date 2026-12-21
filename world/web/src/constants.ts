/** Static palettes, icons, presets, and data-driven registries for zeroshot-world. */

export const ICONS = {
  play: '<svg viewBox="0 0 12 12" fill="currentColor" aria-hidden="true"><path d="M3.1 1.7a.6.6 0 0 1 .9-.52l6.6 3.8a.6.6 0 0 1 0 1.04l-6.6 3.8a.6.6 0 0 1-.9-.52V1.7Z"/></svg>',
  pause: '<svg viewBox="0 0 12 12" fill="currentColor" aria-hidden="true"><rect x="2.2" y="1.8" width="2.6" height="8.4" rx=".8"/><rect x="7.2" y="1.8" width="2.6" height="8.4" rx=".8"/></svg>',
  more: '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true"><circle cx="3.2" cy="8" r="1.35"/><circle cx="8" cy="8" r="1.35"/><circle cx="12.8" cy="8" r="1.35"/></svg>',
};

export const TONE: Record<string, string> = {
  ok: '#1f8a52',
  warn: '#b87a14',
  bad: '#c0392b',
  idle: '#88909e',
  meta: '#6c4bc4',
  beam: '#1982a8',
};

export const PALETTES = {
  roofs: ['#b2513a', '#3c7a89', '#ba862c', '#4c8452', '#9e4b6a', '#4b7096'],
  districtRoofs: ['#9e6745', '#587b88', '#a38044', '#5c815a', '#8c5e69', '#6e728b', '#967152', '#527e74'],
  tunics: ['#e9c46a', '#7fc8f8', '#f4a261', '#b8e986', '#e5989b', '#cdb4db'],
  stepTunics: ['#d9a246', '#c9764a', '#6d9b64', '#b8834a', '#a86b7a'],
  verifierTunics: ['#5688b5', '#4b8a8e', '#6d7fa8', '#487996'],
  metaTunics: ['#8366cc', '#677ec2', '#956eb8'],
  hairTones: ['#3b2c20', '#5a402c', '#2d2825', '#785738', '#4d3a2b'],
  catColors: ['#3b8ec4', '#2e9e66', '#d48d2a', '#8c65c9', '#c95c52', '#2f969a', '#b36b8c', '#6a8e3d'],
};

export const SETTLEMENT_ARCH: Record<string, { walls: string[]; plinth: string; accent: string }> = {
  foundry: { walls: ['#c99c7c', '#c7896d', '#bc7f66'], plinth: '#7e7a74', accent: '#5a5652' },
  atelier: { walls: ['#dfd3b8', '#e7dec8', '#ede6d6'], plinth: '#b2aa9a', accent: '#6c8f99' },
  guildhall: { walls: ['#caa87c', '#d9c9a8', '#ded6c4'], plinth: '#969082', accent: '#7a5a38' },
  archive: { walls: ['#d6cbb3', '#e2dbcb', '#ebe5d8'], plinth: '#a49f94', accent: '#5e847b' },
  citadel: { walls: ['#c9ad86', '#d3cdc0', '#dbd7cb'], plinth: '#8b877d', accent: '#6a6e77' },
};

export const TL_SPEEDS = [0.5, 1, 2, 4];

export const TL_WINDOWS = [
  { days: 1, label: 'Last 24 hours', short: '24h' },
  { days: 7, label: 'Last week', short: '1W' },
  { days: 30, label: 'Last month', short: '1M' },
  { days: 365, label: 'Last year', short: '1Y' },
  { days: 0, label: 'All time', short: 'All' },
];

export const VITALITY_DEAD_DAYS = 180;
export const EXT_IDLE_COOLDOWN_MS = 12 * 60 * 1000;

export const LABEL_CONFIG = {
  zoom: { spotlight: 0.4, detail: 1.15, village: 1.25 },
  prio: { pinned: 100, town: 80, alert: 65, active: 50, meta: 40, detail: 20 },
  nudges: [[0, 0], [0, -18], [0, 18], [-22, 0], [22, 0], [0, -28], [0, 28]],
  /** A town label or one above it moves this much further before it is hidden: a wide town label with PR badges clears a collision icon beneath it. */
  farNudges: [[0, -40], [0, 40]],
};

export const ROAD_GRADES: Record<number, { label: string; color: string; activeColor: string }> = {
  3: { label: 'Git submodule', color: '#475776', activeColor: '#3f5378' },
  2: { label: 'Stone highway', color: '#a89672', activeColor: '#8d7a55' },
  1: { label: 'Trade road', color: '#c4ab7c', activeColor: '#a28958' },
  0: { label: 'Footpath', color: '#b4a37c', activeColor: '#8e7d5a' },
};
