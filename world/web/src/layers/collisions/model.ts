import { treeGrouping } from '../../village-layouts/tree';
import type { CollisionAgent, Collision } from '../../generated/snapshot';
export type { CollisionAgent, Collision } from '../../generated/snapshot';
/** Wire contract and pure navigation/placement for live edit conflicts. */
import { townIdOf, type TownId, attachedTownId } from '../../repository-bindings.js';
import type { Factory } from '../../factory-types';
import type { AppState, Selection, World } from '../../world-types';
import type { Position } from '../../layout/types';
import { siteBuilders } from '../../site-builders';
export interface CollisionMarker extends Position {
  collision: Collision; townId?: TownId; districtName?: string; z: number; units: Position[];
}
export function collisionTitle(c: Collision) { return c.scope === 'crossWorktree' ? 'Worktree overlap' : c.severity === 'file' ? 'File collision' : 'Folder overlap'; }
export function collisionSummary(c: Collision) { return `${c.agents.map(a => a.label).join(', ')} · ${c.paths.join(', ')}`; }

export function collisionTownId(
  factories: Factory[],
  collision: Pick<Collision, 'repoId' | 'settlement' | 'repoRoot'>,
) {
  return attachedTownId(factories, {
    repoId: collision.repoId,
    attachedTo: collision.settlement,
    repoRoot: collision.repoRoot,
  });
}

export function visibleCollisions(collisions: Collision[]) {
  return collisions.filter(c => c.severity === 'file');
}

function unitPositions(world: World, c: Collision): Position[] {
  return c.agents.flatMap<Position>(agent => {
    const ext = world.compounds.flatMap(comp => comp.extWorking).find(p => p.a.id === agent.agentId);
    if (ext) return [ext];
    const site = world.compounds.flatMap(comp => comp.sites).find(s => s.l.run === agent.run);
    if (site) return [siteBuilders(site).find(p => p.member.step === agent.step) || site];
    const exp = [...world.compounds, ...world.freeNodes].flatMap(n => n.exps).find(p => p.e.run === agent.run);
    return exp ? [exp] : [];
  });
}

export function collisionMarkers(state: Pick<AppState, 'world' | 'collisions' | 'tlLive'>): CollisionMarker[] {
  if (!state.tlLive || !state.world) return [];
  const world = state.world;
  const compoundFactories = world.compounds.map(c => c.f);
  const offsets = new Map<string, number>();
  return visibleCollisions(state.collisions || []).flatMap(collision => {
    const match = collisionTownId(compoundFactories, collision);
    const comp = world.compounds.find(c => c.townId === match);
    const free = world.freeNodes.find(n => n.exps.some(p => collision.agents.some(a => a.run === p.e.run)));
    const home = comp || free;
    if (!home) return [];
    const district = treeGrouping(comp?.f.layoutParents).deepestHolder(collision.paths, home.districts, d => d.name);
    const key = `${comp ? comp.townId : collision.settlement}:${district?.name || ''}`;
    const offset = offsets.get(key) || 0; offsets.set(key, offset + 1);
    return [{ collision, townId: comp?.townId, districtName: district?.name, x: district?.x ?? home.cx, y: district?.y ?? home.cy,
      z: (district?.subs[0]?.peakZ || 50) + 34 + offset * 38, units: unitPositions(world, collision) }];
  });
}

export function collisionAgentSelection(state: AppState, agent: CollisionAgent): Selection | null {
  if (agent.agentId) return externalSelection(state, agent.agentId);
  for (const f of state.factories) {
    const townId = townIdOf(f);
    const k = f.lanes?.findIndex(l => l.run === agent.run) ?? -1;
    if (k < 0) continue;
    const j = f.lanes![k].crew?.findIndex(m => m.step === agent.step) ?? -1;
    return j >= 0 ? { kind: 'worker', townId, k, j } : { kind: 'site', townId, k };
  }
  const exp = state.expeditions.find(e => e.run === agent.run);
  return exp ? { kind: 'expedition', exp, step: agent.step || undefined } : null;
}

function externalSelection(state: AppState, id: string): Selection | null {
  const current = state.externalAgents.find(a => a.id === id);
  if (!current) return null;
  const townId = attachedTownId(state.factories, current);
  return { kind: 'external', agentId: id, townId: townId !== '' ? townId : undefined };
}
