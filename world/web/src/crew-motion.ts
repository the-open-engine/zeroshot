/** Stateful real-motion engine for dark-factory lane crews (campfire <-> construction site <-> step handoffs). */
import { type TownId } from './repository-bindings.js';
import type { CrewMember } from './activity-types.js';
import type { Seat, Site } from './layout/types.js';
import type { AppState, Compound, World } from './world-types.js';
import { crewOf } from './math.js';
import { siteBuilders } from './site-builders.js';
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

export interface CrewTarget {
  id: string;
  comp: Compound;
  townId: TownId;
  k: number;
  j: number;
  wi: number;
  member: CrewMember;
  site?: Site;
  seat?: Seat;
  x: number;
  y: number;
  districtName?: string;
  locationKey: string;
  mode: 'seated' | 'working';
}

export interface LiveCrewActor {
  id: string;
  comp: Compound;
  townId: TownId;
  k: number;
  j: number;
  wi: number;
  member: CrewMember;
  site?: Site;
  seat?: Seat;
  x: number;
  y: number;
  dx: number;
  dy: number;
  phase: 'seated' | 'walking' | 'working';
  stepPhase: number;
  speedNorm: number;
  faceX: number;
  settle: number;
}

export interface CrewMotionFrame {
  actors: LiveCrewActor[];
  byId: ReadonlyMap<string, LiveCrewActor>;
  moving: boolean;
}

const MIN_WALK_DIST = 0.32;

export function crewMotionKey(factory: string, lane: string, step: string) {
  return `${factory}:${lane}:${step}`;
}

function pushSeatedCrew(
  comp: Compound,
  seats: Seat[] | undefined,
  locationKey: string,
  out: CrewTarget[],
  site?: Site,
) {
  for (const seat of seats || []) {
    if (seat.m.active) continue;
    out.push({
      id: crewMotionKey(comp.f.factory, seat.l.lane, seat.m.step),
      comp, townId: comp.townId, k: seat.k, j: seat.j, wi: 0, member: seat.m, site, seat,
      x: seat.x, y: seat.y, districtName: site?.district?.name, locationKey, mode: 'seated',
    });
  }
}

export function collectCrewTargets(world: World): CrewTarget[] {
  const out: CrewTarget[] = [];
  for (const comp of world.compounds) {
    for (const site of comp.sites) {
      const allCrew = crewOf(site.l);
      siteBuilders(site).forEach(({ member, x, y }, wi) => {
        out.push({
          id: crewMotionKey(comp.f.factory, site.l.lane, member.step),
          comp, townId: comp.townId, k: site.k, j: Math.max(0, allCrew.indexOf(member)), wi, member, site,
          x, y, districtName: site.district?.name,
          locationKey: `site:${comp.townId}:${site.k}:${site.district?.name || ''}:${wi}`,
          mode: 'working',
        });
      });
      pushSeatedCrew(comp, site.camp?.seats, `sitecamp:${comp.townId}:${site.k}`, out, site);
    }
    pushSeatedCrew(comp, comp.camp?.seats, `camp:${comp.townId}`, out);
  }
  return out;
}

function reconcileCrewTrack(track: WalkTrack, world: World, target: CrewTarget): boolean {
  if (track.locationKey === target.locationKey) {
    reconcileSameKey(track, target);
    return false;
  }
  if (Math.hypot(target.x - track.x, target.y - track.y) < MIN_WALK_DIST) {
    snapWalkTrack(track, target);
    return false;
  }
  startWalkTrack(track, world, target);
  return true;
}

function stepCrewActor(
  tracks: Map<string, WalkTrack>,
  world: World,
  target: CrewTarget,
  timing: MotionTiming,
): LiveCrewActor {
  let track = tracks.get(target.id);
  if (!track) {
    track = createWalkTrack(target);
    tracks.set(target.id, track);
  } else if (timing.snapAll) {
    snapWalkTrack(track, target);
  } else {
    const started = reconcileCrewTrack(track, world, target);
    advanceWalkTrack(track, target, started ? timing.freshDt : timing.existingDt);
  }
  return {
    id: target.id, comp: target.comp, townId: target.townId, k: target.k, j: target.j, wi: target.wi,
    member: target.member, site: target.site, seat: target.seat,
    x: track.x, y: track.y, dx: track.dx, dy: track.dy,
    phase: track.phase, stepPhase: track.stepPhase, speedNorm: track.speedNorm, faceX: track.faceX, settle: track.settle,
  };
}

export function createCrewMotion() {
  const tracks = new Map<string, WalkTrack>();
  let lastT: number | null = null;
  let lastEpoch: number | null = null;
  let lastFrame: CrewMotionFrame = { actors: [], byId: new Map(), moving: false };

  function step(world: World, opts: MotionTimingInput): CrewMotionFrame {
    const timing = computeMotionTiming(lastT, lastEpoch, opts);
    lastT = opts.t;
    lastEpoch = opts.epochMs ?? null;
    const { list: actors, byId } = stepTrackCollection(tracks, collectCrewTargets(world), t => stepCrewActor(tracks, world, t, timing));
    lastFrame = { actors, byId, moving: actors.some(a => a.phase === 'walking' || a.settle < 1) };
    return lastFrame;
  }

  return { step, frame: () => lastFrame };
}

const SESSIONS = new WeakMap<AppState, ReturnType<typeof createCrewMotion>>();

export function stepCrewMotion(
  state: AppState,
  world: World,
  opts: Pick<MotionTimingInput, 't' | 'nowMs' | 'still'>,
): CrewMotionFrame {
  let session = SESSIONS.get(state);
  if (!session) {
    session = createCrewMotion();
    SESSIONS.set(state, session);
  }
  return session.step(world, {
    ...opts,
    scrubbing: state.tlScrubbing,
    playing: state.tlPlaying,
    playbackSpeed: state.tlSpeed,
    epochMs: world.epochMs,
  });
}

export function liveCrewPose(state: AppState, key: string): LiveCrewActor | undefined {
  return SESSIONS.get(state)?.frame().byId.get(key);
}
