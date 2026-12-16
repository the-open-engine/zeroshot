/** Pure multi-level building drill-down target selection and reveal camera composition. */
import type { Camera, CameraPose } from './camera.js';
import type { ShotPlan } from './cameraman.js';
import type { Viewport } from './director.js';
import { P } from './iso-primitives.js';
import type { Building, District } from './layout/types.js';
import type { TownId } from './repository-bindings.js';
import { cameraViewRect } from './view-cull.js';
import { buildingBaseZ, ROOM_OPEN_MIN_SCALE, ROOM_OPEN_PX, ROOM_OPEN_SPAN } from './village-interior.js';
import {
  buildCompoundVillageFrame,
  isRealMultiBuildingDistrict,
  type VillageSnapshot,
} from './village-model.js';
import { findWardByPath, wardPresentAt } from './village-tree.js';
import type { Compound } from './world-types.js';

/** Share of moving frames spent on historical growth before drilling into the finished city. */
export const DRILL_GROWTH_SHARE = 0.56;
/** Minimum moving seconds needed to fit both growth replay and a readable drill-down. */
export const DRILL_MIN_MOVING_S = 6.0;

export interface DrillDownTarget {
  townId: TownId;
  buildingPath: string;
  buildingPose: CameraPose;
  roomPath?: string;
  roomPose?: CameraPose;
}

interface CandidateBuilding {
  district: District;
  sub: Building;
  path: string;
  loc: number;
}

function smootherstep(t: number) {
  const u = Math.max(0, Math.min(1, t));
  return u * u * u * (10 + u * (6 * u - 15));
}

/**
 * Zoom-coupled camera interpolation: pan proportional to visible world span (`1 / scale`)
 * so zooming in centers on the target before diving down and zooming out pulls straight up
 * before recentering on the city—never sweeping across empty grass.
 */
function zoomPanPose(a: CameraPose, b: CameraPose, t: number, viewport: Viewport): CameraPose {
  const u = Math.max(0, Math.min(1, t));
  const sa = Math.max(1e-6, a.scale);
  const sb = Math.max(1e-6, b.scale);
  const scale = sa * Math.pow(sb / sa, u);
  const spanDiff = 1 / sa - 1 / sb;
  const w = Math.abs(spanDiff) > 1e-6 ? (1 / sa - 1 / scale) / spanDiff : u;
  const acx = (viewport.w / 2 - a.x) / sa;
  const acy = (viewport.h / 2 - a.y) / sa;
  const bcx = (viewport.w / 2 - b.x) / sb;
  const bcy = (viewport.h / 2 - b.y) / sb;
  const cx = acx + (bcx - acx) * w;
  const cy = acy + (bcy - acy) * w;
  return { scale, x: viewport.w / 2 - cx * scale, y: viewport.h / 2 - cy * scale };
}

const TEST_PATH_RE = /(^|\/)(tests?|__tests__|specs?|fixtures?|mocks?|e2e|testdata)(\/|$)/i;

function isTestPath(path: string) {
  return TEST_PATH_RE.test(path);
}

function poseCenteredAt(wx: number, wy: number, wz: number, scale: number, viewport: Viewport): CameraPose {
  const [sx, sy] = P(wx, wy, wz);
  return { scale, x: viewport.w / 2 - sx * scale, y: viewport.h / 2 - sy * scale };
}

function makeCamera(pose: CameraPose, viewport: Viewport): Camera {
  return {
    x: pose.x,
    y: pose.y,
    scale: pose.scale,
    w: viewport.w,
    h: viewport.h,
    dpr: 1,
    userMoved: false,
    targetX: pose.x,
    targetY: pose.y,
    targetScale: pose.scale,
  };
}

function buildingDivePose(sub: Building, viewport: Viewport): CameraPose {
  const span = Math.max(0.22, (sub.rx + sub.ry) * 64);
  // Wide enough for a 100% open roof cutaway (>= 320px) while keeping child rooms
  // below ROOM_OPEN_PX so the second camera push visibly unfolds the inner room.
  const desiredPx = Math.max(350, Math.min(420, Math.min(viewport.w, viewport.h) * 0.39));
  const scale = Math.max(2.5, Math.min(24, desiredPx / span));
  return poseCenteredAt(sub.x, sub.y, buildingBaseZ(sub.masonry), scale, viewport);
}

interface RoomCandidate {
  path: string;
  wx: number;
  wy: number;
  rx: number;
  ry: number;
  floorZ: number;
  depth: number;
  loc: number;
  files: number;
  wardId: number;
}

