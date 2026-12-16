/** Shared survey and camera plan for interactive replay and frame exports. */
import { type TownId } from './repository-bindings.js';
import { activityByFolder, directorActivityByRepository, rangeTotals, totalActivity } from './activity-model.js';
import { samplePace } from './sample-pace.js';
import {
  composeRevealWithDrillDown,
  DRILL_GROWTH_SHARE,
  DRILL_MIN_MOVING_S,
  type DrillDownTarget,
} from './drill-down.js';
import { reveal, stagePose } from './reveal.js';
import type { Bounds } from './camera.js';
import type { ShotPlan } from './cameraman.js';
import { planFloaters } from './clip-feedback.js';
import type { Floater } from './replay-types.js';
import { CLOSE_RANGE_MS, LOOK_AHEAD_S, LOOK_BEHIND_S, OPEN_S, SHOTS_PER_S, directCamera, everythingOn, leadRepositories, placeAt, poseAt, takeTurns, type Stage } from './director.js';
import { CLOSE_QUIET_SHARE, EXPORT_FPS, EXPOSURE_S, PACE_BUCKETS, exportFracWithHold, exposureMs, movingFrames, paceMap } from './export-plan.js';
import type { RenderPace } from './render-types.js';
import { timelineSpan } from './timeline-state.js';
import type { RecorderActions } from './ui-types.js';
import type { AppState, Compound } from './world-types.js';
import { townCoreBounds } from './layout/static.js';
import { townFootprints } from './layout/world.js';

export interface PlanningStage {
  state: AppState;
  actions: Pick<RecorderActions, 'rebuildWorld'>;
  reducedMotion?(): boolean;
}

export interface ClipPlanOptions {
  fps?: number;
  pace?: RenderPace;
  quietShare?: number;
  endHoldS?: number;
  exposureS?: number;
  enableFloaters?: boolean;
  reveal?: boolean;
  drillDown?: DrillDownTarget;
  customShots?: ShotPlan & { count: number };
}

export interface ClipPlan {
  /** Timeline fraction shown by frame `i`. */
  frac(i: number): number;
  /** The "+N" in the air on frame `i`: commits that just landed in a folder. */
  floaters?(i: number): Floater[];
  /** The camera's plan in shots; absent when the world has nothing to frame. */
  shots?: ShotPlan & { count: number };
  /** The closing numbers of a clip of part of the history: what happened in its range, not what exists at its end. */
  card?: ReturnType<typeof rangeTotals>;
}

/** Where in a town the work is at this moment: its agents and the folders they work in, its building sites and camps, with the town hall that names the place. */
function workArea(comp: Compound): Bounds | null {
  const spots: [number, number, number][] = [];
  for (const w of comp.extWorking) {
    spots.push([w.x, w.y, 1]);
    if (w.district) spots.push([w.district.x, w.district.y, w.district.radius]);
  }
  for (const site of comp.sites) {
    spots.push([site.x, site.y, 1.5]);
    if (site.camp) spots.push([site.camp.x, site.camp.y, 1]);
  }
  for (const exp of comp.exps) spots.push([exp.x, exp.y, 1.2]);
  if (!spots.length) return null;
  spots.push([comp.cx, comp.cy, 1.5]);
  return {
    x1: Math.min(...spots.map(([x, , r]) => x - r)), y1: Math.min(...spots.map(([, y, r]) => y - r)),
    x2: Math.max(...spots.map(([x, , r]) => x + r)), y2: Math.max(...spots.map(([, y, r]) => y + r)),
    topZ: comp.peakZ || undefined,
  };
}

