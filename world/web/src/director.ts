/** Pure camera direction for timelapse videos: frame where the work is, hold, and glide between shots. */
import { compareTownIds, type TownId } from './repository-bindings.js';
import { FIT_ALL_MAX_SCALE, FOCUS_MAX_SCALE, boundsToCamera, type Bounds, type CameraPose } from './camera.js';
import { P } from './iso-primitives.js';

/** A shot follows the fewest repositories that together carry this share of the work around it. */
const LEAD_SHARE = 0.5;
/** The camera glides between shots over about this long; it also sets how early it leaves for the next one. */
const GLIDE_S = 2.4;
/** A framing is held at least this long, so the camera makes a few deliberate moves instead of chasing every flicker of work. */
const HOLD_S = 3;
/** How far ahead of and behind the current moment a shot looks for work, in seconds of the clip. */
export const LOOK_AHEAD_S = 2.5;
export const LOOK_BEHIND_S = 1;
/** Camera targets are planned this many times per second of the clip. */
export const SHOTS_PER_S = 4;
/** The camera cuts instead of gliding when one picture of both subjects would be mostly empty: more than this many times their combined area. */
const CUT_EMPTINESS = 2;
/** Every clip opens on the whole map for this long before it goes to the work: the viewer sees where they are first. */
export const OPEN_S = 2.5;
/**
 * A clip this short films one town at a time, close enough to watch its agents and buildings; a longer one frames
 * groups of towns. A day passes at about an hour every second, slow enough to follow one agent's work.
 */
export const CLOSE_RANGE_MS = 3 * 86400_000;
/** A town is held at least this long in a close clip: long enough to see its agents work, few enough cuts to follow. */
export const CLOSE_HOLD_S = 4.5;
/** How close a close clip frames a town: near enough that agents read, not so near that folders open into their yards. */
export const CLOSE_SCALE = { min: 1.7, max: 2.05 };

export interface Viewport { w: number; h: number }
/**
 * What exists on the map at one moment: every repository's footprint and the whole world's, and in a close clip where
 * inside each town the work is: its agents, building sites and the folders they work on, with the town hall.
 */
export interface Stage { all: Bounds; repositories: Map<TownId, Bounds>; work?: Map<TownId, Bounds>; plots?: Bounds[] }

/** The fewest repositories that carry most of the work in slices [from, to] of the range; none when nothing happened. */
export function leadRepositories(curves: Map<TownId, Float64Array>, from: number, to: number) {
  const work: [TownId, number][] = [];
  let total = 0;
  for (const [townId, curve] of curves) {
    let sum = 0;
    for (let i = Math.max(0, from); i <= Math.min(curve.length - 1, to); i++) sum += curve[i];
    if (sum > 0) { work.push([townId, sum]); total += sum; }
  }
  work.sort((a, b) => b[1] - a[1] || compareTownIds(a[0], b[0]));
  const leads: TownId[] = [];
  let covered = 0;
  for (const [townId, sum] of work) {
    if (covered >= total * LEAD_SHARE) break;
    leads.push(townId);
    covered += sum;
  }
  return leads;
}

function union(boxes: Bounds[]): Bounds | null {
  if (!boxes.length) return null;
  return {
    x1: Math.min(...boxes.map(b => b.x1)), y1: Math.min(...boxes.map(b => b.y1)),
    x2: Math.max(...boxes.map(b => b.x2)), y2: Math.max(...boxes.map(b => b.y2)),
    topZ: Math.max(...boxes.map(b => b.topZ || 0)) || undefined,
  };
}

/** The footprint of every repository on the stage. */
export function everythingOn(repositories: Map<TownId, Bounds>): Bounds {
  return union([...repositories.values()]) || { x1: -1, y1: -1, x2: 1, y2: 1 };
}

function inPicture(b: Bounds, pose: CameraPose, viewport: Viewport) {
  const [px, py] = P((b.x1 + b.x2) / 2, (b.y1 + b.y2) / 2, 0);
  const sx = px * pose.scale + pose.x;
  const sy = py * pose.scale + pose.y;
  return sx >= 0 && sx <= viewport.w && sy >= 0 && sy <= viewport.h;
}