function roomDivePose(room: RoomCandidate, minScale: number, viewport: Viewport): CameraPose {
  const span = Math.max(0.06, (room.rx + room.ry) * 64);
  const openPx = ROOM_OPEN_PX + ROOM_OPEN_SPAN + 44;
  const desiredPx = Math.max(openPx, Math.min(viewport.w, viewport.h) * 0.52);
  const scale = Math.max(minScale * 1.45, ROOM_OPEN_MIN_SCALE + 0.7, Math.min(48, desiredPx / span));
  return poseCenteredAt(room.wx, room.wy, room.floorZ, scale, viewport);
}

/** Candidate building paths in priority order so callers can prefetch their village tiles first. */
export function candidateDrillPaths(comp: Compound, limit = 10): string[] {
  const items: CandidateBuilding[] = [];
  for (const district of comp.districts) {
    if (isRealMultiBuildingDistrict(district)) {
      for (const sub of district.subs) {
        if (!sub.module?.path) continue;
        items.push({ district, sub, path: sub.module.path, loc: sub.module.loc || district.locAtT || 0 });
      }
    } else if (district.subs[0]) {
      items.push({ district, sub: district.subs[0], path: district.name, loc: district.locAtT || district.loc || 0 });
    }
  }
  items.sort((a, b) => (b.loc - a.loc) || a.path.localeCompare(b.path));
  return items.slice(0, limit).map(item => item.path);
}

function candidateBuildings(comp: Compound): CandidateBuilding[] {
  const items: CandidateBuilding[] = [];
  for (const district of comp.districts) {
    if (isRealMultiBuildingDistrict(district)) {
      for (const sub of district.subs) {
        if (!sub.module?.path) continue;
        items.push({ district, sub, path: sub.module.path, loc: sub.module.loc || district.locAtT || 0 });
      }
    } else if (district.subs[0]) {
      items.push({ district, sub: district.subs[0], path: district.name, loc: district.locAtT || district.loc || 0 });
    }
  }
  items.sort((a, b) => (b.loc - a.loc) || a.path.localeCompare(b.path));
  return items.slice(0, 12);
}

function collectRoomCandidates(
  frame: ReturnType<typeof buildCompoundVillageFrame>,
  snap: VillageSnapshot,
  epoch: number,
): RoomCandidate[] {
  const byPath = new Map<string, RoomCandidate>();
  for (const node of frame.nodes) {
    if (node.kind !== 'ward' || node.interior?.style !== 'room' || !node.ward) continue;
    byPath.set(node.path, {
      path: node.path,
      wx: node.wx,
      wy: node.wy,
      rx: node.interior.rx,
      ry: node.interior.ry,
      floorZ: node.interior.floorZ,
      depth: node.depth,
      loc: node.loc,
      files: node.files,
      wardId: node.ward.id,
    });
  }
  for (const shell of frame.shells ?? []) {
    for (const room of shell.rooms) {
      if (byPath.has(room.path)) continue;
      const ward = findWardByPath(snap.root, snap.tiles, room.path, [], { epoch, exact: false });
      if (!ward || !wardPresentAt(ward, epoch)) continue;
      byPath.set(room.path, {
        path: room.path,
        wx: (room.x0 + room.x1) * 0.5,
        wy: (room.y0 + room.y1) * 0.5,
        rx: (room.x1 - room.x0) * 0.5,
        ry: (room.y1 - room.y0) * 0.5,
        floorZ: shell.baseZ,
        depth: room.depth,
        loc: ward.loc ?? 0,
        files: ward.alive ?? ward.count,
        wardId: ward.id,
      });
    }
  }
  return [...byPath.values()];
}

function bestInnerRoom(
  comp: Compound,
  snap: VillageSnapshot,
  rooms: RoomCandidate[],
  baseScale: number,
  viewport: Viewport,
): { room: RoomCandidate; pose: CameraPose; score: number } | null {
  let best: { room: RoomCandidate; pose: CameraPose; score: number } | null = null;
  const ranked = [...rooms]
    .sort((a, b) => (b.loc - a.loc) || (b.files - a.files) || a.path.localeCompare(b.path))
    .slice(0, 6);
  for (const room of ranked) {
    if (!snap.tiles.has(room.wardId)) continue;
    const pose = roomDivePose(room, baseScale, viewport);
    const cam = makeCamera(pose, viewport);
    const frame = buildCompoundVillageFrame(comp, snap, cameraViewRect(cam), cam, { focused: true });
    const expanded = (frame.shells ?? []).some(s => s.rooms.some(r => r.path === room.path && r.expanded));
    if (!expanded) continue;
    const innerCrates = frame.nodes.filter(n => n.kind === 'file' && n.alpha > 0.25).length;
    const innerRooms = frame.nodes.filter(n => n.kind === 'ward' && n.interior?.style === 'room' && n.depth > room.depth).length;
    if (innerCrates === 0 && innerRooms === 0) continue;
    const score =
      (innerRooms > 0 ? 180 : 0) +
      Math.min(12, innerCrates) * 14 +
      Math.min(8, innerRooms) * 24 +
      Math.log10(Math.max(10, room.loc)) * 12 -
      (isTestPath(room.path) ? 260 : 0);
    if (!best || score > best.score) best = { room, pose, score };
  }
  return best;
}

