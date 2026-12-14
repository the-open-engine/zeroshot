/** Shared street-walking track state, human-cadence step physics, and arrival settle for agents and lane crews. */
import { type TownId } from './repository-bindings.js';
import type { World } from './world-types.js';
import {
  buildAgentPath,
  easeTravel,
  sampleAgentPath,
  travelDuration,
  updatePathEnd,
  type AgentPath,
  type RouteEndpoint,
} from './agent-path.js';

export interface MotionTimingInput {
  t: number;
  nowMs: number;
  still: boolean;
  scrubbing?: boolean;
  playing?: boolean;
  playbackSpeed?: number;
  epochMs?: number | null;
}

export interface MotionTiming {
  snapAll: boolean;
  existingDt: number;
  freshDt: number;
  nowMs: number;
}

export interface WalkTarget extends RouteEndpoint {
  locationKey: string;
  mode: 'seated' | 'working';
}

export interface WalkTrack {
  x: number;
  y: number;
  dx: number;
  dy: number;
  faceX: number;
  townId: TownId;
  districtName?: string;
  locationKey: string;
  phase: 'seated' | 'walking' | 'working';
  path: AgentPath | null;
  elapsed: number;
  duration: number;
  pathDist: number;
  stepPhase: number;
  speedNorm: number;
  settle: number;
}

const FRAME_GAP_RESET_S = 0.25;
const MAX_REPLAY_JUMP_MS = 60_000;
const SETTLE_DURATION_S = 0.28;

function isReplayJump(prevEpoch: number | null, nextEpoch: number | null): boolean {
  if (prevEpoch == null && nextEpoch == null) return false;
  if (prevEpoch == null || nextEpoch == null) return true;
  const delta = nextEpoch - prevEpoch;
  return delta < 0 || delta > MAX_REPLAY_JUMP_MS;
}

export function computeMotionTiming(
  lastT: number | null,
  lastEpoch: number | null,
  opts: MotionTimingInput,
): MotionTiming {
  const { t, nowMs, still, scrubbing = false, playing = false, playbackSpeed = 1, epochMs = null } = opts;
  const rawDt = lastT == null ? 0 : t - lastT;
  if (still || scrubbing || lastT == null || rawDt < 0 || isReplayJump(lastEpoch, epochMs)) {
    return { snapAll: true, existingDt: 0, freshDt: 0, nowMs };
  }
  const scale = playing ? Math.max(1, Math.min(8, playbackSpeed)) : 1;
  return {
    snapAll: false,
    existingDt: Math.min(2.5, rawDt) * scale,
    freshDt: rawDt > FRAME_GAP_RESET_S ? 0 : Math.min(0.1, rawDt) * scale,
    nowMs,
  };
}

export function createWalkTrack(target: WalkTarget): WalkTrack {
  return {
    x: target.x, y: target.y, dx: 1, dy: 0, faceX: 1, townId: target.townId, districtName: target.districtName,
    locationKey: target.locationKey, phase: target.mode, path: null,
    elapsed: 0, duration: 0, pathDist: 0, stepPhase: 0, speedNorm: 0, settle: 1,
  };
}

export function snapWalkTrack(track: WalkTrack, target: WalkTarget, settled = true) {
  track.x = target.x;
  track.y = target.y;
  track.townId = target.townId;
  track.districtName = target.districtName;
  track.locationKey = target.locationKey;
  track.phase = target.mode;
  track.path = null;
  track.elapsed = 0;
  track.duration = 0;
  track.pathDist = 0;
  track.speedNorm = 0;
  track.settle = settled ? 1 : 0;
}

/** The town an agent between towns is nearest: one turned round on the road starts from there, not its old town. */
function nearestTownId(world: World, x: number, y: number, fallback: TownId) {
  let best = fallback;
  let bestDist = Infinity;
  for (const c of world.compounds) {
    const d = Math.hypot(x - c.cx, y - c.cy) - c.outerR;
    if (d < bestDist) { bestDist = d; best = c.townId; }
  }
  return best;
}