/** What exists on the map at the replay moment the state is set to: only repositories already founded by then, and in a close clip where each one's work is. */
function stageNow(stage: PlanningStage, close: boolean, reveal: boolean): Stage | null {
  stage.actions.rebuildWorld?.();
  const world = stage.state.world;
  const founded = (world?.compounds || []).filter(comp => comp.snap.founded);
  if (!founded.length) return null;
  const repositories = new Map(founded.map(comp => [comp.townId, comp.bounds]));
  if (reveal) {
    // Project each plot separately. A box around a whole isometric town has
    // empty corners that can dwarf the actual buildings on a diagonal.
    const plots = founded.flatMap(comp => [
      townCoreBounds(comp.cx, comp.cy, comp.maturity),
      ...comp.districts.map(({ x, y, radius, subs }) => ({
        x1: x - radius, x2: x + radius, y1: y - radius, y2: y + radius,
        topZ: Math.max(1, ...subs.map(sub => sub.peakZ)),
      })),
    ]);
    return { all: everythingOn(repositories), repositories, plots };
  }
  if (!close) return { all: everythingOn(repositories), repositories };
  const work = new Map(founded.flatMap(comp => { const area = workArea(comp); return area ? [[comp.townId, area] as const] : []; }));
  return { all: everythingOn(repositories), repositories, work };
}

interface Survey { frames: number; fps: number; exposureS: number; frac(i: number): number; msAt(frac: number): number; close: boolean; range: readonly [number, number] }

/** What exists at clip second `s`, given which slice of the range shows at any clip second. */
type Look = (s: number, slice: (s: number) => number) => Stage | null;

/**
 * The moments the camera is planned at, `SHOTS_PER_S` a second: what exists at each, which slices of the range it looks
 * at, and the replay moment it shows, in ms.
 */
function surveyShots(state: AppState, { frames, fps, frac }: Survey, look: Look) {
  /** Slice of the range showing at clip second `s`. */
  const slice = (s: number) => {
    const done = (frac(Math.max(0, Math.min(frames - 1, s * fps))) - state.tlIn) / Math.max(1e-9, state.tlOut - state.tlIn);
    return Math.floor(done * PACE_BUCKETS);
  };
  const seen: (Stage | null)[] = [];
  const windows: [number, number][] = [];
  const count = Math.max(2, Math.ceil((frames / fps) * SHOTS_PER_S) + 1);
  for (let k = 0; k < count; k++) {
    const s = (k / (count - 1)) * ((frames - 1) / fps);
    seen.push(look(s, slice));
    // The closing hold has no work left to look at.
    windows.push(slice(s) >= PACE_BUCKETS ? [0, -1] : [slice(s - LOOK_BEHIND_S), slice(s + LOOK_AHEAD_S)]);
  }
  return { seen, windows };
}

/** A frame export lays out the world at every planned moment and sees agents as its frames will, with the same exposure. */
function rebuiltLook(stage: PlanningStage, { fps, exposureS, frac, msAt, close }: Survey, reveal: boolean): Look {
  const { state } = stage;
  return s => {
    state.tlFrac = frac(s * fps);
    state.tlExposureMs = exposureMs(frame => msAt(frac(frame)), Math.round(s * fps), fps, exposureS);
    return stageNow(stage, close, reveal);
  };
}

const busy = (curve: Float64Array | undefined, from: number, to: number) => {
  for (let i = Math.max(0, from); curve && i <= Math.min(curve.length - 1, to); i++) if (curve[i] > 0) return true;
  return false;
};

/**
 * Interactive replay never lays out a world to plan: Play and live refreshes must not stall the map. It frames what
 * the static layout knows at each moment, every founded town's footprint, and in a close clip each town with work
 * within half a shot of the moment, held on its hall and the plots of the folders being committed to (the whole
 * town when the work names none).
 */
function sketchedLook(state: AppState, survey: Survey, curves: Map<TownId, Float64Array>): Look {
  const { frames, fps, frac, msAt, close } = survey;
  const towns = townFootprints(state, state.layoutCache);
  const folders = close ? activityByFolder(state, ...survey.range, PACE_BUCKETS) : undefined;
  const half = 0.5 / SHOTS_PER_S;
  return (s, slice) => {
    const now = towns(msAt(frac(Math.max(0, Math.min(frames - 1, s * fps)))));
    if (!now.size) return null;
    const repositories = new Map([...now].map(([townId, town]) => [townId, town.bounds]));
    if (!folders) return { all: everythingOn(repositories), repositories };
    const [from, to] = [slice(s - half), slice(s + half)];
    const work = new Map<TownId, Bounds>();
    for (const [townId, town] of now) {
      if (!busy(curves.get(townId), from, to)) continue;
      const worked = [...folders.get(townId) || []].flatMap(([name, curve]) => town.has(name) && busy(curve, from, to) ? [name] : []);
      work.set(townId, worked.length ? town.around(worked) : town.bounds);
    }
    return { all: everythingOn(repositories), repositories, work };
  };
}

