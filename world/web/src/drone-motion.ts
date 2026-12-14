/** Stateful subagent drone flight engine: physical launch from parent, target glide, and return docking. */
import { type TownId } from './repository-bindings.js';
import type { AppState } from './world-types.js';
import type { CompoundVillageFrame } from './village-model.js';
import type { LiveExternalAgent } from './agent-motion.js';
import { easeTravel } from './agent-path.js';
import { computeMotionTiming, type MotionTiming, type MotionTimingInput } from './walk-track.js';
import { findBestQuarterNode, normalizeRelFile } from './village-agents.js';
import { workBuilding } from './agent-workplaces.js';
import { topFolder } from './village-grouping.js';

export interface LiveDrone {
  id: string;
  parentId: string;
  parentX: number;
  parentY: number;
  x: number;
  y: number;
  arcLift: number;
  alpha: number;
  phase: 'launching' | 'active' | 'returning';
  index: number;
  compTownId: TownId;
  label?: string;
  file?: string;
  folder?: string;
  action?: string;
}

export interface DroneMotionFrame {
  drones: LiveDrone[];
  moving: boolean;
}

interface DroneTarget {
  id: string;
  parentId: string;
  parentX: number;
  parentY: number;
  tx: number;
  ty: number;
  locationKey: string;
  index: number;
  compTownId: TownId;
  label?: string;
  file?: string;
  folder?: string;
  action?: string;
}

interface DroneTrack {
  id: string;
  parentId: string;
  x: number;
  y: number;
  startX: number;
  startY: number;
  targetX: number;
  targetY: number;
  locationKey: string;
  phase: 'launching' | 'active' | 'returning';
  elapsed: number;
  duration: number;
  index: number;
  compTownId: TownId;
  label?: string;
  file?: string;
  folder?: string;
  action?: string;
}

function clamp(v: number, lo: number, hi: number) {
  return Math.max(lo, Math.min(hi, v));
}

function resolveDroneTarget(
  sub: NonNullable<LiveExternalAgent['item']['a']['subagents']>[number],
  ang: number,
  parent: LiveExternalAgent,
  frame: CompoundVillageFrame | undefined,
): [number, number] {
  const roots = [parent.item.a.checkoutRoot, parent.comp.f.repoRoot];
  const file = normalizeRelFile(sub.file, roots);
  const node = findBestQuarterNode(frame, file);
  if (node) return [node.wx + Math.cos(ang) * 0.42, node.wy + Math.sin(ang) * 0.42];
  const folder = sub.folder || topFolder(file) || '';
  const dist = folder ? parent.comp.districtMap.get(folder) : null;
  // Outside, a drone circles the building its file is in, as its parent stands at its own, not the whole district.
  const b = dist && file ? workBuilding(dist, file) : undefined;
  if (b) {
    const r = Math.hypot(b.rx, b.ry) + 0.42;
    return [b.x + Math.cos(ang) * r, b.y + Math.sin(ang) * r];
  }
  if (dist) return [dist.x + Math.cos(ang) * (dist.radius + 0.5), dist.y + Math.sin(ang) * (dist.radius + 0.5)];
  return [parent.x + Math.cos(ang) * 1.3, parent.y + Math.sin(ang) * 1.3];
}

function collectDroneTargets(
  liveAgents: LiveExternalAgent[],
  frames: Map<TownId, CompoundVillageFrame>,
): { targets: DroneTarget[]; parents: Map<string, LiveExternalAgent> } {
  const targets: DroneTarget[] = [];
  const parents = new Map<string, LiveExternalAgent>();
  for (const parent of liveAgents) {
    parents.set(parent.id, parent);
    if (parent.phase === 'seated') continue;
    const subs = parent.item.a.subagents || [];
    if (!subs.length) continue;
    const frame = frames.get(parent.comp.townId);
    subs.slice(0, 5).forEach((sub, idx) => {
      const [tx, ty] = resolveDroneTarget(sub, -0.8 + idx * 1.15, parent, frame);
      targets.push({
        id: `${parent.id}:${sub.id || idx}`,
        parentId: parent.id,
        parentX: parent.x,
        parentY: parent.y,
        tx,
        ty,
        locationKey: `${parent.comp.townId}:${sub.file || sub.folder || 'orbit'}`,
        index: idx,
        compTownId: parent.comp.townId,
        label: sub.label,
        file: sub.file,
        folder: sub.folder,
        action: sub.action,
      });
    });
  }
  return { targets, parents };
}

