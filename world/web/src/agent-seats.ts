/**
 * Where coding agents stand in a town: working ones at the building they work on (`agent-workplaces.ts`), and idle
 * ones on the town's bench. An agent keeps the spot it took for as long as it is there, so agents that come and go never
 * move the others. Seated by their place in a list, a timelapse reshuffled a whole town many times a second.
 */
import { type TownId } from './repository-bindings.js';
import { agentOutcome } from './agent-outcomes';
import type { Expedition, ExternalAgent } from './factory-types.js';
import type { AgentPlacement, CompoundContext, District, Position } from './layout/types.js';
import type { Compound } from './world-types.js';
import { GroundSpace, offset } from './ground-space';
import { strSeed, townCoreR, townFootprintR } from './math.js';
import { AGENT_R, Spots, workplaceOf, type Floor, type Workplace } from './agent-workplaces';
import { districtDoorPoint } from './street-approaches';

/** What seating agents needs to know about their town. */
type SeatContext = Pick<CompoundContext, 'townId' | 'cx' | 'cy' | 'coreR' | 'districtMap' | 'ground' | 'onlyActive' | 'liveMode' | 'snap'> & { maturity: number };

/** The seat each agent took in each place it has been, by agent id then place. Kept from one layout to the next. */
export type SeatMemory = Map<string, Map<string, number>>;

const isActiveState = (s?: string) => s === 'working' || s === 'awaiting_input' || s === 'needs_input';
/** The bench seats in the order they fill, from the middle outwards. */
const BENCH_ORDER = [2, 3, 1, 4, 0, 5];

const byStart = (a: ExternalAgent, b: ExternalAgent) => (a.startedMs ?? 0) - (b.startedMs ?? 0) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);

/**
 * Seats for the agents at one `place`: each takes back the seat it had there, even after a spell on the bench, while it
 * is free, and the rest take the first free seat in `order`, earliest started first. An agent without a free seat gets
 * none.
 */
export function takeSeats(agents: ExternalAgent[], place: string, memory: SeatMemory, order: number[]) {
  const sorted = [...agents].sort(byStart);
  const seats = new Map<string, number>();
  const taken = new Set<number>();
  for (const a of sorted) {
    const had = memory.get(a.id)?.get(place);
    if (had !== undefined && !taken.has(had)) { seats.set(a.id, had); taken.add(had); }
  }
  for (const a of sorted) {
    if (seats.has(a.id)) continue;
    const seat = order.find(k => !taken.has(k));
    if (seat === undefined) continue;
    seats.set(a.id, seat); taken.add(seat);
    memory.set(a.id, (memory.get(a.id) ?? new Map()).set(place, seat));
  }
  return seats;
}

const inOrder = (n: number) => Array.from({ length: n }, (_, k) => k);

/**
 * The ground a town's bench stands on. It is kept whenever the town has agents or runs, whether anyone is sitting on it
 * or not, so the bench coming and going never moves what stands around it.
 */
function benchSpot(ctx: SeatContext) {
  return ctx.ground.place(offset({ x: ctx.cx, y: ctx.cy }, 2.22, ctx.coreR + 2.1), 1.65, 2.22);
}

function buildExtBench(extIdleAll: ExternalAgent[], ctx: SeatContext, memory: SeatMemory, spot: { x: number; y: number }) {
  if (!extIdleAll.length || !ctx.snap.founded) return null;
  const { x: bx, y: by } = spot;
  const place = `${ctx.townId}:bench`;
  let candidates = extIdleAll;
  if (ctx.liveMode && extIdleAll.length > BENCH_ORDER.length && extIdleAll.some(agentOutcome)) {
    // Give new outcomes a visible badge while keeping the other occupied seats when possible.
    candidates = [...extIdleAll].sort((a, b) =>
      (agentOutcome(b)?.at || '').localeCompare(agentOutcome(a)?.at || '')
      || Number(memory.get(b.id)?.has(place) || false) - Number(memory.get(a.id)?.has(place) || false)
      || byStart(a, b)).slice(0, BENCH_ORDER.length);
  }
  const seatsOf = takeSeats(candidates, place, memory, BENCH_ORDER);
  // The bench is always the same length, so agents sitting down or getting up never move it or the others on it.
  const spanA = 2.25, rad = 1.3, last = BENCH_ORDER.length - 1;
  const baseAng = Math.atan2(by - ctx.cy, bx - ctx.cx);
  const at = (u: number) => [bx + Math.cos(baseAng + u * spanA) * rad, by + Math.sin(baseAng + u * spanA) * rad];
  const pts = [at(-0.5 - 0.16 / spanA), ...inOrder(BENCH_ORDER.length).map(k => at(k / last - 0.5)), at(0.5 + 0.16 / spanA)];
  const seats: AgentPlacement[] = extIdleAll.filter(a => seatsOf.has(a.id)).map(a => {
    const [sx, sy] = at(seatsOf.get(a.id)! / last - 0.5);
    return { a, townId: ctx.townId, x: sx, y: sy, seed: strSeed(a.id) % 100 };
  });
  return {
    townId: ctx.townId, x: bx, y: by, pts, seats,
    postX: bx + Math.cos(baseAng + Math.PI * 0.55) * 0.78,
    postY: by + Math.sin(baseAng + Math.PI * 0.55) * 0.78,
    allIdle: extIdleAll, overflow: Math.max(0, extIdleAll.length - seats.length),
  };
}