export function startWalkTrack(track: WalkTrack, world: World, target: WalkTarget) {
  const retargeted = track.phase === 'walking';
  if (retargeted) {
    const nearest = nearestTownId(world, track.x, track.y, track.townId);
    if (nearest !== track.townId) { track.townId = nearest; track.districtName = undefined; }
  }
  const from = { x: track.x, y: track.y, townId: track.townId, districtName: track.districtName };
  const to = { x: target.x, y: target.y, townId: target.townId, districtName: target.districtName };
  const path = buildAgentPath(world, from, to);
  track.path = path;
  track.elapsed = 0;
  track.duration = travelDuration(path.totalLen, path.regime, retargeted);
  track.pathDist = 0;
  track.phase = 'walking';
  track.locationKey = target.locationKey;
  track.settle = 1;
}

function advanceSettle(track: WalkTrack, dt: number) {
  if (track.settle >= 1 || dt <= 0) return;
  track.settle = Math.min(1, track.settle + dt / SETTLE_DURATION_S);
}

function updateFacingAndStep(track: WalkTrack, deltaDist: number, dt: number) {
  const instSpeed = deltaDist / Math.max(1e-4, dt);
  // Smooth normalized amplitude (0 at start/stop, ~1 at cruise) and capped human step cadence (2.2-3.3 Hz).
  track.speedNorm = Math.min(1.15, instSpeed / 2.6);
  const stepHz = Math.max(2.1, Math.min(3.3, 1.7 + instSpeed * 0.42));
  track.stepPhase += dt * stepHz * Math.PI * 2;
  const screenX = track.dx - track.dy;
  if (Math.abs(screenX) > 0.08) {
    const desired = screenX < 0 ? -1 : 1;
    const blend = 1 - Math.exp(-dt * 12);
    track.faceX += (desired - track.faceX) * blend;
  }
}

export function advanceWalkTrack(track: WalkTrack, target: WalkTarget, dt: number): { stepped: boolean; arrived: boolean; footfall: boolean } {
  if (track.phase !== 'walking' || !track.path) {
    advanceSettle(track, dt);
    return { stepped: false, arrived: false, footfall: false };
  }
  if (dt <= 0) return { stepped: false, arrived: false, footfall: false };
  track.elapsed += dt;
  const u = Math.min(1, track.elapsed / Math.max(0.05, track.duration));
  const nextDist = easeTravel(u) * track.path.totalLen;
  const deltaDist = Math.max(0, nextDist - track.pathDist);
  const prevHalf = Math.floor(track.stepPhase / Math.PI);
  track.pathDist = nextDist;
  const sample = sampleAgentPath(track.path, nextDist);
  track.x = sample.x;
  track.y = sample.y;
  track.dx = sample.dx;
  track.dy = sample.dy;
  updateFacingAndStep(track, deltaDist, dt);
  const footfall = Math.floor(track.stepPhase / Math.PI) > prevHalf && track.speedNorm > 0.25;
  if (u >= 1) {
    snapWalkTrack(track, target, false);
    return { stepped: true, arrived: true, footfall: true };
  }
  return { stepped: true, arrived: false, footfall };
}

export function reconcileSameKey(track: WalkTrack, target: WalkTarget) {
  if (track.phase === 'walking' && track.path) {
    track.path = updatePathEnd(track.path, target.x, target.y);
    return;
  }
  const prevSettle = track.settle;
  snapWalkTrack(track, target, true);
  track.settle = prevSettle;
}

export function stepTrackCollection<T extends { id: string }, K, L extends { id: string }>(
  tracks: Map<string, K>,
  targets: T[],
  stepOne: (target: T) => L,
): { list: L[]; byId: Map<string, L> } {
  const seen = new Set<string>();
  const list: L[] = [];
  const byId = new Map<string, L>();
  for (const target of targets) {
    if (seen.has(target.id)) continue;
    seen.add(target.id);
    const live = stepOne(target);
    list.push(live);
    byId.set(live.id, live);
  }
  for (const id of tracks.keys()) {
    if (!seen.has(id)) tracks.delete(id);
  }
  return { list, byId };
}