function flightDuration(dist: number, returning: boolean) {
  const raw = (returning ? 0.30 : 0.34) + 0.13 * Math.sqrt(Math.max(0, dist));
  return clamp(raw, returning ? 0.34 : 0.38, returning ? 0.65 : 0.85);
}

function beginFlight(track: DroneTrack, toX: number, toY: number, phase: 'launching' | 'returning') {
  track.startX = track.x;
  track.startY = track.y;
  track.targetX = toX;
  track.targetY = toY;
  track.elapsed = 0;
  track.duration = flightDuration(Math.hypot(toX - track.x, toY - track.y), phase === 'returning');
  track.phase = phase;
}

function createActiveTrack(t: DroneTarget): DroneTrack {
  return {
    id: t.id, parentId: t.parentId, x: t.tx, y: t.ty, startX: t.tx, startY: t.ty, targetX: t.tx, targetY: t.ty,
    locationKey: t.locationKey, phase: 'active', elapsed: 0, duration: 0, index: t.index, compTownId: t.compTownId,
    label: t.label, file: t.file, folder: t.folder, action: t.action,
  };
}

function createLaunchingTrack(t: DroneTarget): DroneTrack {
  const track: DroneTrack = {
    id: t.id, parentId: t.parentId, x: t.parentX, y: t.parentY, startX: t.parentX, startY: t.parentY,
    targetX: t.tx, targetY: t.ty, locationKey: t.locationKey, phase: 'launching',
    elapsed: 0, duration: 0.45, index: t.index, compTownId: t.compTownId,
    label: t.label, file: t.file, folder: t.folder, action: t.action,
  };
  beginFlight(track, t.tx, t.ty, 'launching');
  return track;
}

function advanceDrone(track: DroneTrack, dt: number): number {
  if (track.phase === 'active' || dt <= 0) return 0;
  track.elapsed += dt;
  const u = clamp(track.elapsed / Math.max(0.05, track.duration), 0, 1);
  const e = easeTravel(u);
  track.x = track.startX + (track.targetX - track.startX) * e;
  track.y = track.startY + (track.targetY - track.startY) * e;
  if (u >= 1 && track.phase === 'launching') {
    track.phase = 'active';
    track.x = track.targetX;
    track.y = track.targetY;
  }
  return u;
}

function reconcileActiveDrone(track: DroneTrack, t: DroneTarget): boolean {
  track.index = t.index;
  track.compTownId = t.compTownId;
  track.label = t.label; track.file = t.file; track.folder = t.folder; track.action = t.action;
  if (track.phase === 'returning') {
    track.locationKey = t.locationKey;
    beginFlight(track, t.tx, t.ty, 'launching');
    return true;
  }
  if (track.locationKey !== t.locationKey && Math.hypot(t.tx - track.x, t.ty - track.y) > 0.35) {
    track.locationKey = t.locationKey;
    beginFlight(track, t.tx, t.ty, 'launching');
    return true;
  }
  track.locationKey = t.locationKey;
  track.targetX = t.tx;
  track.targetY = t.ty;
  if (track.phase === 'active') { track.x = t.tx; track.y = t.ty; }
  return false;
}

