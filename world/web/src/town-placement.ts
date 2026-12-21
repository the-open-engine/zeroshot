/**
 * Where each town sits on the regional map. Towns settle one at a time like a spanning tree: next is the town most
 * strongly tied to a settled one, oldest repository first, and it settles beside the town it is most tied to, with a
 * highway between them that crosses no other. Tie strength comes in the server's road grades, so a reference more or
 * less changes nothing, and a new repository joins at the edge without moving the towns already there.
 */
import { compareTownIds, type TownId, factoryById } from './repository-bindings.js';
import type { Factory, Relation } from './factory-types.js';
import { pairKey } from './layout/roads.js';
import { endpointTownId } from './road-relations.js';

type Cell = [number, number];
interface Tie { sub: boolean; grade: number; mutual: boolean }
type Ties = Map<TownId, Map<TownId, Tie>>;

export interface TownCells {
  cells: Map<TownId, { gx: number; gy: number }>;
  /** The town each town was settled beside. Its highway runs there. */
  anchors: Map<TownId, TownId>;
  /** Pairs of towns (`pairKey`) with a highway on the ground: each town and its anchor, and submodules that run clear. */
  roads: Set<string>;
  nextGx: number;
  midGy: number;
}

interface Settled {
  cells: Map<TownId, Cell>;
  anchors: Map<TownId, TownId>;
  /** Highways already settled, as cell pairs, which a new one must not cross. */
  links: [Cell, Cell][];
  roads: Set<string>;
}


/** A link that has to cross another highway or pass over a town costs more than any honest placement. */
const BLOCKED = 1000;
/** How far from the town it is tied to a town may be settled when the cells next to it are taken. */
const RINGS = 4;
/** What sitting right next to a town it is not tied to costs: more than settling a ring further out. */
const STRANGER = 3;
/** What a cell costs for each submodule road it would leave off the ground because that road could not run clear. */
const SUBMODULE_OFF = 4;

/**
 * How strongly two towns are tied, read from the road the server grades between them (submodule, paved from 15
 * references, gravel from 4, dirt below), one step more when each repository references the other. A one-way dirt tie
 * is a mention: it can settle a town that has nothing stronger, and otherwise pulls nothing, so a passing mention or a
 * reference more or less leaves the map as it is.
 */
export function tieStrength(t: Tie) {
  return (t.sub ? 8 : 0) + t.grade * 2 + (t.mutual ? 1 : 0);
}

function foundedAt(f: Factory) {
  const t = Date.parse(f.settlement?.firstAt ?? '');
  return Number.isFinite(t) ? t : Number.MAX_SAFE_INTEGER;
}

function byFounding(factories: Factory[]) {
  return (a: TownId, b: TownId) => (foundedAt(factoryById(factories, a)) - foundedAt(factoryById(factories, b)))
    || compareTownIds(a, b);
}

/** The server's grade, for relations that arrive without one. */
const roadGrade = (w: number) => (w >= 15 ? 2 : w >= 4 ? 1 : 0);

/** Several relations between the same two repositories make one tie, as strong as the strongest of them. */
function mergeTie(prev: Tie | undefined, r: Relation): Tie {
  return {
    sub: Boolean(prev?.sub || r.submodule),
    grade: Math.max(prev?.grade ?? 0, r.grade ?? roadGrade(r.weight || 1)),
    mutual: Boolean(prev?.mutual || r.mutual),
  };
}

function tieGraph(projectTowns: TownId[], rels: Relation[], factories: Factory[]): Ties {
  const ties: Ties = new Map(projectTowns.map(townId => [townId, new Map<TownId, Tie>()]));
  for (const r of rels) {
    const a = endpointTownId(factories, r, 'from');
    const b = endpointTownId(factories, r, 'to');
    if (!ties.has(a) || !ties.has(b) || a === b) continue;
    for (const [x, y] of [[a, b], [b, a]]) ties.get(x)!.set(y, mergeTie(ties.get(x)!.get(y), r));
  }
  return ties;
}

/** Groups of towns tied to each other, each in founding order, oldest group first. */
function tiedGroups(order: TownId[], ties: Ties) {
  const seen = new Set<TownId>();
  const groups: TownId[][] = [];
  for (const start of order) {
    if (seen.has(start)) continue;
    const group = [start];
    seen.add(start);
    for (let i = 0; i < group.length; i++) {
      for (const nb of ties.get(group[i])!.keys()) if (!seen.has(nb)) { seen.add(nb); group.push(nb); }
    }
    groups.push(group.sort((a, b) => order.indexOf(a) - order.indexOf(b)));
  }
  return groups;
}

