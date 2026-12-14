/** Pure text, number, and palette lookup formatters. */
import type { Category, CrewMember } from './activity-types.js';
import type { ExternalAgent } from './factory-types.js';
import { PALETTES } from './constants.js';
import { harnessCatalog, harnessStyle } from './harness-catalog';
import { strSeed } from './math.js';

export function harnessDisplayName(h: { id: string; name?: string; label?: string }, fallback: string) {
  return h.name || harnessCatalog().find(d => d.id === h.id.toLowerCase())?.name || h.label || fallback;
}

export function harnessMeta(a: Pick<ExternalAgent, "harness" | "label" | "harnessStyle">) {
  const key = String((a && a.harness) || '').toLowerCase();
  return a.harnessStyle || harnessStyle(key) || {
    name: (a && a.label) || key || 'agent',
    color: '#5f7285',
    cloak: '#425261',
    glow: 'rgba(95,114,133,.24)',
  };
}

export function agentColor(m: CrewMember, meta = false) {
  const s = strSeed(String((m && m.step) || 'agent'));
  if (meta) return PALETTES.metaTunics[s % PALETTES.metaTunics.length];
  const pal = (m && m.graphKind === 'verifier') ? PALETTES.verifierTunics : PALETTES.stepTunics;
  return pal[s % pal.length];
}

export function hairColor(step: string) {
  return PALETTES.hairTones[strSeed('h:' + String(step || '')) % PALETTES.hairTones.length];
}

export function catColor(name: string, list: Category[] | undefined) {
  if (list && list.length) {
    const idx = list.findIndex(c => c.name === name);
    if (idx >= 0) return PALETTES.catColors[idx % PALETTES.catColors.length];
  }
  return PALETTES.catColors[strSeed(String(name || '')) % PALETTES.catColors.length];
}

// toLocaleString builds a new formatter on every call, and hit labels format numbers every frame.
const NUMBER_FORMAT = new Intl.NumberFormat();

export function fmtNum(n: number) {
  return NUMBER_FORMAT.format(Number(n || 0));
}

export function fmtLoc(n: number) {
  const v = Math.max(0, Number(n || 0));
  if (v >= 1e6) return (v / 1e6).toFixed(1).replace(/\.0$/, '') + 'M';
  if (v >= 1e4) return Math.round(v / 1e3) + 'k';
  if (v >= 1e3) return (v / 1e3).toFixed(1).replace(/\.0$/, '') + 'k';
  return String(Math.round(v));
}

export function short(s: unknown, n = 42) {
  const str = String(s || '');
  return str.length > n ? str.slice(0, n - 1) + '…' : str;
}

export function esc(s: unknown) {
  return String(s || '').replace(/[&<>"']/g, c =>
    ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]!));
}

export function workflowName(name: string | undefined) {
  const words = String(name || '').replace(/[-_]+/g, ' ');
  return words.charAt(0).toUpperCase() + words.slice(1);
}

export function stepName(node: string) {
  const words = String(node || '').replace(/^n\d+[_-]/i, '').replace(/[_-]+/g, ' ').trim();
  return words.charAt(0).toUpperCase() + words.slice(1);
}

export function shortenHomePath(path: string | undefined) {
  return String(path || '').replace(/^\/(?:Users|home)\/[^/]+/, '~');
}

export function cleanActionText(a: { text?: string; kind?: string }) {
  let s = String((a && a.text) || '').trim();
  s = s.replace(/^\/bin\/(?:z|ba)?sh\s+-lc\s+["']?/, '').replace(/^(?:[A-Z0-9_]+=\S+\s+)+/, '');
  s = s.replace(/\/(?:Users|home)\/[^/\s]+\/repos\//g, '').replace(/\/(?:Users|home)\/[^/\s]+\//g, '~/');
  return s.replace(/["']$/, '').trim() || (a && a.kind) || '';
}