/**
 * Which repositories a shot of `subject` frames: those that exist on the stage (everything, when none do), plus any
 * other repository whose centre already lands in that picture, so a neighbour is shown whole instead of cut in half.
 */
function framedBy(stage: Stage, subject: TownId[] | null, viewport: Viewport): TownId[] {
  const framed = (subject || []).filter(townId => stage.repositories.has(townId));
  if (!framed.length) return [...stage.repositories.keys()].sort((a, b) => compareTownIds(a, b));
  const shot = shotOf(stage, framed);
  const pose = boundsToCamera(shot.box, viewport, shot.maxScale);
  const neighbours = [...stage.repositories].filter(([townId, b]) => !framed.includes(townId) && inPicture(b, pose, viewport)).map(([townId]) => townId);
  return [...framed, ...neighbours].sort((a, b) => compareTownIds(a, b));
}

const area = (b: Bounds) => Math.max(0, b.x2 - b.x1) * Math.max(0, b.y2 - b.y1);

/**
 * Where the camera cuts: a change of subject across mostly empty map, where one picture of both would be far larger
 * than the two subjects. Returns the scenes between cuts as [first shot, last shot] index pairs.
 */
export function scenes(stages: Stage[], framed: TownId[][]): [number, number][] {
  const out: [number, number][] = [];
  let start = 0;
  for (let k = 1; k < framed.length; k++) {
    const before = shotOf(stages[k], framed[k - 1]).box;
    const after = shotOf(stages[k], framed[k]).box;
    const both = union([before, after])!;
    if (JSON.stringify(framed[k]) !== JSON.stringify(framed[k - 1]) && area(both) > CUT_EMPTINESS * (area(before) + area(after))) {
      out.push([start, k - 1]);
      start = k;
    }
  }
  out.push([start, framed.length - 1]);
  return out;
}

/** How many shots either side of a change of subject hold both subjects; the glide blends over the same reach. */
const holdReach = (glideShots: number) => Math.ceil(glideShots / 2);

const sameSubject = (a: TownId[] | null, b: TownId[] | null) => JSON.stringify(a) === JSON.stringify(b);
const shared = (a: TownId[] | null, b: TownId[] | null) => (a && b ? a.filter(townId => b.includes(townId)).length : Number(a === b));

interface Run { subject: TownId[] | null; n: number }

function runsOf(subjects: (TownId[] | null)[]) {
  const runs: Run[] = [];
  for (const subject of subjects) {
    const last = runs.at(-1);
    if (last && sameSubject(last.subject, subject)) last.n++;
    else runs.push({ subject, n: 1 });
  }
  return runs;
}

/**
 * The shortest run too short to stand alone, the earliest when even; -1 when every run is long enough. An opening or
 * closing run that shows everything stands however short it is: that is how a clip begins and ends.
 */
function shortestRun(runs: Run[], minShots: number) {
  let i = -1;
  runs.forEach((run, k) => {
    const framesTheClip = (k === 0 || k === runs.length - 1) && !run.subject;
    if (runs.length > 1 && !framesTheClip && run.n < minShots && (i < 0 || run.n < runs[i].n)) i = k;
  });
  return i;
}

/** Fold run `i` into the neighbour it shares most with (the one before, when even), then join neighbours that now agree. The opening shot of everything takes nothing in, so the clip goes to the work as soon as it can. */
function foldRun(runs: Run[], i: number) {
  const [before, after] = [i === 1 && !runs[0].subject ? undefined : runs[i - 1], runs[i + 1]];
  const into = !after || (before && shared(before.subject, runs[i].subject) >= shared(after.subject, runs[i].subject)) ? i - 1 : i + 1;
  runs[into].n += runs[i].n;
  runs.splice(i, 1);
  for (let k = 1; k < runs.length; k++) {
    if (sameSubject(runs[k - 1].subject, runs[k].subject)) { runs[k - 1].n += runs[k].n; runs.splice(k--, 1); }
  }
}