const cellKey = (c: Cell) => `${c[0]},${c[1]}`;
const cellKeyOf = (s: Settled, townId: TownId) => cellKey(s.cells.get(townId)!);

/** Cells at Chebyshev distance `ring`, straight neighbours before diagonal ones, in a fixed order. */
function ringCells(ring: number): Cell[] {
  const out: Cell[] = [];
  for (let dy = -ring; dy <= ring; dy++) {
    for (let dx = -ring; dx <= ring; dx++) if (Math.max(Math.abs(dx), Math.abs(dy)) === ring) out.push([dx, dy]);
  }
  return out.sort((a, b) => (Math.abs(a[0]) + Math.abs(a[1])) - (Math.abs(b[0]) + Math.abs(b[1])));
}

function cross(a: Cell, b: Cell, c: Cell, d: Cell) {
  const side = (p: Cell, q: Cell, r: Cell) => Math.sign((q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]));
  return side(a, b, c) * side(a, b, d) < 0 && side(c, d, a) * side(c, d, b) < 0;
}

function passDistance(p: Cell, a: Cell, b: Cell) {
  const dx = b[0] - a[0], dy = b[1] - a[1];
  const u = Math.max(0, Math.min(1, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy || 1)));
  return Math.hypot(p[0] - a[0] - dx * u, p[1] - a[1] - dy * u);
}

/** A highway from `cell` to `to` would cross a settled one or run over a town, or `cell` itself sits on a highway. */
function linkBlocked(s: Settled, cell: Cell, to: Cell) {
  const shares = (p: Cell) => cellKey(p) === cellKey(cell) || cellKey(p) === cellKey(to);
  if (s.links.some(([a, b]) => !shares(a) && !shares(b) && cross(cell, to, a, b))) return true;
  const ends = (p: Cell) => cellKey(p) === cellKey(cell);
  if (s.links.some(([a, b]) => !ends(a) && !ends(b) && passDistance(cell, a, b) < 0.45)) return true;
  for (const c of s.cells.values()) if (!shares(c) && passDistance(c, cell, to) < 0.45) return true;
  return false;
}

function centroid(cells: Map<TownId, Cell>): Cell {
  let x = 0, y = 0;
  for (const c of cells.values()) { x += c[0]; y += c[1]; }
  return [x / cells.size, y / cells.size];
}

/** Strength picks the anchor. Among the cells beside it every real tie pulls alike, and mentions do not pull. */
function tiePull(s: Settled, cell: Cell, anchorCell: Cell, placedTies: [TownId, Tie][]) {
  let cost = 0;
  for (const [p, t] of placedTies) {
    if (tieStrength(t) === 0 && cellKeyOf(s, p) !== cellKey(anchorCell)) continue;
    const c = s.cells.get(p)!;
    cost += (t.sub ? 3 : 1) * Math.hypot(cell[0] - c[0], cell[1] - c[1]);
  }
  return cost;
}

/** Keep a step from towns it is not really tied to, so the cells around each town stay free for its own kin. */
function strangerCost(s: Settled, cell: Cell, anchorCell: Cell, placedTies: [TownId, Tie][]) {
  const kin = new Set(placedTies.filter(([p, t]) => tieStrength(t) > 0 || cellKeyOf(s, p) === cellKey(anchorCell)).map(([p]) => p));
  let cost = 0;
  for (const [town, c] of s.cells) {
    if (!kin.has(town) && Math.max(Math.abs(c[0] - cell[0]), Math.abs(c[1] - cell[1])) === 1) cost += STRANGER;
  }
  return cost;
}

/** Stay compact on screen: the isometric view turns grid rows and columns into diagonals. */
function spread(s: Settled, cell: Cell) {
  const mean = centroid(s.cells);
  const dx = cell[0] - mean[0], dy = cell[1] - mean[1];
  return 0.22 * Math.hypot((dx - dy) * 1.1, dx + dy);
}

/** Submodule roads are built too where they run clear, so prefer a cell that leaves them room. */
function submodulesOff(s: Settled, cell: Cell, anchorCell: Cell, placedTies: [TownId, Tie][]) {
  const off = placedTies.filter(([p, t]) => t.sub && cellKeyOf(s, p) !== cellKey(anchorCell) && linkBlocked(s, cell, s.cells.get(p)!));
  return off.length * SUBMODULE_OFF;
}

function cellCost(s: Settled, cell: Cell, anchorCell: Cell, placedTies: [TownId, Tie][]) {
  const cost = tiePull(s, cell, anchorCell, placedTies) + strangerCost(s, cell, anchorCell, placedTies)
    + spread(s, cell) + submodulesOff(s, cell, anchorCell, placedTies);
  return linkBlocked(s, cell, anchorCell) ? cost + BLOCKED : cost;
}

