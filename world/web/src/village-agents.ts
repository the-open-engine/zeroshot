import { treeGrouping } from './village-layouts/tree';
import { grouping } from './village-grouping.js';
/** Extract active agent file paths for a compound so unfolded buildings highlight live work. */
import type { Activity } from './activity-types.js';
import type { CompoundVillageFrame, QuarterNode } from './village-model.js';
import type { Compound } from './world-types.js';

export function normalizeRelFile(raw: string | undefined, roots: (string | null | undefined)[]) {
  if (!raw) return '';
  let s = raw.trim().replace(/^(?:read|edit|write|update|patch|file|view)\s*:\s*/i, '');
  for (const r of roots) {
    if (r && s.startsWith(r + '/')) s = s.slice(r.length + 1);
  }
  return s.replace(/^\.\//, '');
}

export function findBestQuarterNode(frame: CompoundVillageFrame | undefined, filePath: string): QuarterNode | undefined {
  if (!frame || !filePath) return undefined;
  const exact = frame.nodes.find(n => n.kind === 'file' && n.path === filePath);
  if (exact) return exact;
  return treeGrouping(frame.parents).deepestHolder(filePath, frame.nodes, n => n.path || undefined);
}

function fileTarget(action: string, roots: (string | null | undefined)[]) {
  let text = action.trim().replace(/^(?:read|edit|write|update|patch|file)\s*:\s*/i, '');
  for (const root of roots) {
    if (root && text.startsWith(root + '/')) text = text.slice(root.length + 1);
  }
  text = text.replace(/^\.\//, '');
  if (!text || text.startsWith('/') || /(?:^|\/)\.\.(?:\/|$)|[\r\n]/.test(text)) return '';
  return text;
}

function recentFileTarget(recent: Activity[] | undefined, roots: (string | null | undefined)[]) {
  for (const a of [...(recent || [])].reverse()) {
    if (!/read|edit|write|patch|file|view|replace/i.test(a.kind)) continue;
    const p = fileTarget(a.text, roots);
    if (p) return p;
  }
  return '';
}

function addAgentPath(map: Map<string, string[]>, path: string, name: string) {
  if (!path) return;
  const list = map.get(path);
  if (!list) map.set(path, [name]);
  else if (!list.includes(name)) list.push(name);
}

function collectExternalFiles(byFile: Map<string, string[]>, comp: Compound, roots: (string | null | undefined)[]) {
  for (const { a } of comp.extWorking) {
    const trail = comp.epochMs == null ? a.file : a.fileTrail?.findLast(s => s[0] <= comp.epochMs!)?.[1];
    addAgentPath(byFile, trail || recentFileTarget(a.recent, [a.checkoutRoot, ...roots]), a.label || a.harness || a.id);
  }
}

export function compoundAgentFiles(comp: Compound) {
  const byFile = new Map<string, string[]>();
  const roots = [comp.f.repoRoot];
  collectExternalFiles(byFile, comp, roots);
  for (const l of comp.pf.lanes || []) {
    for (const m of (l.crew || []).filter(c => c.active)) addAgentPath(byFile, recentFileTarget(m.recent, roots), m.step);
  }
  for (const { e } of comp.exps) addAgentPath(byFile, recentFileTarget(e.recent, roots), e.title);
  return byFile;
}

export function agentsForWard(byFile: Map<string, string[]>, wardPath: string, containment = grouping) {
  if (!byFile.size) return [];
  const names: string[] = [];
  for (const [file, agents] of byFile) {
    if (!containment.contains(wardPath, file)) continue;
    for (const n of agents) if (!names.includes(n)) names.push(n);
  }
  return names;
}