/**
 * Hold every subject for at least `minShots`. Runs of one subject too short to be worth a move take the subject of the
 * neighbouring run they share most with, the shortest first, until every run is long enough.
 */
export function steady(subjects: (TownId[] | null)[], minShots: number): (TownId[] | null)[] {
  const runs = runsOf(subjects);
  for (let i = shortestRun(runs, minShots); i >= 0; i = shortestRun(runs, minShots)) foldRun(runs, i);
  return runs.flatMap(run => Array.from({ length: run.n }, () => run.subject));
}

/**
 * Keep both ends of a move in the picture: around every change of subject, the shots within `reach` of it frame the
 * old and the new subject together, so the camera never travels across empty map.
 */
function holdThroughMoves(framed: TownId[][], reach: number): TownId[][] {
  return framed.map((_, k) => {
    const held = new Set<TownId>();
    for (let j = Math.max(0, k - reach); j <= Math.min(framed.length - 1, k + reach); j++) {
      for (const townId of framed[j]) held.add(townId);
    }
    return [...held].sort((a, b) => compareTownIds(a, b));
  });
}

/**
 * What a shot must contain, and how close the camera may come: one repository alone is framed closer than a group. A
 * close shot also comes at least `minScale` close, around the middle of its box.
 */
export interface Framing { box: Bounds; maxScale: number; minScale?: number }

/** How close a film may come to a town that is alone on the map: the whole town, as close as a close clip's shots. */
const ALONE_MAX_SCALE = CLOSE_SCALE.max;

function shotOf(stage: Stage, framed: TownId[]): Framing {
  const boxes = framed.map(townId => stage.repositories.get(townId)).filter((b): b is Bounds => !!b);
  const maxScale = stage.repositories.size === 1 ? ALONE_MAX_SCALE : boxes.length === 1 ? FOCUS_MAX_SCALE : FIT_ALL_MAX_SCALE;
  return { box: union(boxes) || stage.all, maxScale };
}

const FIELDS = ['x1', 'y1', 'x2', 'y2'] as const;
function blend(shots: Framing[], weights: number[]): Framing {
  const total = weights.reduce((sum, w) => sum + w, 0);
  const mix = (pick: (shot: Framing) => number) => shots.reduce((sum, shot, i) => sum + pick(shot) * weights[i], 0) / total;
  const box = { x1: 0, y1: 0, x2: 0, y2: 0, topZ: mix(shot => shot.box.topZ || 0) || undefined };
  for (const field of FIELDS) box[field] = mix(shot => shot.box[field]);
  return { box, maxScale: Math.exp(mix(shot => Math.log(shot.maxScale))) };
}

function framingPose(shot: Framing, viewport: Viewport): CameraPose {
  const pose = boundsToCamera(shot.box, viewport, shot.maxScale);
  if (!shot.minScale || pose.scale >= shot.minScale) return pose;
  const k = shot.minScale / pose.scale;
  return { scale: shot.minScale, x: viewport.w / 2 - (viewport.w / 2 - pose.x) * k, y: viewport.h / 2 - (viewport.h / 2 - pose.y) * k };
}

/** Where a picture looks: the map point at its centre and the log of its zoom. */
interface Eye { x: number; y: number; zoom: number }

function eyeOf(pose: CameraPose, viewport: Viewport): Eye {
  return { x: (viewport.w / 2 - pose.x) / pose.scale, y: (viewport.h / 2 - pose.y) / pose.scale, zoom: Math.log(pose.scale) };
}

function poseOf(eye: Eye, viewport: Viewport): CameraPose {
  const scale = Math.exp(eye.zoom);
  return { scale, x: viewport.w / 2 - eye.x * scale, y: viewport.h / 2 - eye.y * scale };
}

/**
 * The picture a share `t` of the way from `a` to `b`. The zoom moves evenly in log scale, so a push from the whole
 * map into one town never crawls and then rushes; the centre moves with how much of the map is in the picture, so
 * the town being left or reached stays in view the whole way.
 */