/** Where in the timeline frame `i` of the clip is: evenly for a replay on screen, paced by what happened for a video. */
function clipFrac(
  state: AppState,
  frames: number,
  interactive: boolean,
  pace: (u: number) => number,
  moveFrames: number,
) {
  return (i: number) => interactive
    ? state.tlIn + (state.tlOut - state.tlIn) * i / (frames - 1)
    : exportFracWithHold(i, moveFrames, state.tlIn, state.tlOut, pace);
}

/** A part of the history shorter than the whole by more than this, at either end, is a part. */
const WHOLE_SLACK_MS = 60_000;

/**
 * A video of part of the history closes on what happened in it. One of the whole history closes on what exists. A
 * part is a trimmed clip or a narrowed timeline window such as the last 24 hours, which keeps in and out at 0 and 1.
 */
function closingCard(state: AppState, span: { fullMinT: number; fullMaxT: number }, range: readonly [number, number], interactive: boolean) {
  const part = range[0] > span.fullMinT + WHOLE_SLACK_MS || range[1] < span.fullMaxT - WHOLE_SLACK_MS;
  return part && !interactive ? rangeTotals(state, ...range) : undefined;
}

/** Before anything is founded there is nothing to frame, so those moments borrow the first stage that has something. */
function stagesOf(seen: (Stage | null)[]): Stage[] | null {
  const first = seen.find(exists => exists);
  if (!first) return null;
  const stages: Stage[] = [];
  for (const exists of seen) stages.push(exists || stages.at(-1) || first);
  return stages;
}

/**
 * What each shot wants to be about, `opening` shots of everything first. A close clip takes the busiest town in turn,
 * setting off for one whose agents are about to start so it is there when they do. A longer clip follows the
 * repositories doing the work and every town as it is founded.
 */
function wantedSubjects(stages: Stage[], windows: [number, number][], curves: Map<TownId, Float64Array>, opening: number, close: boolean) {
  const ahead = Math.round(LOOK_AHEAD_S * SHOTS_PER_S);
  const visible = (k: number, townId: TownId) => k >= opening && stages.slice(k, k + ahead + 1).some(stage => stage.work?.has(townId));
  const turns = close ? takeTurns(curves, windows, visible) : [];
  return windows.map(([from, to], k) => {
    if (k < opening) return null;
    if (close) return turns[k];
    const leads = leadRepositories(curves, from, to);
    const founded = [...stages[k].repositories.keys()].filter(townId => k > 0 && !stages[k - 1].repositories.has(townId));
    const subjects = [...new Set([...leads, ...founded])];
    return subjects.length ? subjects : null;
  });
}

function buildPaceCurve(
  curves: Map<TownId, Float64Array>,
  close: boolean,
  options?: ClipPlanOptions,
): (u: number) => number {
  if (options?.pace === 'linear') return u => Math.max(0, Math.min(1, u));
  const quiet = options?.quietShare ?? (close ? CLOSE_QUIET_SHARE : undefined);
  return paceMap(totalActivity(curves, PACE_BUCKETS), quiet);
}

function buildFloaters(
  state: AppState,
  range: readonly [number, number],
  frac: (i: number) => number,
  clip: { frames: number; fps: number; enabled: boolean },
) {
  if (!clip.enabled) return undefined;
  const progress = (i: number) => (frac(i) - state.tlIn) / Math.max(1e-9, state.tlOut - state.tlIn);
  return planFloaters(activityByFolder(state, ...range, PACE_BUCKETS), { progress, frames: clip.frames, fps: clip.fps });
}

