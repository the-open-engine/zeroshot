/** Cross-repository relation identity, lookup and labels, shared by the map's roads and the HUD. */
import { type TownId, attachedTownId } from './repository-bindings.js';
import type { Factory, Relation } from './factory-types.js';
import type { AppState } from './world-types.js';
import { ROAD_GRADES } from './constants.js';

/** One end of a road: its repository, and the checkout's name when that is not the repository's own name. */
function endKey(repoId: string | undefined, name: string) {
  return repoId && !repoId.endsWith('/' + name) ? `${repoId}#${name}` : repoId ?? name;
}

/** Unique per pair of towns, so two checkouts of one repository never share a road. */
export function roadIdOf(r: Relation) { return `${endKey(r.fromRepoId, r.from)}=>${endKey(r.toRepoId, r.to)}`; }

export function endpointTownId(factories: Factory[], r: Relation, end: 'from' | 'to') {
  return attachedTownId(factories, { attachedTo: r[end], repoId: end === 'from' ? r.fromRepoId : r.toRepoId });
}

export function roadTypeLabel(r: Relation) {
  const g = r.kind === 'submodule' ? 3 : Math.min(2, Math.max(0, r.grade || 0));
  return (ROAD_GRADES[g] || ROAD_GRADES[0]).label;
}

export function roadCountTag(r: Relation) {
  const f = r.forward?.count || 0;
  const rev = r.reverse?.count || 0;
  if (r.kind === 'submodule') return f + rev > 0 ? `submodule · ${f + rev}f` : 'submodule';
  return r.mutual ? `${f}↔${rev}f` : `${f}f`;
}

export function roadTitle(r: Relation) { return `${r.from} ${r.mutual ? '↔' : '→'} ${r.to}`; }

export function roadSub(r: Relation) {
  const f = r.forward?.count || 0;
  const rev = r.reverse?.count || 0;
  const counts = r.mutual ? `${f} ↔ ${rev} refs` : `${f} ${f === 1 ? 'ref' : 'refs'}`;
  const subPath = r.kind === 'submodule' ? r.submodulePaths?.[0] : null;
  if (subPath) return `Submodule · ${subPath}${f + rev ? ' · ' + counts : ''}`;
  return counts;
}

export function relationById(state: AppState, id: string | undefined) {
  return (state.relations || []).find(r => roadIdOf(r) === id) || null;
}

export function relationsForFactory(state: AppState, townId: TownId) {
  return (state.relations || []).filter(r => endpointTownId(state.factories, r, 'from') === townId || endpointTownId(state.factories, r, 'to') === townId);
}