/**
 * The cheapest free cell in the nearest ring around the anchor that has a clear highway to it, or, accepting a blocked
 * one, the cheapest free cell in the nearest ring with any free cell at all.
 */
function settleCell(s: Settled, anchorCell: Cell, placedTies: [TownId, Tie][], acceptBlocked = false) {
  const used = new Set([...s.cells.values()].map(cellKey));
  for (let ring = 1; ring <= RINGS || acceptBlocked; ring++) {
    let best = null as { cell: Cell; cost: number } | null;
    for (const [dx, dy] of ringCells(ring)) {
      const cell: Cell = [anchorCell[0] + dx, anchorCell[1] + dy];
      if (used.has(cellKey(cell))) continue;
      const cost = cellCost(s, cell, anchorCell, placedTies);
      if ((acceptBlocked || cost < BLOCKED) && (!best || cost < best.cost - 1e-9)) best = { cell, cost };
    }
    if (best) return best.cell;
  }
  return null;
}

/**
 * Beside the most-tied settled town (older first) where a clear highway fits, and only if no tied town has room for
 * one, across another highway.
 */
function settleBeside(s: Settled, placedTies: [TownId, Tie][], older: (a: TownId, b: TownId) => number) {
  const ranked = placedTies.slice().sort(([a, ta], [b, tb]) => (tieStrength(tb) - tieStrength(ta)) || older(a, b)).map(([p]) => p);
  for (const anchor of ranked) {
    const cell = settleCell(s, s.cells.get(anchor)!, placedTies);
    if (cell) return { anchor, cell };
  }
  return { anchor: ranked[0], cell: settleCell(s, s.cells.get(ranked[0])!, placedTies, true)! };
}

/** Index of the pending town most strongly tied to a settled one; `pending` is in founding order, so the oldest wins ties. */
function nextToSettle(pending: TownId[], ties: Ties, s: Settled) {
  let best = 0, bestStrength = -1;
  pending.forEach((u, i) => {
    let strength = -1;
    for (const [p, t] of ties.get(u)!) if (s.cells.has(p)) strength = Math.max(strength, tieStrength(t));
    if (strength > bestStrength) { best = i; bestStrength = strength; }
  });
  return best;
}

/**
 * Settle one group like a spanning tree grown from its oldest town: next is the town most strongly tied to a settled
 * one (oldest first on equal ties), beside the settled town it is most tied to (older first). Real dependencies form
 * the skeleton and towns held only by mentions settle last at the edge, where a new mention cannot push others aside.
 */
function settleGroup(group: TownId[], ties: Ties, older: (a: TownId, b: TownId) => number): Settled {
  const s: Settled = { cells: new Map([[group[0], [0, 0]]]), anchors: new Map(), links: [], roads: new Set() };
  const pending = group.slice(1);
  while (pending.length) {
    const townId = pending.splice(nextToSettle(pending, ties, s), 1)[0];
    // The group is connected, so the most strongly tied pending town always has a settled tie.
    const placedTies = [...ties.get(townId)!].filter(([p]) => s.cells.has(p));
    const { anchor, cell } = settleBeside(s, placedTies, older);
    s.cells.set(townId, cell);
    s.anchors.set(townId, anchor);
    s.links.push([cell, s.cells.get(anchor)!]);
    s.roads.add(pairKey(townId, anchor));
    // A submodule road is built as well wherever it runs clear of every other highway and town.
    for (const [p, t] of placedTies) {
      if (p === anchor || !t.sub || linkBlocked(s, cell, s.cells.get(p)!)) continue;
      s.links.push([cell, s.cells.get(p)!]);
      s.roads.add(pairKey(townId, p));
    }
  }
  return s;
}

/** Unconnected repositories keep a predictable row and column on the regional map, oldest first. */
function placeGrid(group: TownId[], cells: TownCells['cells'], startX: number, midY: number) {
  if (!group.length) return startX;
  const columns = Math.ceil(Math.sqrt(group.length));
  const firstRow = Math.max(0, Math.round(midY - (Math.ceil(group.length / columns) - 1) / 2));
  group.forEach((townId, i) => cells.set(townId, { gx: startX + i % columns, gy: firstRow + Math.floor(i / columns) }));
  return startX + columns;
}