function toLiveDrone(track: DroneTrack, parent: { x: number; y: number }, u: number): LiveDrone {
  const inFlight = track.phase !== 'active';
  const arcLift = inFlight ? Math.sin(u * Math.PI) * 9 : 0;
  const alpha = track.phase === 'returning' ? Math.max(0.15, 1 - u * 0.75) : 1;
  return {
    id: track.id, parentId: track.parentId, parentX: parent.x, parentY: parent.y,
    x: track.x, y: track.y, arcLift, alpha, phase: track.phase, index: track.index, compTownId: track.compTownId,
    label: track.label, file: track.file, folder: track.folder, action: track.action,
  };
}

function stepReturningDrones(
  tracks: Map<string, DroneTrack>,
  seen: Set<string>,
  parents: Map<string, LiveExternalAgent>,
  timing: MotionTiming,
  out: LiveDrone[],
) {
  for (const [id, track] of [...tracks.entries()]) {
    if (seen.has(id)) continue;
    const parent = parents.get(track.parentId);
    if (timing.snapAll || !parent) { tracks.delete(id); continue; }
    let started = false;
    if (track.phase !== 'returning') {
      beginFlight(track, parent.x, parent.y, 'returning');
      started = true;
    } else {
      track.targetX = parent.x;
      track.targetY = parent.y;
    }
    const u = advanceDrone(track, started ? timing.freshDt : timing.existingDt);
    if (u >= 1) { tracks.delete(id); continue; }
    out.push(toLiveDrone(track, parent, u));
  }
}

function stepTargetDrone(
  tracks: Map<string, DroneTrack>,
  t: DroneTarget,
  timing: MotionTiming,
): LiveDrone {
  let track = tracks.get(t.id);
  let started = false;
  if (!track) {
    track = timing.snapAll ? createActiveTrack(t) : createLaunchingTrack(t);
    tracks.set(t.id, track);
    started = track.phase === 'launching';
  } else if (timing.snapAll) {
    track = createActiveTrack(t);
    tracks.set(t.id, track);
  } else {
    started = reconcileActiveDrone(track, t);
  }
  const u = advanceDrone(track, started ? timing.freshDt : timing.existingDt);
  return toLiveDrone(track, { x: t.parentX, y: t.parentY }, u);
}

export function createDroneMotion() {
  const tracks = new Map<string, DroneTrack>();
  let lastT: number | null = null;
  let lastEpoch: number | null = null;

  function step(
    liveAgents: LiveExternalAgent[],
    frames: Map<TownId, CompoundVillageFrame>,
    opts: MotionTimingInput,
  ): DroneMotionFrame {
    const timing = computeMotionTiming(lastT, lastEpoch, opts);
    lastT = opts.t;
    lastEpoch = opts.epochMs ?? null;

    const { targets, parents } = collectDroneTargets(liveAgents, frames);
    const seen = new Set<string>();
    const drones: LiveDrone[] = [];
    for (const t of targets) {
      if (seen.has(t.id)) continue;
      seen.add(t.id);
      drones.push(stepTargetDrone(tracks, t, timing));
    }
    stepReturningDrones(tracks, seen, parents, timing, drones);
    return { drones, moving: drones.some(d => d.phase !== 'active') };
  }

  return { step };
}

const SESSIONS = new WeakMap<AppState, ReturnType<typeof createDroneMotion>>();

export function stepDroneMotion(
  state: AppState,
  liveAgents: LiveExternalAgent[],
  frames: Map<TownId, CompoundVillageFrame>,
  opts: Pick<MotionTimingInput, 't' | 'nowMs' | 'still'> & { epochMs?: number | null },
): DroneMotionFrame {
  let session = SESSIONS.get(state);
  if (!session) {
    session = createDroneMotion();
    SESSIONS.set(state, session);
  }
  return session.step(liveAgents, frames, {
    ...opts,
    scrubbing: state.tlScrubbing,
    playing: state.tlPlaying,
    playbackSpeed: state.tlSpeed,
  });
}
