/** Stateful real-agent locomotion engine: street walks, time-capped speed, retargeting, scan pulses, and fading wakes. */
import { type TownId } from './repository-bindings.js';
import type { AgentPlacement, Position } from './layout/types.js';
import type { AgentPosture } from './layers/pipeline/types.js';
import type { AppState, Compound, World } from './world-types.js';
import {
  advanceWalkTrack,
  computeMotionTiming,
  createWalkTrack,
  reconcileSameKey,
  snapWalkTrack,
  startWalkTrack,
  stepTrackCollection,
  type MotionTiming,
  type MotionTimingInput,
  type WalkTrack,
} from './walk-track.js';

export interface WakePoint extends Position {
  atMs: number;
}

export interface ScanPulse {
  fromX: number;
  fromY: number;
  toX: number;
  toY: number;
  atMs: number;
  durationMs: number;
}

export interface ExternalAgentTarget {
  id: string;
  item: AgentPlacement;
  comp: Compound;
  x: number;
  y: number;
  townId: TownId;
  districtName?: string;
  locationKey: string;
  mode: 'seated' | 'working';
  posture: AgentPosture | 'idle';
  onFile: boolean;
}

export interface LiveExternalAgent {
  id: string;
  item: AgentPlacement;
  comp: Compound;
  x: number;
  y: number;
  dx: number;
  dy: number;
  phase: 'seated' | 'walking' | 'working';
  targetMode: 'seated' | 'working';
  transit: boolean;
  stepPhase: number;
  speedNorm: number;
  faceX: number;
  settle: number;
  onFile: boolean;
  wake: WakePoint[];
  scanPulse: ScanPulse | null;
}

export interface AgentMotionFrame {
  agents: LiveExternalAgent[];
  byId: ReadonlyMap<string, LiveExternalAgent>;
  moving: boolean;
}

export type MotionStepOpts = MotionTimingInput;

interface AgentTrack extends WalkTrack {
  id: string;
  lastMoveAtMs: number;
  pendingReadKey: string | null;
  pendingReadSinceMs: number;
  wake: WakePoint[];
  scanPulse: ScanPulse | null;
}

const DUST_TTL_MS = 850;
const DUST_MIN_GAP = 0.08;
const MAX_WAKE_POINTS = 14;
const MIN_WALK_DIST = 0.35;
const READ_BURST_WINDOW_MS = 650;
const READ_DWELL_MS = 450;
const SCAN_PULSE_MS = 750;

function appendDust(wake: WakePoint[], x: number, y: number, nowMs: number, force = false) {
  const last = wake[wake.length - 1];
  if (!force && last && Math.hypot(x - last.x, y - last.y) < DUST_MIN_GAP) return;
  wake.push({ x, y, atMs: nowMs });
  if (wake.length > MAX_WAKE_POINTS) wake.shift();
}

function pruneTrackEffects(track: AgentTrack, nowMs: number) {
  if (track.wake.length) {
    track.wake = track.wake.filter(p => nowMs - p.atMs >= 0 && nowMs - p.atMs < DUST_TTL_MS);
  }
  if (track.scanPulse && (nowMs - track.scanPulse.atMs < 0 || nowMs - track.scanPulse.atMs >= track.scanPulse.durationMs)) {
    track.scanPulse = null;
  }
}

function resetAgentTrack(track: AgentTrack, target: ExternalAgentTarget, clearWake: boolean, settled = true) {
  snapWalkTrack(track, target, settled);
  track.pendingReadKey = null;
  track.pendingReadSinceMs = 0;
  track.scanPulse = null;
  if (clearWake) track.wake = [];
}

function createAgentTrack(target: ExternalAgentTarget): AgentTrack {
  return {
    ...createWalkTrack(target),
    id: target.id,
    lastMoveAtMs: 0,
    pendingReadKey: null,
    pendingReadSinceMs: 0,
    wake: [],
    scanPulse: null,
  };
}

function shouldDeferReadBurst(track: AgentTrack, target: ExternalAgentTarget, nowMs: number): boolean {
  if (track.phase !== 'working' || target.mode !== 'working') return false;
  if (track.townId !== target.townId || target.posture !== 'reading') return false;
  const rapid = nowMs - track.lastMoveAtMs < READ_BURST_WINDOW_MS;
  const sameDistrict = Boolean(track.districtName && track.districtName === target.districtName);
  if (!rapid && !sameDistrict) return false;
  return !(track.pendingReadKey === target.locationKey && nowMs - track.pendingReadSinceMs >= READ_DWELL_MS);
}