function glide(a: Eye, b: Eye, t: number): Eye {
  const zoom = a.zoom + (b.zoom - a.zoom) * t;
  const [from, to, now] = [Math.exp(-a.zoom), Math.exp(-b.zoom), Math.exp(-zoom)];
  const moved = Math.abs(to - from) < 1e-12 ? t : (now - from) / (to - from);
  return { x: a.x + (b.x - a.x) * moved, y: a.y + (b.y - a.y) * moved, zoom };
}

/** How far either side of a moment the glide reaches, in shots: a step from one framing to the next takes `GLIDE_S`. */
const glideReach = () => (GLIDE_S * SHOTS_PER_S) / 2;

/** The first and last shot of the scene holding shot `k`. */
function sceneAround(cuts: Set<number>, count: number, k: number): [number, number] {
  let first = 0;
  let last = count - 1;
  for (const cut of cuts) {
    if (cut <= k && cut > first) first = cut;
    if (cut > k && cut - 1 < last) last = cut - 1;
  }
  return [first, last];
}

/**
 * The camera at clip progress `u` (0..1) along the planned shots: a raised-cosine average of the framed boxes within
 * the glide's reach, taken at the exact moment of every frame, so the camera eases into and out of every move with no
 * kink between planned shots. Averaging boxes, not camera positions, and reaching no further than a move is held,
 * keeps every subject whole in the picture for as long as it leads. It never blends across a cut.
 */
export function poseAt(path: Framing[], cuts: Set<number>, viewport: Viewport, u: number): CameraPose {
  const at = Math.max(0, Math.min(1, u)) * (path.length - 1);
  const [first, last] = sceneAround(cuts, path.length, Math.round(at));
  const reach = glideReach();
  const near: Framing[] = [];
  const weights: number[] = [];
  for (let k = Math.ceil(at - reach); k <= Math.floor(at + reach); k++) {
    const w = 0.5 + 0.5 * Math.cos((Math.PI * (k - at)) / reach);
    if (w <= 0) continue;
    near.push(path[Math.max(first, Math.min(last, k))]);
    weights.push(w);
  }
  const kinds = [...new Set(near)];
  if (kinds.length === 1) return framingPose(kinds[0], viewport);
  // A close clip holds one framing per town, so a move is between two pictures: glide from one to the other.
  if (kinds.length === 2 && kinds.some(f => f.minScale)) {
    const total = weights.reduce((sum, w) => sum + w, 0);
    const t = near.reduce((sum, f, i) => sum + (f === kinds[1] ? weights[i] : 0), 0) / total;
    return poseOf(glide(eyeOf(framingPose(kinds[0], viewport), viewport), eyeOf(framingPose(kinds[1], viewport), viewport), t), viewport);
  }
  return framingPose(blend(near, weights), viewport);
}

/** In a close clip a town that has been on screen this long needs four times the work of a fresh one to keep the camera or come back to it. */
const SHARE_S = 4.5;
/** A town is only worth a turn with at least this share of the busiest town's work around the moment. */
const RIVAL_SHARE = 0.05;
/** The camera stays on one town at most this long while another has work to see. */
export const CLOSE_SCENE_MAX_S = 7;
/** The camera leaves the town it is on only for one whose turn is this much more deserved. */
const SWITCH_MARGIN = 1.3;

const workIn = (curve: Float64Array, from: number, to: number) => {
  let sum = 0;
  for (let i = Math.max(0, from); i <= Math.min(curve.length - 1, to); i++) sum += curve[i];
  return sum;
};

/** How much each town with work to see between slices `from` and `to` deserves the camera, given how long each has been on screen. */
function deserved(curves: Map<TownId, Float64Array>, from: number, to: number, exists: (townId: TownId) => boolean, shown: Map<TownId, number>) {
  const work = [...curves].map(([townId, curve]) => [townId, workIn(curve, from, to)] as const).filter(([townId, w]) => w > 0 && exists(townId));
  const top = Math.max(0, ...work.map(([, w]) => w));
  return new Map(work.filter(([, w]) => w >= top * RIVAL_SHARE)
    .map(([townId, w]) => [townId, w / (1 + (shown.get(townId) || 0) / (SHARE_S * SHOTS_PER_S)) ** 2] as const));
}