/** Settle tied groups side by side, oldest group at the origin, then grid the loners after them. */
function placeTowns(towns: TownId[], ties: Ties, older: (a: TownId, b: TownId) => number) {
  const cells: TownCells['cells'] = new Map();
  const anchors = new Map<TownId, TownId>();
  const roads = new Set<string>();
  const links: [Cell, Cell][] = [];
  const groups = tiedGroups(towns.slice().sort(older), ties);
  let cursor = 0, first = true;
  let minY = 0, maxY = 0;
  // The oldest group keeps its oldest town at the origin, so growth at its edges never shifts what is there.
  for (const group of groups.filter(g => g.length >= 2)) {
    const s = settleGroup(group, ties, older);
    const xs = [...s.cells.values()].map(c => c[0]);
    const shift = first ? 0 : cursor - Math.min(...xs);
    first = false;
    for (const [townId, [x, y]] of s.cells) {
      cells.set(townId, { gx: x + shift, gy: y });
      minY = Math.min(minY, y); maxY = Math.max(maxY, y);
    }
    for (const [a, b] of s.links) links.push([[a[0] + shift, a[1]], [b[0] + shift, b[1]]]);
    for (const [townId, a] of s.anchors) anchors.set(townId, a);
    for (const road of s.roads) roads.add(road);
    cursor = Math.max(...xs) + shift + 2;
  }
  const loners = groups.filter(g => g.length === 1).map(g => g[0]);
  const nextGx = placeGrid(loners, cells, cursor, (minY + maxY) / 2);
  return { cells, anchors, roads, links, nextGx, minY, maxY };
}

/**
 * Repositories the server discovered from agent activity (`auto`) come and go with that activity, so they never move a
 * configured target: they settle afterwards, beside the town they are most tied to in a free cell, or in their own
 * grid past every configured town.
 */
function settleAround(base: ReturnType<typeof placeTowns>, autos: TownId[], ties: Ties, older: (a: TownId, b: TownId) => number) {
  const s: Settled = {
    cells: new Map([...base.cells].map(([townId, c]) => [townId, [c.gx, c.gy] as Cell])),
    anchors: base.anchors, links: base.links, roads: base.roads,
  };
  const pending = autos.slice().sort(older);
  while (pending.length) {
    const i = nextToSettle(pending, ties, s);
    const placedTies = [...ties.get(pending[i])!].filter(([p]) => s.cells.has(p));
    // Nothing left is tied to a settled town: the rest settle among themselves.
    if (!placedTies.length) break;
    const townId = pending.splice(i, 1)[0];
    const { anchor, cell } = settleBeside(s, placedTies, older);
    s.cells.set(townId, cell);
    s.anchors.set(townId, anchor);
    s.links.push([cell, s.cells.get(anchor)!]);
    s.roads.add(pairKey(townId, anchor));
  }
  const cells: TownCells['cells'] = new Map([...s.cells].map(([townId, [gx, gy]]) => [townId, { gx, gy }]));
  let nextGx = Math.max(base.nextGx, ...[...cells.values()].map(c => c.gx + 1));
  if (pending.length) {
    // Past every settled town, so these never land on one; `placeTowns` starts its first group at x = 0.
    const own = new Set(pending);
    const restTies: Ties = new Map(pending.map(townId => [townId, new Map([...ties.get(townId)!].filter(([p]) => own.has(p)))]));
    const rest = placeTowns(pending, restTies, older);
    const xs = [...rest.cells.values()].map(c => c.gx);
    const shift = nextGx + 1 - Math.min(...xs);
    for (const [townId, c] of rest.cells) cells.set(townId, { gx: c.gx + shift, gy: c.gy });
    for (const [townId, a] of rest.anchors) s.anchors.set(townId, a);
    for (const road of rest.roads) s.roads.add(road);
    nextGx = Math.max(...[...cells.values()].map(c => c.gx + 1));
  }
  return { cells, anchors: s.anchors, roads: s.roads, nextGx };
}

/**
 * Pure: the same towns, founding dates and road grades always give the same cells. Configured targets are placed from
 * their own ties alone, so auto-discovered repositories arriving or leaving never move them.
 */
export function placeSettlementCells(projectTowns: TownId[], visRels: Relation[], factories: Factory[]): TownCells {
  const older = byFounding(factories);
  const towns = [...new Set(projectTowns)];
  const isAuto = (townId: TownId) => Boolean(factoryById(factories, townId)?.auto);
  const configured = towns.filter(townId => !isAuto(townId));
  const autos = towns.filter(isAuto);
  const base = placeTowns(configured, tieGraph(configured, visRels, factories), older);
  const midGy = Math.floor((base.minY + base.maxY) / 2);
  if (!autos.length) return { cells: base.cells, anchors: base.anchors, roads: base.roads, nextGx: base.nextGx, midGy };
  const placed = settleAround(base, autos, tieGraph(towns, visRels, factories), older);
  return { ...placed, midGy };
}
