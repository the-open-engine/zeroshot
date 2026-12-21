import { agentColor, hairColor } from '../../format';
import { strSeed } from '../../math';
import { drawRestingFigure } from '../../render-figures';
import { drawCrate } from '../../render-props';
import { drawCrewWorker } from '../../render-sites';
import type { Seat } from '../../layout/types';
import type { SkinGeometry } from '../../skin-geometry';
import type { SkinnedCrewWorker } from '../../skin-types';
import type { Compound } from '../../world-types';
import type { LayerGeometry } from '../types';
import type { FloorStation, ProfileFactory } from './model';

export type StationCrew =
  | { seat: Seat }
  | { worker: Omit<SkinnedCrewWorker, 'comp'>; crate: Compound['yardCrates'][number] };

/** Use the map's crew in station-local tile coordinates. Negative lane keys
 * keep unrelated outdoor selections from highlighting the same step. A crew only
 * sleeps when the floor is verified idle; unknown activity keeps them upright. */
export function stationCrew(item: Pick<ProfileFactory, 'townId' | 'name' | 'notice'>, node: FloorStation, j: number): StationCrew {
  const { townId, name: profile } = item;
  const { name: step, kind, stage, model, runs } = node;
  const member = { step, stage, model, active: !!runs.length, graphKind: kind === 'verifier' ? 'verifier' : 'worker' };
  const at = { townId, k: -1, j };
  if (!runs.length) {
    return { seat: {
      ...at, x: 0, y: 0, ang: 0, m: member, l: { lane: profile, state: 'idle' },
      laneIdle: !item.notice && !node.rejected && !node.accepted, multiLane: false, stone: true, color: agentColor(member), hair: hairColor(step),
      seed: strSeed(`${townId}:${profile}:${step}`) % 100,
    } };
  }
  const target = { x: .1, y: -.1 };
  return {
    worker: { ...at, x: -.09, y: .09, wi: 1 + j % 3, member, working: true, workTarget: { ...target, z: 7.5 } },
    crate: { ...target, n: j, h: { id: runs[0].run, title: runs[0].title } },
  };
}

function hasKit(g: LayerGeometry): g is SkinGeometry {
  return 'P' in g;
}

export function stationCrate(g: LayerGeometry, crate: Compound['yardCrates'][number], townId: string) {
  const skin = g._env.state.activeSkin;
  if (skin && hasKit(g)) return skin.hooks.drawCrate(g, crate, townId);
  drawCrate(g._env, crate);
}

export function drawStationCrew(g: LayerGeometry, comp: Compound, crew: StationCrew, t: number) {
  const env = g._env;
  const skin = env.state.activeSkin;
  if ('crate' in crew) stationCrate(g, crew.crate, comp.townId);
  if (skin && hasKit(g)) {
    const { hooks } = skin;
    if ('seat' in crew) return hooks.drawRestingFigure(g, crew.seat, t);
    return hooks.drawCrewWorker(g, { ...crew.worker, comp }, t);
  }
  if ('seat' in crew) return drawRestingFigure(env, crew.seat, t);
  drawCrewWorker(env, { ...crew.worker, comp }, t);
}
