import { clusterTree } from './clusters';
import { normalizeRelFile } from '../village-agents';
import type { Activity } from '../activity-types';
import { villageLayouts, usesFolderSnapshot, type VillageLayout } from './index';
import type { Factory, Folder, ExternalAgent, Diff } from '../factory-types';
import type { AppState } from '../world-types';
import type { FactoryFrame } from '../layout/types';
import { townIdOf } from '../repository-bindings';
import { folders } from '../village-grouping';
import { descendants, groupPresent, lotLocAt, summarizeLots, treeGroups, treeParents, treeGrouping, type LayoutTree, type TreeGroup, treeAt } from './tree';

// Snapshot refreshes replace factory objects. Only a new atlas or measure
// changes dependency geometry, so cache the projection by immutable tree.
const projections = new WeakMap<LayoutTree, { repo: string; value: ReturnType<typeof projectTree> }>();
function projectTree(source: LayoutTree, definition: VillageLayout, repo: string) {
  const { root, tree } = definition.grouping === 'dependencies'
    ? clusterTree(source, repo) : { root: treeGroups(source), tree: source };
  const parents = treeParents(root);
  // Root leaves are singleton districts, including uncovered root files.
  const groups: TreeGroup[] = [...root.groups, ...root.lots.map((lot, i) => ({
    ward: { ...root.ward, id: -i - 1, path: lot.path, file: lot.path, landmarks: [lot] }, groups: [], lots: [lot],
  }))];
  const districts: Folder[] = groups.map(group => {
    const lots = descendants(group);
    return { name: group.ward.path, loc: lots.reduce((n, l) => n + lotLocAt(l, Infinity), 0), files: lots.length,
      layout: { group, parents, lots, definition, measure: definition.measure } };
  });
  return { folders: districts, layoutTree: tree, layoutDefinition: definition, layoutParents: parents };
}

export function prepareProjection(tree: LayoutTree, definition: VillageLayout, repo: string) {
  const cached = projections.get(tree);
  if (cached?.repo === repo && cached.value.layoutDefinition === definition) return cached.value;
  const value = projectTree(tree, definition, repo);
  projections.set(tree, { repo, value });
  treeAt(value.layoutTree, Infinity);
  return value;
}

interface LayoutStateCache { definition: VillageLayout; trees: (LayoutTree | undefined)[]; factories: Factory[] }
const layoutStates = new WeakMap<Factory[], LayoutStateCache>();

export function layoutState(state: AppState): AppState {
  const definition = villageLayouts[state.villageLayout ?? 'folders'];
  if (state.releaseReplay || usesFolderSnapshot(definition) || !state.villageTrees?.size) return state;
  const raw = state.factories;
  const resolved = raw.map(f => {
    const tree = state.villageTrees?.get(townIdOf(f));
    return tree && (!tree.grouping || tree.grouping === definition.grouping) ? tree : undefined;
  });
  const cached = layoutStates.get(raw);
  if (cached && cached.definition === definition && cached.trees.length === resolved.length
    && cached.trees.every((t, i) => t === resolved[i])) {
    return { ...state, factories: cached.factories };
  }
  const factories = raw.map((f, i) => resolved[i] ? { ...f, ...prepareProjection(resolved[i]!, definition, f.factory) } : f);
  layoutStates.set(raw, { definition, trees: resolved, factories });
  return { ...state, factories };
}

interface FrameMetricsWindow { from: number; until: number; folders: FactoryFrame['folders'] }
const liveMetrics = new WeakMap<LayoutTree, FactoryFrame['folders']>();
const epochMetrics = new WeakMap<LayoutTree, FrameMetricsWindow>();

function cachedFrameFolders(tree: LayoutTree, epochMs: number | null) {
  if (epochMs === null) return liveMetrics.get(tree);
  const cached = epochMetrics.get(tree);
  return cached && epochMs >= cached.from && epochMs < cached.until ? cached.folders : undefined;
}

function computeFrameFolders(f: Factory, epoch: number) {
  const metrics: FactoryFrame['folders'] = {};
  let from = -Infinity, until = Infinity;
  for (const fl of f.folders ?? []) {
    const layout = fl.layout;
    if (!layout) continue;
    const summary = summarizeLots(layout.lots, epoch);
    if (summary.from > from) from = summary.from;
    if (summary.until < until) until = summary.until;
    if (groupPresent(layout.group, epoch)) metrics[fl.name] = { loc: summary.loc, files: summary.alive, commits: summary.commits, fresh: false };
  }
  return { from, until, folders: metrics };
}