function recordReadPulse(track: AgentTrack, target: ExternalAgentTarget, nowMs: number) {
  if (track.pendingReadKey === target.locationKey) return;
  track.pendingReadKey = target.locationKey;
  track.pendingReadSinceMs = nowMs;
  track.scanPulse = {
    fromX: track.x,
    fromY: track.y,
    toX: target.x,
    toY: target.y,
    atMs: nowMs,
    durationMs: SCAN_PULSE_MS,
  };
}

function beginAgentWalk(track: AgentTrack, world: World, target: ExternalAgentTarget, nowMs: number) {
  startWalkTrack(track, world, target);
  track.lastMoveAtMs = nowMs;
  track.pendingReadKey = null;
  track.pendingReadSinceMs = 0;
  track.scanPulse = null;
}

function reconcileTarget(track: AgentTrack, world: World, target: ExternalAgentTarget, nowMs: number): boolean {
  if (track.locationKey === target.locationKey) {
    track.pendingReadKey = null;
    reconcileSameKey(track, target);
    return false;
  }
  if (Math.hypot(target.x - track.x, target.y - track.y) < MIN_WALK_DIST) {
    resetAgentTrack(track, target, false);
    return false;
  }
  if (shouldDeferReadBurst(track, target, nowMs)) {
    recordReadPulse(track, target, nowMs);
    return false;
  }
  beginAgentWalk(track, world, target, nowMs);
  return true;
}

function toLiveAgent(track: AgentTrack, target: ExternalAgentTarget): LiveExternalAgent {
  const walking = track.phase === 'walking';
  return {
    id: track.id, item: target.item, comp: target.comp, x: track.x, y: track.y, dx: track.dx, dy: track.dy,
    phase: track.phase, targetMode: target.mode, transit: walking && track.path?.regime === 'world',
    stepPhase: track.stepPhase, speedNorm: track.speedNorm, faceX: track.faceX, settle: track.settle,
    onFile: !walking && target.onFile, wake: track.wake, scanPulse: track.scanPulse,
  };
}

function updateOneTrack(
  tracks: Map<string, AgentTrack>,
  world: World,
  target: ExternalAgentTarget,
  timing: MotionTiming,
): LiveExternalAgent {
  let track = tracks.get(target.id);
  if (!track) {
    track = createAgentTrack(target);
    tracks.set(target.id, track);
  } else if (timing.snapAll) {
    resetAgentTrack(track, target, true);
  } else {
    const started = reconcileTarget(track, world, target, timing.nowMs);
    const { arrived, footfall } = advanceWalkTrack(track, target, started ? timing.freshDt : timing.existingDt);
    if (footfall) appendDust(track.wake, track.x, track.y, timing.nowMs, arrived);
    if (arrived) resetAgentTrack(track, target, false, false);
  }
  pruneTrackEffects(track, timing.nowMs);
  return toLiveAgent(track, target);
}

export function createAgentMotion() {
  const tracks = new Map<string, AgentTrack>();
  let lastT: number | null = null;
  let lastEpoch: number | null = null;
  let lastFrame: AgentMotionFrame = { agents: [], byId: new Map(), moving: false };

  function step(world: World, targets: ExternalAgentTarget[], opts: MotionStepOpts): AgentMotionFrame {
    const timing = computeMotionTiming(lastT, lastEpoch, opts);
    lastT = opts.t;
    lastEpoch = opts.epochMs ?? null;
    const { list: agents, byId } = stepTrackCollection(tracks, targets, t => updateOneTrack(tracks, world, t, timing));
    lastFrame = {
      agents,
      byId,
      moving: agents.some(a => a.phase === 'walking' || a.settle < 1 || a.wake.length > 0 || a.scanPulse !== null),
    };
    return lastFrame;
  }

  return { step, frame: () => lastFrame };
}

const SESSIONS = new WeakMap<AppState, ReturnType<typeof createAgentMotion>>();

export function stepAgentMotion(
  state: AppState,
  world: World,
  targets: ExternalAgentTarget[],
  opts: Pick<MotionStepOpts, 't' | 'nowMs' | 'still'>,
): AgentMotionFrame {
  let session = SESSIONS.get(state);
  if (!session) {
    session = createAgentMotion();
    SESSIONS.set(state, session);
  }
  return session.step(world, targets, {
    ...opts,
    scrubbing: state.tlScrubbing,
    playing: state.tlPlaying,
    playbackSpeed: state.tlSpeed,
    epochMs: world.epochMs,
  });
}

export function liveAgentPose(state: AppState, agentId: string): LiveExternalAgent | undefined {
  return SESSIONS.get(state)?.frame().byId.get(agentId);
}