/**
 * Whether the camera stays on town `on`, `held` shots in, when the most deserving town deserves `best`: it holds a town
 * at least as long as a close clip holds anything while its work goes on, and after that until another clearly deserves more.
 */
function staysOn(on: TownId | undefined, held: number, turns: Map<TownId, number>, best: number) {
  if (on === undefined || !turns.has(on)) return false;
  return held < CLOSE_HOLD_S * SHOTS_PER_S || turns.get(on)! * SWITCH_MARGIN >= best;
}

/**
 * Which town each shot of a close clip is on, given the slices each shot looks at: the one doing the most work around
 * the moment, where work counts for less the longer its town has already been on screen, so every town doing real work
 * that day gets a turn. `exists(k, townId)` says whether repository `townId` is on the map with work to see at shot `k`: an
 * agent, a building site or a camp, not only runs nobody can watch.
 */
export function takeTurns(curves: Map<TownId, Float64Array>, windows: [number, number][], exists: (k: number, townId: TownId) => boolean) {
  const shown = new Map<TownId, number>();
  let on: TownId | undefined;
  let held = 0;
  return windows.map(([from, to], k): TownId[] | null => {
    const turns = deserved(curves, from, to, townId => exists(k, townId), shown);
    // A town that has had its longest scene gives way to any other with work to see.
    if (on !== undefined && held >= CLOSE_SCENE_MAX_S * SHOTS_PER_S && turns.size > 1) turns.delete(on);
    const [best] = [...turns].sort((a, b) => b[1] - a[1] || compareTownIds(a[0], b[0]));
    if (!best) { on = undefined; held = 0; return null; }
    const stay = staysOn(on, held, turns, best[1]);
    held = stay ? held + 1 : 1;
    on = stay ? on! : best[0];
    shown.set(on, (shown.get(on) || 0) + 1);
    return [on];
  });
}

/** The first and last shot of the run of shots with the same framing as shot `k`. */
function runAround(path: Framing[], k: number): [number, number] {
  let [from, to] = [k, k];
  while (from > 0 && path[from - 1] === path[k]) from--;
  while (to < path.length - 1 && path[to + 1] === path[k]) to++;
  return [from, to];
}

/** The name of the town a close shot is on fades in or out over this long. */
const PLACE_FADE_S = 0.4;

/**
 * In a close clip, the town that shot position `at` is on and how far its name has faded in: from when the camera has
 * arrived until it sets off again, fading on either side. Null on a shot of everything.
 */
export function placeAt(path: Framing[], cuts: Set<number>, named: TownId[][], at: number) {
  const k = Math.max(0, Math.min(path.length - 1, Math.round(at)));
  const townId = named[k]?.[0];
  if (townId === undefined || !path[k].minScale) return null;
  const [from, to] = runAround(path, k);
  // Arriving by a glide, the camera is there only once the glide is over; by a cut or at the very start, at once.
  const glidesAt = (shot: number) => (shot > 0 && shot < path.length && !cuts.has(shot) ? glideReach() : 0);
  const arrived = at - (from - 0.5) - glidesAt(from);
  const leaving = to + 0.5 - at - glidesAt(to + 1);
  return { townId, shown: Math.max(0, Math.min(1, Math.min(arrived, leaving) / (PLACE_FADE_S * SHOTS_PER_S))) };
}