/**
 * Inspect the compound at its active endpoint epoch against its loaded village atlas and
 * pick the richest multi-level building (and inner room, when nested folders exist) to drill into.
 */
export function selectDrillDownTarget(
  comp: Compound,
  snap: VillageSnapshot | undefined,
  viewport: Viewport,
): DrillDownTarget | null {
  if (!snap?.root || !comp.snap.founded) return null;
  const epoch = comp.epochMs ?? Infinity;
  let best: { target: DrillDownTarget; score: number } | null = null;
  for (const cand of candidateBuildings(comp)) {
    const ward = findWardByPath(snap.root, snap.tiles, cand.path, [], { epoch, exact: false });
    if (!ward || !wardPresentAt(ward, epoch) || !snap.tiles.has(ward.id)) continue;
    const buildingPose = buildingDivePose(cand.sub, viewport);
    const cam1 = makeCamera(buildingPose, viewport);
    const frame1 = buildCompoundVillageFrame(comp, snap, cameraViewRect(cam1), cam1, { focused: true });
    if (!frame1.shells?.length) continue;
    const rooms = collectRoomCandidates(frame1, snap, epoch);
    const crateNodes = frame1.nodes.filter(n => n.kind === 'file');
    if (!rooms.length && !crateNodes.length) continue;
    const inner = bestInnerRoom(comp, snap, rooms, buildingPose.scale, viewport);
    const score =
      (inner ? 1000 + inner.score : 0) +
      Math.min(6, rooms.length) * 45 +
      Math.min(12, crateNodes.length) * 12 +
      Math.log10(Math.max(10, cand.loc)) * 20 -
      (isTestPath(cand.path) ? 400 : 0);
    const target: DrillDownTarget = {
      townId: comp.townId,
      buildingPath: cand.path,
      buildingPose,
      roomPath: inner?.room.path,
      roomPose: inner?.pose,
    };
    if (!best || score > best.score) best = { target, score };
  }
  return best?.target ?? null;
}

interface DrillTiming {
  viewport: Viewport;
  growthShare: number;
  movingShare: number;
  closingOverview?: CameraPose;
}

function drillPoseAt(
  overview: CameraPose,
  closing: CameraPose,
  target: DrillDownTarget,
  d: number,
  viewport: Viewport,
): CameraPose {
  const u = Math.max(0, Math.min(1, d));
  if (target.roomPose) {
    // 2-level dive: settle on full city -> zoom into building (roof cutaway) -> beat -> zoom into inner room -> hold -> pull back
    if (u <= 0.08) return overview;
    if (u <= 0.34) return zoomPanPose(overview, target.buildingPose, smootherstep((u - 0.08) / 0.26), viewport);
    if (u <= 0.44) return target.buildingPose;
    if (u <= 0.64) return zoomPanPose(target.buildingPose, target.roomPose, smootherstep((u - 0.44) / 0.20), viewport);
    if (u <= 0.78) return target.roomPose;
    return zoomPanPose(target.roomPose, closing, smootherstep((u - 0.78) / 0.22), viewport);
  }
  // 1-level dive (shallow repo): settle -> zoom into building (roof cutaway + crates) -> hold -> pull back
  if (u <= 0.10) return overview;
  if (u <= 0.42) return zoomPanPose(overview, target.buildingPose, smootherstep((u - 0.10) / 0.32), viewport);
  if (u <= 0.68) return target.buildingPose;
  return zoomPanPose(target.buildingPose, closing, smootherstep((u - 0.68) / 0.32), viewport);
}

/**
 * Wrap a reveal shot plan with a post-growth multi-level drill-down dive and smooth
 * pull-back to the complete city before the closing hold.
 */
export function composeRevealWithDrillDown(
  base: ShotPlan & { count: number },
  target: DrillDownTarget,
  timing: DrillTiming,
): ShotPlan & { count: number } {
  const { viewport, growthShare, movingShare } = timing;
  const maxShot = Math.max(1, base.count - 1);
  const overview = base.camera(maxShot);
  const closing = timing.closingOverview ?? overview;
  const span = Math.max(1e-6, movingShare - growthShare);
  return {
    count: base.count,
    camera(shot: number) {
      const progress = shot / maxShot;
      if (progress <= growthShare) return base.camera(shot);
      if (progress >= movingShare) return closing;
      return drillPoseAt(overview, closing, target, (progress - growthShare) / span, viewport);
    },
    subject(shot: number) {
      const progress = shot / maxShot;
      if (progress > growthShare && progress < movingShare) return [target.townId];
      return base.subject(shot);
    },
    place: base.place,
  };
}