export function layoutFrame(f: Factory, frame: FactoryFrame, epochMs: number | null): FactoryFrame {
  if (!f.layoutTree) return frame;
  const hit = cachedFrameFolders(f.layoutTree, epochMs);
  if (hit) return { ...frame, folders: hit };
  const computed = computeFrameFolders(f, epochMs ?? Infinity);
  if (epochMs === null) liveMetrics.set(f.layoutTree, computed.folders);
  else epochMetrics.set(f.layoutTree, computed);
  return { ...frame, folders: computed.folders };
}

function recordedFile(a: ExternalAgent, f: Factory, epoch: number | null) {
  const file = epoch === null ? a.file : a.fileTrail?.findLast(([at]) => at <= epoch)?.[1] ?? (a.observations?.length ? a.file : undefined);
  return file && f.layoutParents?.has(file) ? file : undefined;
}
function recordedFolder(a: ExternalAgent, f: Factory) {
  const path = a.workPath ?? a.folder;
  if (!path) return undefined;
  return f.layoutParents?.has(path) ? path : layoutFolderPath(path, f);
}

/** Map only recorded file evidence. A folder-only observation cannot identify a dependency cluster. */
export function layoutAgent(a: ExternalAgent, f: Factory, epoch: number | null): ExternalAgent {
  if (!f.layoutParents) return a;
  const grouping = treeGrouping(f.layoutParents);
  const known = recordedFile(a, f, epoch);
  const path = known ?? recordedFolder(a, f);
  return { ...a, folder: path ? grouping.topGroup(path) : undefined, workPath: path, file: known };
}

function mapDiff(diff: Diff | null | undefined, f: Factory) {
  if (!diff || !f.layoutParents) return diff;
  const grouping = treeGrouping(f.layoutParents);
  const stats = new Map<string, { name: string; files: number; added: number; deleted: number }>();
  for (const file of diff.topFiles ?? []) {
    if (!f.layoutParents.has(file.path)) continue;
    const name = grouping.topGroup(file.path);
    const s = stats.get(name) ?? { name, files: 0, added: 0, deleted: 0 };
    s.files++; s.added += file.added; s.deleted += file.deleted; stats.set(name, s);
  }
  return { ...diff, folders: [...stats.keys()], folderStats: [...stats.values()] };
}

export function layoutWork(f: Factory): Factory {
  if (!f.layoutTree) return f;
  return { ...f, diff: mapDiff(f.diff, f) ?? undefined,
    lanes: f.lanes?.map(l => ({ ...l, diff: mapDiff(l.diff, f),
      crew: l.crew?.map(m => ({ ...m, folder: evidenceFolder(m.recent, f, m.folder ?? undefined) })) })) };
}

/** Resolve folder-shaped historical paths only when their files have a unique owner. */
export function layoutFolderPath(path: string, f: Factory) {
  if (!f.layoutParents) return path;
  const grouping = treeGrouping(f.layoutParents);
  if (f.layoutParents.has(path)) return grouping.topGroup(path);
  const owners = new Set([...f.layoutParents.keys()].filter(p => folders.contains(path, p)).map(p => grouping.topGroup(p)));
  return owners.size === 1 ? [...owners][0] : undefined;
}

export function layoutFactoryAt(f: Factory, epoch: number | null) {
  if (!f.layoutTree) return f;
  const tree = f.layoutTree;
  if (epoch === null) return { ...f, layoutView: treeAt(tree, Infinity) };
  // Historical interiors are only needed when zoomed in or inspected; avoid rebuilding every tile per replay frame.
  let view: LayoutTree | undefined;
  const out: Factory = { ...f };
  Object.defineProperty(out, 'layoutView', {
    enumerable: false,
    configurable: true,
    get() { return view ??= treeAt(tree, epoch); },
  });
  return out;
}

function evidenceFolder(recent: Activity[] | undefined, f: Factory, fallback?: string) {
  const grouping = treeGrouping(f.layoutParents);
  for (const activity of [...recent ?? []].reverse()) {
    if (!/read|edit|write|patch|file|view|replace/i.test(activity.kind)) continue;
    const file = normalizeRelFile(activity.text, [f.repoRoot]);
    if (f.layoutParents?.has(file)) return grouping.topGroup(file);
  }
  return fallback ? layoutFolderPath(fallback, f) : undefined;
}

export function layoutRun<T extends { recent?: Activity[]; folder?: string }>(run: T, f: Factory): T {
  return f.layoutTree ? { ...run, folder: evidenceFolder(run.recent, f, run.folder) } : run;
}