/** One framing for a whole run of shots: everything there was, or where the work in one town was over the run. */
function runFraming(stages: Stage[], subject: TownId[] | null): Framing {
  const townId = subject?.[0];
  const work = townId === undefined ? [] : stages.map(stage => stage.work?.get(townId)).filter((b): b is Bounds => !!b);
  const town = townId === undefined ? undefined : stages.at(-1)!.repositories.get(townId);
  if (townId === undefined || (!work.length && !town)) return { box: union(stages.map(stage => stage.all))!, maxScale: FIT_ALL_MAX_SCALE };
  return { box: union(work) || town!, maxScale: CLOSE_SCALE.max, minScale: CLOSE_SCALE.min };
}

/** A close clip glides from one picture to the next only when it is this share of the picture away or less; further, it cuts. */
const CLOSE_GLIDE_REACH = 0.5;

/**
 * Where a close clip cuts: between two pictures further apart than `CLOSE_GLIDE_REACH` of the picture at the closer
 * one's zoom, where a glide would only show the ground between them. Into and out of everything is always a glide.
 */
function closeCuts(path: Framing[], viewport: Viewport, reducedMotion: boolean) {
  const cuts = new Set<number>();
  for (let k = 1; k < path.length; k++) {
    const [before, after] = [path[k - 1], path[k]];
    if (before === after) continue;
    const [a, b] = [eyeOf(framingPose(before, viewport), viewport), eyeOf(framingPose(after, viewport), viewport)];
    const travel = Math.hypot(a.x - b.x, a.y - b.y) * Math.exp(Math.min(a.zoom, b.zoom));
    if (reducedMotion || travel > CLOSE_GLIDE_REACH * viewport.w) cuts.add(k);
  }
  return cuts;
}

/**
 * A close clip films one town at a time: the town doing the most work around each moment, held still on where its
 * agents and building sites are for as long as it leads, and everything at the start and the end. Between towns it
 * cuts; from everything into a town and back out it glides.
 */
function directClose(stages: Stage[], wanted: (TownId[] | null)[], viewport: Viewport, reducedMotion: boolean) {
  const leads = wanted.map((ids, k) => ids?.find(townId => stages[k].repositories.has(townId)));
  const subjects = steady(leads.map(townId => (townId === undefined ? null : [townId])), Math.round(CLOSE_HOLD_S * SHOTS_PER_S));
  const path: Framing[] = [];
  for (const run of runsOf(subjects)) {
    const framing = runFraming(stages.slice(path.length, path.length + run.n), run.subject);
    for (let k = 0; k < run.n; k++) path.push(framing);
  }
  return { path, cuts: closeCuts(path, viewport, reducedMotion), named: subjects.map(ids => ids || []) };
}

/**
 * The whole camera plan: hold each subject long enough to be worth a move, frame it, cut where a move would cross
 * empty map, and within each scene hold both ends of every move. `poseAt` glides along the result. Returns the framed
 * shots, the shot indices that start a new scene, and the repositories each shot is about: the ones doing the work,
 * from the moment the camera sets off towards them. A `close` clip films one town at a time instead.
 */
export function directCamera(stages: Stage[], wanted: (TownId[] | null)[], viewport: Viewport, reducedMotion = false, close = false) {
  if (close) return directClose(stages, wanted, viewport, reducedMotion);
  const subjects = steady(wanted, Math.round(HOLD_S * SHOTS_PER_S));
  const framed = stages.map((stage, k) => framedBy(stage, subjects[k], viewport));
  const leads = stages.map((stage, k) => (subjects[k] || []).filter(townId => stage.repositories.has(townId)));
  if (reducedMotion) return { path: framed.map((ids, k) => shotOf(stages[k], ids)), cuts: new Set(stages.map((_, k) => k)), named: leads };
  const reach = holdReach(GLIDE_S * SHOTS_PER_S);
  const path: Framing[] = [];
  const named: TownId[][] = [];
  const cuts = new Set<number>();
  for (const [from, to] of scenes(stages, framed)) {
    if (from > 0) cuts.add(from);
    const held = holdThroughMoves(framed.slice(from, to + 1), reach);
    path.push(...held.map((ids, k) => shotOf(stages[from + k], ids)));
    named.push(...holdThroughMoves(leads.slice(from, to + 1), reach));
  }
  return { path, cuts, named };
}
