/** Meta towers: a repository whose agents work on other repositories stands beside the towns it targets. */
import { type TownId, factoryById } from '../repository-bindings.js';
import type { Factory } from '../factory-types.js';
import type { MetaTarget } from './types.js';
import type { MetaTower } from '../world-types.js';
import { agentColor, hairColor } from '../format.js';
import { type GroundSpace, offset } from '../ground-space';
import { crewOf, strSeed } from '../math.js';
import { factoryStateAt, projectFactoryAt } from '../projection.js';

interface MetaEnv { factories: Factory[]; ground: GroundSpace; liveMode: boolean; epochMs: number | null }
/** A placed tower before its crew arrives. */
export interface TowerPlot { townId: TownId; f: Factory; pf: Factory; depth: number; targets: MetaTarget[]; visible: boolean; x: number; y: number }

function metaPosition(d: number, targets: MetaTarget[], mi: number, singleTargetCounts: Map<TownId, number>) {
  if (d === 1 && targets.length === 1) {
    const t = targets[0];
    const idx = singleTargetCounts.get(t.townId) || 0;
    singleTargetCounts.set(t.townId, idx + 1);
    const at = offset({ x: t.cx, y: t.cy }, 2.72 + idx * 0.45, Math.max(5.8, (t.liveOuterR || t.outerR) * 0.85));
    return [at.x, at.y];
  }
  if (targets.length >= 1) {
    return [targets.reduce((s, t) => s + t.cx, 0) / targets.length + (mi % 2 ? 2.4 : 0), Math.min(...targets.map(t => t.cy)) - 7.2 - (d - 1) * 3.4];
  }
  return [-7, mi * 4.5];
}

/**
 * Stand each tower by its targets. A tower lasts as long as its repository, so it claims ground with the towns'
 * folders, before any building site, camp or queue comes and goes. `byName` needs each town's centre and folder reach.
 */
export function placeMetaTowers(metaTowns: TownId[], depths: Map<TownId, number>, env: MetaEnv, byName: Map<string, MetaTarget>): TowerPlot[] {
  const singleTargetCounts = new Map<TownId, number>();
  return metaTowns.map((townId, mi) => {
    const f = factoryById(env.factories, townId);
    const targets = (f.targets || []).map(name => byName.get(name)).filter(t => t != null);
    const visible = factoryStateAt(f, env.epochMs).founded && (!targets.length || targets.some(t => t.founded));
    const [px, py] = metaPosition(depths.get(townId)!, targets, mi, singleTargetCounts);
    const { x, y } = visible ? env.ground.place({ x: px, y: py }, 1.48) : { x: px, y: py };
    byName.set(f.factory, { cx: x, cy: y, townId, outerR: 2.4, founded: visible });
    return { townId, f, pf: projectFactoryAt(f, env.epochMs), depth: depths.get(townId)!, targets, visible, x, y };
  });
}

/** Seat each tower's crew: what comes and goes with its runs, placed with the rest of the work. */
export function crewMetaTowers(towers: TowerPlot[], env: MetaEnv): MetaTower[] {
  return towers.map(({ townId, f, pf, depth, targets, visible, x, y }) => {
    const lane0 = (pf.lanes || [])[0];
    const metaWorking = (pf.lanes || []).some(l => l.state === 'running');
    const allMetaAgents = visible && lane0 ? crewOf(lane0).map((m, j) => ({ m, j })).filter(({ m }) => m.kind !== 'script') : [];
    const activeCrew = allMetaAgents.filter(({ m }) => m.active);
    const positionedCrew = activeCrew.map((item, i) => ({ ...item, ...env.ground.place({ x: x + 1.25 + i * 0.70, y: y + 1.1 }, 0.32) }));
    const metaSeats = allMetaAgents.filter(({ m }) => !m.active).map(({ m, j }, idx) => {
      const off = (idx - (allMetaAgents.length - 1) / 2) * 0.56;
      return {
        ...env.ground.place({ x: x + 1.05 + off * 0.72, y: y + 1.08 - off * 0.55 }, 0.32), ang: 0.6, townId, k: 0, j, l: lane0, m, multiLane: false,
        laneIdle: !metaWorking, color: agentColor(m, true), hair: hairColor(m.step),
        seed: strSeed(`${f.factory}:0:${m.step}`) % 100, stone: true,
      };
    });
    const crew = [...positionedCrew, ...metaSeats];
    return {
      townId, f, pf, depth, x, y, targets, activeCrew: positionedCrew, metaSeats, liveMode: env.liveMode, epochMs: env.epochMs,
      visible, on: metaWorking, failed: !metaWorking && Boolean(pf.lastRunFailed),
      bounds: { x1: Math.min(x - 2.6, ...crew.map(p => p.x - 1)), y1: Math.min(y - 2.5, ...crew.map(p => p.y - 1)), x2: Math.max(x + 2.8, ...crew.map(p => p.x + 1)), y2: Math.max(y + 2.6, ...crew.map(p => p.y + 1)) },
    };
  });
}