/**
 * Stand each working agent at its building. An agent goes back to the spot it had there while that is free; only then do
 * newcomers take the first free spot, so nobody is pushed aside by an agent arriving or leaving.
 */
type Job = { a: ExternalAgent; w: Workplace };

/** The first spot round `w` nobody stands on yet, and its number. */
function freeSpot(spots: Spots, w: Workplace, placed: GroundSpace) {
  for (let k = 0, p = spots.get(w, 0); p; p = spots.get(w, ++k)) if (placed.clear(p, AGENT_R)) return { k, p };
  return undefined;
}

/**
 * Where each agent stands: first everyone whose spot at its workplace is remembered and free takes it back, so nobody
 * moves when another comes or goes; then the rest take the first free spot, or free ground nearby when all are taken.
 */
function claimSpots(jobs: Job[], spots: Spots, memory: SeatMemory, townId: TownId) {
  const placed = new GroundSpace();
  const at = new Map<string, Position>();
  const take = ({ a, w }: Job, k: number, p: Position) => {
    placed.add({ ...p, r: AGENT_R });
    at.set(a.id, p);
    memory.set(a.id, (memory.get(a.id) ?? new Map()).set(`${townId}:${w.key}`, k));
  };
  for (const job of jobs) {
    const had = memory.get(job.a.id)?.get(`${townId}:${job.w.key}`);
    const p = had === undefined ? undefined : spots.get(job.w, had);
    if (p && placed.clear(p, AGENT_R)) take(job, had!, p);
  }
  for (const job of jobs.filter(j => !at.has(j.a.id))) {
    const free = freeSpot(spots, job.w, placed);
    if (free) take(job, free.k, free.p);
    else { const p = spots.overflow(job.w, placed); placed.add({ ...p, r: AGENT_R }); at.set(job.a.id, p); }
  }
  return at;
}

function placeWorkers(working: ExternalAgent[], ctx: SeatContext, memory: SeatMemory, floor: Floor) {
  const square: Workplace = { key: '', x: ctx.cx, y: ctx.cy, rx: 0, ry: 0, pad: townFootprintR(ctx.maturity), district: null, own: false };
  const jobs: Job[] = working.map(a => ({ a, w: workplaceOf(a, ctx.districtMap, square) }))
    .sort((x, y) => (x.w.key < y.w.key ? -1 : x.w.key > y.w.key ? 1 : byStart(x.a, y.a)));
  const at = claimSpots(jobs, new Spots(floor), memory, ctx.townId);
  return jobs.map(({ a, w }) => {
    const { x, y } = ctx.ground.reserve({ ...at.get(a.id)!, r: AGENT_R });
    return { a, townId: ctx.townId, x, y, district: w.district, at: { x: w.x, y: w.y }, building: w.path, seed: strSeed(a.id) % 100 };
  });
}

export function buildExternalPlacements(extAll: ExternalAgent[], ctx: SeatContext, hotDistricts: Set<string>, opts: { memory?: SeatMemory; bench?: Position; streets?: number[][] } = {}) {
  const memory = opts.memory ?? new Map();
  const extIdleAll = extAll.filter(a => !isActiveState(a.state) && (!ctx.onlyActive || (ctx.liveMode && agentOutcome(a))));
  const extBench = buildExtBench(extIdleAll, ctx, memory, opts.bench ?? benchSpot(ctx));
  const extWorking: AgentPlacement[] = placeWorkers(extAll.filter(a => isActiveState(a.state)), ctx, memory, { ground: ctx.ground, streets: opts.streets ?? [] });
  for (const p of extWorking) if (p.district) hotDistricts.add(p.district.name);
  return { extWorking, extBench };
}

/** The districts where agents or runs are working light up before anyone is placed; how many of them are working. */
export function markWorkDistricts(extAll: ExternalAgent[], exps: Expedition[], districtMap: Map<string, District>, hotDistricts: Set<string>) {
  const working = [...extAll.filter(a => isActiveState(a.state)), ...exps];
  for (const w of working) {
    const target = w.folder ? districtMap.get(w.folder) : undefined;
    if (target) hotDistricts.add(target.name);
  }
  return working.length;
}

/** Streets agents keep clear of: ground this close to a street's centreline is the road, sampled this often along it. */
const ROAD_HALF = 0.3;
const ROAD_SAMPLE = 0.3;
/** How far beyond a town's bounds its agents may sit, so streets that far out are kept clear too. */
const SEAT_REACH = 8;

