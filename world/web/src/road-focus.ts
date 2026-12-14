import type { RoadFocus, RoadHighlight, RoadLayer } from './skin-types.js';
import type { AppState, Compound, RepoRoad } from './world-types.js';

const NO_ROAD_FOCUS: RoadFocus = Object.freeze({ roadId: null, townId: '' });
const STEADY_ROAD: RoadHighlight = Object.freeze({ highlight: false, dimmed: false });

export function activeRelationFocus(_state: AppState) {
  return NO_ROAD_FOCUS;
}

export function isRoadFocused(road: RepoRoad, focus: RoadFocus) {
  if (road.id === focus.roadId) return true;
  if (focus.roadId != null && road.carries?.includes(focus.roadId)) return true;
  return focus.townId !== '' && (road.fromTownId === focus.townId || road.toTownId === focus.townId);
}

export function forEachGroundRoad(roads: RepoRoad[], _focus: RoadFocus, draw: (road: RepoRoad, style: RoadHighlight) => void) {
  for (const road of roads) {
    if (!road.onGround) continue;
    draw(road, STEADY_ROAD);
  }
}

/** Collect a compound's local organic road layers sorted by ascending grade for layered junction draws. */
export function compoundLocalRoads(comp: Compound): RoadLayer[] {
  const ruin = comp.ruin || 0;
  const items: RoadLayer[] = [
    ...[comp.approaches, comp.pipelineRoads, comp.outpostRoads].flatMap(lanes => lanes ?? []).map(pts => ({ pts, grade: 0, ruin })),
    ...comp.districts.map(d => ({ pts: d.renderRoad ?? d.road, grade: d.roadGrade, ruin })),
  ];
  if (comp.camp?.road) items.push({ pts: comp.camp.renderRoad ?? comp.camp.road, grade: 0, ruin });
  // Work sites are lanes: a spur is never wider than the street it leaves, so it fuses at the junction.
  for (const s of comp.sites) {
    for (const pts of s.renderRoads ?? s.allRoads) items.push({ pts, grade: 0, ruin: 0 });
    if (s.camp?.road) items.push({ pts: s.camp.renderRoad ?? s.camp.road, grade: 0, ruin: 0 });
  }
  return items.sort((a, b) => (a.grade ?? 0) - (b.grade ?? 0));
}
