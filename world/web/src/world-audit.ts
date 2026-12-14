/** Replay the app's snapshot and layout code at absolute times, retaining its layout cache. */
import type { WorldSnapshot } from './types.js';
import type { World } from './world-types.js';
import { createPrefStore, createStore } from './store.js';
import { applyStatusPayload } from './snapshot-state.js';
import { createWorldReplay } from './layout/world.js';
import { timelineExtent } from './timeline-state.js';
import { positionLifetime, positionTowns, worldPositions, type WorldPosition } from './world-positions.js';

export interface AuditOptions { from?: number; to?: number; steps?: number; layout?: import('./village-layouts').VillageLayoutId; villages?: import('./world-types').AppState['villageTrees'] }
interface TownState { commits: number; folders: Record<string, number>; work: WorldPosition[]; camp: number; bench: number }
interface WorkChange { occupants?: [number, number]; added: string[]; removed: string[]; moved: string[] }
export interface TownChange {
  town: string;
  commits: number;
  folders: string[];
  sites: WorkChange;
  camp: WorkChange;
  carts: WorkChange;
  bench: WorkChange;
}
export interface LastingMove {
  id: string;
  kind: WorldPosition['kind'];
  from: { x: number; y: number };
  to: { x: number; y: number };
  towns: string[];
  withoutCommit: boolean;
}
export interface AuditStep {
  at: string;
  positions: WorldPosition[];
  moves: LastingMove[];
  changes: TownChange[];
}
const moved = (a: WorldPosition, b: WorldPosition) => Math.hypot(a.x - b.x, a.y - b.y) > 1e-7;

function townStates(world: World, positions: WorldPosition[]) {
  const towns = new Map<string, TownState>();
  for (const c of world.compounds) {
    const town = c.townId;
    towns.set(town, { commits: c.snap.totalCommits,
      folders: Object.fromEntries(Object.entries(c.snap.folders).map(([name, f]) => [name, f.commits])), work: [], camp: (c.camp?.seats.length ?? 0) + c.sites.reduce((n, site) => n + (site.camp?.seats.length ?? 0), 0),
      bench: c.extBench?.allIdle.length ?? 0 });
  }
  for (const p of positions) {
    if (positionLifetime[p.kind] === 'passing') {
      for (const town of positionTowns(p)) towns.get(town)?.work.push(p);
    }
  }
  return towns;
}

function workChanges(before: WorldPosition[], after: WorldPosition[], kind: WorldPosition['kind']): WorkChange {
  const a = new Map(before.filter(p => p.kind === kind).map(p => [p.id, p]));
  const b = new Map(after.filter(p => p.kind === kind).map(p => [p.id, p]));
  return {
    added: [...b.keys()].filter(id => !a.has(id)),
    removed: [...a.keys()].filter(id => !b.has(id)),
    moved: [...b.values()].filter(p => a.has(p.id) && moved(a.get(p.id)!, p)).map(p => p.id),
  };
}

function townChanges(before: Map<string, TownState>, after: Map<string, TownState>): TownChange[] {
  return [...new Set([...before.keys(), ...after.keys()])].map(town => {
    const empty: TownState = { commits: 0, folders: {}, work: [], camp: 0, bench: 0 };
    const a = before.get(town) ?? empty, b = after.get(town) ?? empty;
    return { town, commits: b.commits - a.commits,
      folders: [...new Set([...Object.keys(a.folders), ...Object.keys(b.folders)])]
        .filter(name => a.folders[name] !== b.folders[name]),
      sites: workChanges(a.work, b.work, 'site'), camp: { ...workChanges(a.work, b.work, 'camp'), occupants: [a.camp, b.camp] },
      carts: workChanges(a.work, b.work, 'cart'), bench: { ...workChanges(a.work, b.work, 'bench'), occupants: [a.bench, b.bench] } };
  });
}

/** A commit in another town never excuses a move here. Shared roads may respond to either endpoint. */
export function lastingMoves(before: WorldPosition[], after: WorldPosition[], changes: TownChange[]): LastingMove[] {
  const previous = new Map(before.map(p => [p.id, p]));
  const committed = new Set(changes.filter(c => c.commits > 0).map(c => c.town));
  return after.flatMap(p => {
    const old = previous.get(p.id);
    if (!old || positionLifetime[p.kind] !== 'lasting' || !moved(old, p)) return [];
    const towns = positionTowns(p);
    return [{ id: p.id, kind: p.kind, from: { x: old.x, y: old.y }, to: { x: p.x, y: p.y }, towns,
      withoutCommit: !towns.some(town => committed.has(town)) }];
  });
}

function auditWindow(snapshot: WorldSnapshot, span: ReturnType<typeof timelineExtent>, options: AuditOptions) {
  const to = options.to ?? (snapshot.at ? Date.parse(snapshot.at) : span?.maxT);
  const from = options.from ?? span?.minT ?? to;
  const steps = options.steps ?? 60;
  if (from == null || to == null) {
    throw new Error('Supply --from and --to when the snapshot has no dated history or at timestamp');
  }
  validateWindow(from, to, steps);
  return { from, to, steps };
}

function validateWindow(from: number, to: number, steps: number) {
  if (!Number.isFinite(from) || !Number.isFinite(to)) throw new Error('Window timestamps must be finite');
  if (from > to) throw new Error('--from must be at or before --to');
  if (!Number.isSafeInteger(steps) || steps < 2) throw new Error('--steps must be an integer of at least 2');
}

/** Standalone snapshot player. Index a private copy once, then sample without any host, DOM or clock. */
export function replaySnapshot(snapshot: WorldSnapshot, options: AuditOptions = {}) {
  const state = createStore(createPrefStore(null), { localActions: false, recording: false, chat: false });
  applyStatusPayload(state, structuredClone(snapshot));
  state.villageLayout = options.layout ?? 'folders';
  state.villageTrees = options.villages;
  return { at: createWorldReplay(state), extent: timelineExtent(state) };
}

/** Yields one step at a time so 720 steps of positions need not be retained in memory. */
export function* auditWorld(snapshot: WorldSnapshot, options: AuditOptions = {}): Generator<AuditStep> {
  const { at: project, extent } = replaySnapshot(snapshot, options);
  const { from, to, steps } = auditWindow(snapshot, extent, options);
  let previous: WorldPosition[] | undefined;
  let towns = new Map<string, TownState>();
  for (let step = 0; step < steps; step++) {
    const epoch = from + (to - from) * step / (steps - 1);
    // Absolute epochs also work for short windows and snapshots without timeline history.
    const world = project(epoch);
    const positions = worldPositions(world);
    const nextTowns = townStates(world, positions);
    const changes = previous ? townChanges(towns, nextTowns) : [];
    const moves = previous ? lastingMoves(previous, positions, changes) : [];
    yield { at: new Date(epoch).toISOString(), positions, moves, changes };
    previous = positions;
    towns = nextTowns;
  }
}