type Area = { x1: number; y1: number; x2: number; y2: number };
const nearArea = ([x1, y1, x2, y2]: number[], area: Area) => Math.max(x1, x2) >= area.x1 - SEAT_REACH && Math.min(x1, x2) <= area.x2 + SEAT_REACH
  && Math.max(y1, y2) >= area.y1 - SEAT_REACH && Math.min(y1, y2) <= area.y2 + SEAT_REACH;

/** Mark the road surface near `area` as taken, once per street segment. */
function keepOffStreets(ground: GroundSpace, segments: number[][], area: Area, done: Set<number>) {
  segments.forEach(([x1, y1, x2, y2], k) => {
    if (done.has(k) || !nearArea(segments[k], area)) return;
    done.add(k);
    const steps = Math.max(1, Math.ceil(Math.hypot(x2 - x1, y2 - y1) / ROAD_SAMPLE));
    for (let i = 0; i <= steps; i++) ground.reserve({ x: x1 + ((x2 - x1) * i) / steps, y: y1 + ((y2 - y1) * i) / steps, r: ROAD_HALF });
  });
}

/** Factory work already has a plot. Use it for focus, recording and health, even for parallel stages. */
function outdoorRuns(runs: Expedition[], comp: Compound) {
  const inside = new Set<string>();
  for (const { x, y, runs } of comp.profiles ?? []) {
    for (const e of runs) {
      inside.add(e.run);
      comp.exps.push({ x, y, e });
    }
  }
  if (!inside.size) return runs;
  return runs.filter(e => !inside.has(e.run));
}

/** An unmatched run camps beside its district or at the edge of town. */
function placeExpeditions(exps: Expedition[], comp: Compound, ground: GroundSpace) {
  return exps.map(e => {
    const target = e.folder ? comp.districtMap.get(e.folder) : undefined;
    const turn = 0.5 + (strSeed(e.run) % 6) * 0.4;
    const angle = target ? Math.atan2(target.y - comp.cy, target.x - comp.cx) + turn : 0.95 + turn;
    const radius = target ? target.radius + 1.8 : Math.max(townCoreR(comp.maturity) + 1.8, comp.outerR * 0.8);
    const { x, y } = ground.place(offset(target || { x: comp.cx, y: comp.cy }, angle, radius), 1.55, angle);
    return { e, x, y };
  });
}

/** Grow a box to take in `x, y` and `pad` around it. */
export function growBox(b: { x1: number; y1: number; x2: number; y2: number }, x: number, y: number, pad: number) {
  b.x1 = Math.min(b.x1, x - pad); b.x2 = Math.max(b.x2, x + pad); b.y1 = Math.min(b.y1, y - pad); b.y2 = Math.max(b.y2, y + pad);
}

/** What placing agents and runs needs to know about the world. */
interface WorkPlaces {
  ground: GroundSpace;
  agents: Map<TownId, ExternalAgent[]>;
  runs: Map<TownId, Expedition[]>;
  seats: SeatMemory;
  onlyActive: boolean;
}

/**
 * Camp unmatched zeroshot runs, then seat the coding agents, once the streets are laid: clear of the road and of
 * each other, while the streets never bend round them, so nothing else moves as they come and go. Each town's bounds
 * grow to take them in.
 */
export function placeWork(compounds: Iterable<Compound>, world: WorkPlaces, streets: number[][]) {
  const done = new Set<number>();
  for (const comp of compounds) {
    const extAll = comp.f.error || !comp.snap.founded ? [] : world.agents.get(comp.townId) || [];
    const runs = comp.snap.founded ? outdoorRuns(world.runs.get(comp.townId) || [], comp) : [];
    if (!extAll.length && !runs.length) continue;
    keepOffStreets(world.ground, streets, comp.bounds, done);
    const ctx = { townId: comp.townId, cx: comp.cx, cy: comp.cy, coreR: townCoreR(comp.maturity), maturity: comp.maturity, districtMap: comp.districtMap, ground: world.ground, onlyActive: world.onlyActive, liveMode: comp.liveMode, snap: comp.snap };
    // The bench first, then runs, then agents: each stays clear of what came before, and none waits on anything after.
    const bench = benchSpot(ctx);
    const expeditionCamps = placeExpeditions(runs, comp, world.ground);
    // The streets near town, and the step from each district's street to its door, laid once agents stand.
    const doors = comp.districts.flatMap(d => { const door = districtDoorPoint(d); return door ? [[...d.road.at(-1)!, ...door]] : []; });
    const near = [...streets.filter(seg => nearArea(seg, comp.bounds)), ...doors];
    const { extWorking, extBench } = buildExternalPlacements(extAll, ctx, comp.hotDistricts, { memory: world.seats, bench, streets: near });
    comp.exps.push(...expeditionCamps);
    Object.assign(comp, { extWorking, extBench, expeditionCamps });
    const b = comp.bounds;
    extWorking.forEach(it => growBox(b, it.x, it.y, 1.3));
    if (extBench) growBox(b, extBench.x, extBench.y, 1.6);
    expeditionCamps.forEach(it => growBox(b, it.x, it.y, 1.6));
  }
}
