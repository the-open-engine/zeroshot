import type { GraphProfile, RunDetailsNodesItem } from '../../generated/snapshot';
import type { Expedition } from '../../factory-types';
import type { Position } from '../../layout/types';
import type { LayerTown } from '../types';
import { markBelts, routeBelts, type Belt } from './routes';
import { attention, awaitingNotice } from '../../host/status';
import { workCaption } from './caption';
import { packCourtyard, runUnits, type Courtyard, type RunUnit } from './units';
import { HALF_X, HALF_Y } from './zoom';
import { activityNotice, type ActivityNotice, type DiscoveryInput } from './discovery';
import { industrialAvenueSlot } from './central';
import { profileMatcher } from './matching';

/** A station's own flags are single-run verdicts. They stay clear while
 * several runs share the factory, whose verdicts live on each `RunUnit`. */
export interface FloorStation extends Position, RunDetailsNodesItem {
  col: number;
  runs: Expedition[];
  accepted?: boolean;
  rejected: boolean;
  repairing: boolean;
}

export interface ProfileFactory extends Position {
  townId: string;
  key: string;
  /** The declared graph this foundry draws. `profileMatcher` over a town's foundries decides ownership. */
  profile: GraphProfile;
  factoryId?: string;
  graphId?: string;
  output: Expedition[];
  approach?: number[][];
  attention?: string;
  name: string;
  stations: FloorStation[];
  belts: Belt[];
  runs: Expedition[];
  /** One courtyard unit per run in `runs`, in the same order. */
  units: RunUnit[];
  courtyard: Courtyard;
  /** Column centers along x, west to east, and their spacing. */
  columns: number[];
  step: number;
  size: number;
  live: boolean;
  active: boolean;
  caption: string;
  /** Live floors only: why an empty floor is not verified idle. */
  notice: ActivityNotice | null;
}
// The profiles layer owns this compound field, so core world types never import this layer.
declare module '../../world-scene-types' { interface Compound { profiles?: ProfileFactory[] } }

/** Clearance for the west intake and east output gates. */
const GATE_MARGIN = .34;
/** The first station row, in front of the back rail. */
const GANTRY_BACK = -HALF_Y + .44;

/** A station without runs is idle only after a verified live listing. Replay shows history. */
export const idleLabel = (p: ProfileFactory) => p.notice?.label ?? (p.live ? 'Idle' : 'No run recorded');

/** A stage is a column on the gantry, not an edge. Parallel and mutually
 * exclusive nodes share it, stacked from the back wall toward the courtyard. */
function layout(nodes: GraphProfile['nodes']) {
  const groups = new Map<number, GraphProfile['nodes']>();
  for (const node of nodes) {
    if (!groups.has(node.stage)) groups.set(node.stage, []);
    groups.get(node.stage)!.push(node);
  }
  const ordered = [...groups].sort(([a], [b]) => a - b).map(([, group]) => group);
  const step = 2 * (HALF_X - GATE_MARGIN) / ordered.length;
  const deepest = Math.max(...ordered.map(group => group.length));
  const pitch = Math.min(.46, 1.2 / Math.max(1, deepest - 1));
  const size = Math.min(1, step / .62, deepest > 1 ? pitch / .42 : 1);
  const columns = ordered.map((_, col) => -HALF_X + GATE_MARGIN + step * (col + .5));
  const stations: FloorStation[] = ordered.flatMap((group, col) => group.map((node, i) => ({
    ...node, col, x: columns[col], y: GANTRY_BACK + (i + (deepest - group.length) / 2) * pitch,
    runs: [], rejected: false, repairing: false,
  })));
  const front = GANTRY_BACK + (deepest - 1) * pitch + .4;
  return { stations, size, step, columns, front };
}

function unfinished(run: Expedition) {
  if (run.ended || run.endedAt || run.endedMs != null || run.runDetails?.endedAt != null) return false;
  return [run.state, run.outcome].every(state => !state || state === 'running');
}

/** Phases where a matched run still belongs on its floor. Between steps, while starting and
 * while suspended (for example awaiting input) the active list is briefly empty; the run then
 * stands under its latest stage instead of flickering out to a Field Wagon. */
const ON_FLOOR = new Set(['running', 'admitted', 'suspended']);

function isWorking(run: Expedition, live: boolean) {
  const d = run.runDetails;
  if (!run.run || !d || d.unavailable || !ON_FLOOR.has(d.phase ?? '') || d.result) return false;
  // Replay projects the details, while the outer run still carries its eventual outcome.
  return !live || unfinished(run);
}

