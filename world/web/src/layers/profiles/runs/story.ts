/** Hover and drawer copy for courtyard units and stations, phrased from each run's own story. */
import type { Expedition } from '../../../factory-types';
import { short } from '../../../format';
import { stallNotice } from '../../../host/status';
import { MOOD_RANK, moodBreakdown, plainNodeLabel, runStory, storyLine, type RunStory } from '../../../hud/run-live/run-story';
import { workTitle } from '../../../run-details';
import type { AppState, Selection } from '../../../world-types';
import { idleLabel, type FloorStation, type ProfileFactory } from '../model';
import { profileBayPose } from '../central';
import { plaqueRects } from '../plaque';
import { unitEvidence, type RunUnit } from '../units';

export function unitStory(item: ProfileFactory, unit: RunUnit, refNow: number): RunStory {
  return runStory(unit.run, refNow, { live: item.live, evidence: unitEvidence(unit) });
}

const moodOf = (u: RunUnit) => ({ mood: u.status, quiet: u.status === 'stalled' && !stallNotice(u.notice) });

/** `4 runs · 1 repairing, 1 quiet` for a station, or the whole compound without one. */
export function runsBreakdown(item: ProfileFactory, station?: FloorStation) {
  const runs = station ? station.runs : item.runs;
  return moodBreakdown(item.units.filter(u => runs.includes(u.run)).map(moodOf), runs.length);
}

/** Needs you, then stalled or quiet, then repairing, then healthy; ties keep their order. */
export function byAttention(item: ProfileFactory | undefined, runs: Expedition[]) {
  const rank = (run: Expedition) => {
    const unit = item?.units.find(u => u.run.run === run.run);
    return unit ? MOOD_RANK[unit.status] : MOOD_RANK.healthy;
  };
  return runs.map((run, i) => ({ run, i, rank: rank(run) }))
    .sort((a, b) => a.rank - b.rank || a.i - b.i).map(entry => entry.run);
}

export function stationTitle(node: FloorStation) {
  return plainNodeLabel(node.name) + (node.model ? ' · ' + node.model : '');
}

function profileOf(state: AppState, hit: Selection) {
  const town = state.world?.compounds.find(c => c.townId === hit.townId);
  return town?.profiles?.find(p => p.key === hit.itemId);
}

/** A run's courtyard unit, wherever the hit came from: the unit itself or a station it alone occupies. */
function unitOf(state: AppState, run: string) {
  for (const town of state.world?.compounds ?? []) {
    for (const item of town.profiles ?? []) {
      const unit = item.units.find(u => u.run.run === run);
      if (unit) return { item, unit };
    }
  }
}

/** Hover cards for the open compound's stations and run units, placed clear of the station plaques. */
export function profileTooltip(state: AppState, hit: Selection, refNow: number) {
  if (hit.layerId !== 'profiles') return null;
  if (hit.kind === 'layer:profile-station') {
    const item = profileOf(state, hit);
    const node = item?.stations.find(s => s.name === hit.step);
    if (!item || !node) return null;
    return { title: stationTitle(node), sub: runsBreakdown(item, node) || idleLabel(item), avoid: plaqueRects(state.cam, item, profileBayPose(item, state)) };
  }
  const found = hit.exp && unitOf(state, hit.exp.run);
  if (!found) return null;
  // Clear of the plaques, whose verdicts light up while the run is traced.
  return { title: short(workTitle(found.unit.run), 44), sub: storyLine(unitStory(found.item, found.unit, refNow)), avoid: plaqueRects(state.cam, found.item, profileBayPose(found.item, state)) };
}
