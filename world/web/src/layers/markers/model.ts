import { treeGrouping } from '../../village-layouts/tree';
import type { Marker } from '../../generated/snapshot';
export type { Marker } from '../../generated/snapshot';
/** Timestamped tool facts. Projection and placement run at world rebuilds, never in draw hooks. */
import { townIdOf, type TownId, attachedTownId } from '../../repository-bindings.js';
import type { Factory } from '../../factory-types';
import type { AppState, Compound } from '../../world-types';
import type { Position } from '../../layout/types';
import { AGENT_R, Spots, workplaceOf, type Workplace } from '../../agent-workplaces';
import { GroundSpace } from '../../ground-space';
import { townFootprintR } from '../../math';
export interface PlacedMarker extends Position { marker: Marker; townId: TownId; title: string }
// The markers layer owns these world fields, so core world types never import this layer.
declare module '../../world-scene-types' { interface World { markers?: PlacedMarker[]; markerNextAt?: number } }
export const MOMENT_MS = 5 * 60 * 1000;
const indexes = new WeakMap<Marker[], { marker: Marker; from: number; to: number }[]>();
export function markerTimes(markers: Marker[]) {
  let indexed = indexes.get(markers);
  if (!indexed) {
    indexed = markers.map(marker => ({ marker, from: Date.parse(marker.at), to: marker.until ? Date.parse(marker.until) : Date.parse(marker.at) + MOMENT_MS }))
      .filter(m => Number.isFinite(m.from) && Number.isFinite(m.to) && m.to >= m.from);
    indexes.set(markers, indexed);
  }
  return indexed;
}
/** Only collector-made Git tag markers are releases; markers posted by tools keep their flag, whatever their kind. */
export function isReleaseMarker(m: Marker) {
  return m.source === 'git-tags' && m.kind === 'release';
}
export function markerFactory(factories: Factory[], m: Marker) {
  if (m.repoId || m.attachedTo) return attachedTownId(factories, m);
  const candidates = factories.filter(f => f.repoId === m.repo || f.repoRoot === m.repo || f.checkoutRoot === m.repo);
  return candidates.length === 1 ? townIdOf(candidates[0]) : '';
}
export function visibleMarkers(markers: Marker[], at: number, exposure = 0) {
  return markerTimes(markers).filter(m => at >= m.from && at <= Math.max(m.to, m.from + exposure)).map(m => m.marker);
}
export function nextMarkerTime(markers: Marker[], now: number) {
  let next = Infinity;
  for (const m of markerTimes(markers)) for (const boundary of [m.from, m.to + 1]) if (boundary > now) next = Math.min(next, boundary);
  return next;
}
function workplace(c: Compound, m: Marker): Workplace {
  const d = treeGrouping(c.f.layoutParents).deepestHolder(m.path ?? [], c.districts, d => d.name);
  const square: Workplace = { key: '', x: c.cx, y: c.cy, rx: 0, ry: 0, pad: townFootprintR(c.maturity), district: null, own: false };
  const w = workplaceOf({ folder: d?.name, workPath: m.path }, c.districtMap, square);
  return { ...w, key: `${c.townId}:${w.key}` };
}
function take(spots: Spots, w: Workplace, occupied: GroundSpace) {
  for (let k = 0, p = spots.get(w, 0); p; p = spots.get(w, ++k)) if (occupied.clear(p, AGENT_R)) return p;
  return spots.overflow(w, occupied);
}
function markerTitle(marker: Marker) {
  const severity = { info: 'Info', ok: 'OK', warn: 'Warning', error: 'Error' }[marker.severity || 'info'];
  return `${severity} · ${marker.label || marker.kind}`;
}
/** Called after trees and coast too. Markers never add to lasting ground or camera bounds. */
export function placeMarkers(state: AppState, compounds: Compound[], floor: { ground: GroundSpace; streets: number[][] }, at: number) {
  const occupied = new GroundSpace();
  for (const c of compounds) for (const p of [...c.extWorking, ...(c.extBench?.seats ?? []), ...c.exps]) occupied.add({ ...p, r: AGENT_R });
  const spots = new Spots(floor), byTown = new Map(compounds.map(c => [c.townId, c]));
  // Git tag releases fly as one banner per town hall (layers/releases), never as a flag per tag.
  return visibleMarkers(state.markers || [], at, state.tlExposureMs || 0).filter(m => !isReleaseMarker(m)).sort((a, b) => a.id.localeCompare(b.id)).flatMap(marker => {
    const townId = markerFactory(state.factories, marker), c = byTown.get(townId);
    if (!c) return [];
    const p = take(spots, workplace(c, marker), occupied);
    occupied.add({ ...p, r: AGENT_R });
    return [{ ...p, marker, townId, title: markerTitle(marker) }];
  });
}
