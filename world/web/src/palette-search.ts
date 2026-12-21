/** Pure, bounded rendering over an in-memory search index. */
export interface SearchEntry {
  id: string;
  section: string;
  label: string;
  detail: string;
  keywords?: string;
  active?: boolean;
  disabled?: string;
  run(): void;
}
export const PALETTE_SECTIONS = ['Collisions', 'Settlements', 'Agents', 'Graph profiles', 'Districts / Folders', 'Queued Issues & Active Runs', 'Commands'];
const normalize = (text: string) => text.normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLowerCase();
const WORD_SEP = /[\s/_:.\-]/;
const isBoundary = (text: string, idx: number) => idx === 0 || WORD_SEP.test(text[idx - 1]);

function scoreSubstring(term: string, text: string): number | null {
  let at = text.indexOf(term);
  if (at < 0) return null;
  let best = -Infinity;
  while (at >= 0) {
    const ws = isBoundary(text, at);
    const val = term.length * 7 + (ws ? 44 : 28) + (at === 0 ? 30 : 0) - at * 0.05;
    if (val > best) best = val;
    if (ws) break;
    at = text.indexOf(term, at + 1);
  }
  return best;
}

function passesQualityGate(len: number, span: number, score: number, ws0: boolean, hits: number) {
  if (len < 3) return true;
  if (span > Math.max(len * 3.5, len + 8)) return false;
  if (score / len < 3.2) return false;
  return ws0 || hits * 2 >= len;
}

function scanSubsequence(term: string, text: string, start: number): number | null {
  const ws0 = isBoundary(text, start);
  let cursor = start + 1, prev = start, score = 1 + (ws0 ? 10 : 0), hits = ws0 ? 1 : 0;
  for (let i = 1; i < term.length; i++) {
    const at = text.indexOf(term[i], cursor);
    if (at < 0) return null;
    const adj = at === prev + 1;
    const ws = WORD_SEP.test(text[at - 1]);
    if (adj || ws) hits++;
    score += 1 + (adj ? 6 : 0) + (ws ? 10 : 0) - (at - cursor) * 0.6;
    prev = at; cursor = at + 1;
  }
  return passesQualityGate(term.length, prev - start + 1, score, ws0, hits) ? score - start * 0.04 : null;
}

function scoreTerm(term: string, text: string): number | null {
  const direct = scoreSubstring(term, text);
  if (direct !== null) return direct;
  let best: number | null = null;
  let pos = text.indexOf(term[0]);
  for (let tries = 0; pos >= 0 && tries < 12; tries++) {
    const val = scanSubsequence(term, text, pos);
    if (val !== null && (best === null || val > best)) best = val;
    pos = text.indexOf(term[0], pos + 1);
  }
  return best;
}

/** Ordered subsequences reward adjacent letters, word starts and exact prefixes while filtering scattered noise. */
export function fuzzyScore(query: string, text: string): number | null {
  const terms = query.split(/\s+/).filter(Boolean);
  if (!terms.length) return 0;
  let total = 0;
  for (const term of terms) {
    const val = scoreTerm(term, text);
    if (val === null) return null;
    total += val;
  }
  return total + (text.startsWith(query) ? 30 : 0);
}

export function createSearchIndex(entries: SearchEntry[]) {
  return entries.map(entry => ({
    entry,
    label: normalize(entry.label),
    text: normalize(`${entry.label} ${entry.detail} ${entry.keywords || ''}`),
  }));
}
export type SearchIndex = ReturnType<typeof createSearchIndex>;
export interface SearchGroup { title: string; entries: SearchEntry[]; total: number }

export function searchPalette(index: SearchIndex, input: string, recent: string[]): SearchGroup[] {
  const query = normalize(input.trim());
  const ranked = index.map(({ entry, label, text }) => {
    if (!query) return { entry, score: 0 };
    const base = fuzzyScore(query, text);
    if (base === null) return { entry, score: null };
    const inLabel = fuzzyScore(query, label);
    return { entry, score: base + (inLabel !== null ? 20 + inLabel * 0.15 : 0) };
  })
    .filter((row): row is { entry: SearchEntry; score: number } => row.score !== null)
    .sort((a, b) => b.score - a.score || Number(!!b.entry.active) - Number(!!a.entry.active));
  const used = new Set<string>();
  const groups: SearchGroup[] = [];
  const add = (title: string, entries: SearchEntry[]) => {
    const available = entries.filter(e => !used.has(e.id));
    if (!available.length) return;
    const shown = available.slice(0, 40);
    shown.forEach(e => used.add(e.id));
    groups.push({ title, entries: shown, total: available.length });
  };
  if (!query) {
    const byId = new Map(index.map(({ entry }) => [entry.id, entry]));
    add('Recent jumps', recent.flatMap(id => byId.get(id) ? [byId.get(id)!] : []));
    add('Active agents', ranked.filter(r => r.entry.section === 'Agents' && r.entry.active).map(r => r.entry));
  }
  for (const section of PALETTE_SECTIONS) add(section, ranked.filter(r => r.entry.section === section).map(r => r.entry));
  if (query) {
    const scores = new Map(ranked.map(row => [row.entry.id, row.score]));
    groups.sort((a, b) => scores.get(b.entries[0].id)! - scores.get(a.entries[0].id)!);
  }
  return groups;
}