function groupedRuns(profiles: GraphProfile[], runs: readonly Expedition[]) {
  const match = profileMatcher(profiles);
  const groups = new Map<GraphProfile, Map<string, Expedition>>();
  for (const run of runs) {
    const d = run.runDetails;
    const profile = d && run.run ? match(d) : undefined;
    if (!profile) continue;
    if (!groups.has(profile)) groups.set(profile, new Map());
    groups.get(profile)!.set(run.run, run);
  }
  return groups;
}

/** Light the stations the run is at. A step the profile lacks lights none; its unit stands in
 * the nearest earlier stage column (see `runUnits`). */
function attach(stations: FloorStation[], run: Expedition) {
  const active = new Set(run.runDetails!.active?.map(row => row.node));
  for (const station of stations) if (active.has(station.name)) station.runs.push(run);
}

/** Only an unambiguous single run may paint its verdicts onto the shared gantry. */
function markSingleRun(stations: FloorStation[], units: RunUnit[]) {
  if (units.length !== 1) return;
  const [unit] = units;
  for (const station of stations) {
    station.rejected = unit.rejected.includes(station.name);
    station.repairing = unit.repairing.includes(station.name);
    station.accepted = unit.accepted.includes(station.name);
  }
}

/** Live runs whose graph history could not be read. They may belong to any floor in the town. */
function unmatchedRuns(runs: readonly Expedition[]) {
  return runs.filter(run => {
    const d = run.runDetails;
    return run.run && d?.unavailable && !d.graphId && d.factoryId == null && d.phase === 'running' && unfinished(run);
  }).length;
}

function build(town: LayerTown, profile: GraphProfile, index: number, hostedIndex: number, hostedTotal: number, matches: Expedition[], notice: ActivityNotice | null): ProfileFactory {
  const live = town.folders!.liveMode;
  const { stations, size, step, columns, front } = layout(profile.nodes);
  const runs = matches.filter(run => {
    if (!isWorking(run, live)) return run.runDetails?.source === 'hosted' && attention(run.runDetails);
    attach(stations, run);
    return true;
  });
  const units = runUnits({ runs, stations, edges: profile.edges, live });
  const courtyard = packCourtyard(units, columns, step, front);
  const belts = markBelts(routeBelts(stations, profile.edges, step), units.flatMap(u => u.edges));
  markSingleRun(stations, units);
  const notices = runs.map(r => attention(r.runDetails)).filter(Boolean);
  const identity = profile.factoryId ? ['factory', profile.factoryId, profile.graphId] : profile.name;
  const baseR = Math.max(town.folders!.coreR + 2.5, town.folders!.liveOuterR + 0.8);
  const pos = profile.factoryId
    ? industrialAvenueSlot(town.cx, town.cy, baseR, hostedIndex, hostedTotal)
    : (() => {
        const angle = .35 + index * 2.39996;
        const radius = Math.max(town.folders!.coreR + 3, town.folders!.liveOuterR + 1);
        return { x: town.cx + radius * Math.cos(angle), y: town.cy + radius * Math.sin(angle) };
      })();
  return {
    profile, graphId: profile.graphId, output: [], factoryId: profile.factoryId, key: JSON.stringify([town.townId, identity]),
    attention: notices.find(awaitingNotice) ?? notices[0],
    townId: town.townId, name: profile.name,
    x: pos.x, y: pos.y,
    stations, size, runs, units, courtyard, columns, step, live, belts, active: stations.some(s => s.runs.length > 0),
    caption: workCaption(runs, units, live), notice: live ? notice : null,
  };
}

export function profileFactories(town: LayerTown, discovery: DiscoveryInput = {}) {
  if (!town.folders || town.f.error) return [];
  // Only profiles with stations become foundries, and only they can own runs, here and at the output dock.
  const profiles = town.f.graphProfiles?.filter(p => p.nodes.length);
  if (!profiles?.length) return [];
  const groups = groupedRuns(profiles, town.folders.runs);
  const notice = activityNotice(discovery, unmatchedRuns(town.folders.runs));
  const hostedTotal = profiles.filter(p => Boolean(p.factoryId)).length;
  let hostedCursor = 0;
  return profiles.map((profile, i) => {
    const hIdx = profile.factoryId ? hostedCursor++ : -1;
    return build(town, profile, i, hIdx, hostedTotal, Array.from(groups.get(profile)?.values() ?? []), notice);
  });
}