function planAutoShots(
  stage: PlanningStage,
  survey: Survey,
  curves: Map<TownId, Float64Array>,
  viewport: { w: number; h: number },
  interactive: boolean,
  options?: ClipPlanOptions,
) {
  const exposure = stage.state.tlExposureMs;
  const look = interactive ? sketchedLook(stage.state, survey, curves) : rebuiltLook(stage, survey, !!options?.reveal);
  const { seen, windows } = surveyShots(stage.state, survey, look);
  stage.state.tlExposureMs = exposure;
  const stages = stagesOf(seen);
  if (!stages) return undefined;
  if (options?.reveal && !stage.reducedMotion?.()) {
    const moving = movingFrames(survey.frames, survey.fps, options.endHoldS);
    const hasDrill = Boolean(options.drillDown) && moving / survey.fps >= DRILL_MIN_MOVING_S;
    const growth = hasDrill ? Math.max(2, Math.round(moving * DRILL_GROWTH_SHARE)) : moving;
    const growthShare = growth / Math.max(1, survey.frames - 1);
    const movingShare = moving / Math.max(1, survey.frames - 1);
    const base = reveal(stages, viewport, growthShare, { reframe: true });
    const closingOverview = stagePose(stages[stages.length - 1], viewport);
    return hasDrill && options.drillDown
      ? composeRevealWithDrillDown(base, options.drillDown, { viewport, growthShare, movingShare, closingOverview })
      : base;
  }
  const subjects = wantedSubjects(stages, windows, curves, interactive ? 0 : OPEN_S * SHOTS_PER_S, survey.close);
  const { path, cuts, named } = directCamera(stages, subjects, viewport, stage.reducedMotion?.(), survey.close);
  return {
    count: named.length,
    camera: (shot: number) => poseAt(path, cuts, viewport, shot / (named.length - 1)),
    subject: (shot: number) => named[Math.round(shot)],
    place: survey.close && !interactive ? (shot: number) => placeAt(path, cuts, named, shot) : undefined,
  };
}

/**
 * Plan the whole clip before the first frame: screen time follows what happened inside the trimmed range, the camera
 * frames the repositories doing the work around each moment, and a video opens and ends on everything that exists.
 */
export function planClip(
  stage: PlanningStage,
  frames: number,
  viewport: { w: number; h: number },
  interactive = false,
  options?: ClipPlanOptions,
): ClipPlan {
  const { state } = stage;
  const fps = options?.fps ?? EXPORT_FPS;
  const exposureS = options?.exposureS ?? EXPOSURE_S;
  const moveFrames = movingFrames(frames, fps, options?.endHoldS);
  const useDrill = !interactive && state.followAction && Boolean(options?.reveal && options?.drillDown)
    && !options?.customShots && !stage.reducedMotion?.() && moveFrames / fps >= DRILL_MIN_MOVING_S;
  const growthFrames = useDrill ? Math.max(2, Math.round(moveFrames * DRILL_GROWTH_SHARE)) : moveFrames;
  const span = timelineSpan(state);
  if (!span) return { frac: i => exportFracWithHold(i, growthFrames, state.tlIn, state.tlOut) };
  const at = (frac: number) => span.minT + (span.maxT - span.minT) * frac;
  const range = [at(state.tlIn), at(state.tlOut)] as const;
  const curves = directorActivityByRepository(state, ...range, PACE_BUCKETS);
  const close = range[1] - range[0] <= CLOSE_RANGE_MS;
  const base = buildPaceCurve(curves, close, options);
  const adjust = !interactive && options?.reveal && !options.customShots && options.pace !== 'linear'
    && options.quietShare == null && state.villageLayout !== 'dependencies';
  const pace = adjust ? samplePace(base, span.scoped, range) : base;
  const frac = clipFrac(state, frames, interactive, pace, growthFrames);
  const card = closingCard(state, span, range, interactive);
  const floaters = buildFloaters(state, range, frac, { frames, fps, enabled: !interactive && options?.enableFloaters !== false });
  if (options?.customShots) return { frac, card, floaters, shots: options.customShots };
  if (!state.followAction) return { frac, card, floaters };
  const shots = planAutoShots(stage, { frames, fps, exposureS, frac, msAt: at, close, range }, curves, viewport, interactive, options);
  return { frac, card, floaters, shots };
}
