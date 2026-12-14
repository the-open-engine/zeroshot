import { districtSelection } from './village-labels';
/** Resolve stable script ids against the current snapshot, never a stored factory index. */
import { townIdOf, attachedTownId } from './repository-bindings.js';
import type { AppState, Selection } from './world-types';
import type { Bounds } from './camera';
import { externalAgentsAt } from './projection';
import { replayEpoch } from './timeline-state';
import { externalAgentBounds } from './agent-focus-bounds';

interface Target { selection: Selection; bounds?: Bounds }
const around = (p: { x: number; y: number }, r = 2): Bounds =>
  ({ x1: p.x - r, x2: p.x + r, y1: p.y - r, y2: p.y + r, topZ: 35 });

function repositoryTargets(state: AppState, id: string): Target[] {
  return state.factories.flatMap((f) => {
    const townId = townIdOf(f);
    const comp = state.world?.compounds.find(c => c.townId === townId);
    if ([f.repoId, f.repoRoot, f.factory].includes(id)) {
      return [{ selection: { kind: 'factory', townId }, bounds: comp?.bounds ?? state.world?.metas.find(m => m.townId === townId)?.bounds }];
    }
    const folders = comp?.f.layoutTree ? comp.districts : f.folders ?? [];
    return folders.filter(folder => f.repoRoot && `${f.repoRoot.replace(/\/$/, '')}/${folder.name}` === id)
      .map(folder => {
        const district = comp?.districts.find(d => d.name === folder.name);
        return { selection: district?.layout ? districtSelection(townId, district) : { kind: 'folder', townId, folder } as Selection,
          bounds: district && around(district, district.radius + 0.5) };
      });
  });
}

function agentTarget(state: AppState, id: string): Target[] {
  return externalAgentsAt(state, replayEpoch(state)).filter(a => a.id === id).map(agent => {
    const townId = attachedTownId(state.factories, agent);
    return { selection: { kind: 'external', agentId: id, agent, townId: townId !== '' ? townId : undefined },
      bounds: externalAgentBounds(state, id) };
  });
}

export function resolveDevTarget(state: AppState, id: string): Target {
  if (typeof id !== 'string' || !id) throw new Error('select/focus requires a stable string id');
  const matches = [...repositoryTargets(state, id), ...agentTarget(state, id)];
  if (matches.length !== 1) throw new Error(`${matches.length ? 'Ambiguous' : 'Unknown'} map id: ${id}`);
  return matches[0];
}
