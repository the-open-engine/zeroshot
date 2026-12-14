/** Collect light footprints at the actual draw transform, including moving workers and lifted buildings. */
import { P } from '../iso-primitives';
import { townRx, townTall } from '../math';
import type { SkinHooks } from '../skin-types';
import type { RenderEnv } from '../world-types';

export interface LightSource { x: number; y: number; radius: number; alpha: number; beacon: boolean }
export function collectLightSources<G>(env: RenderEnv, base: SkinHooks<G>, lights: LightSource[], strength: number): SkinHooks<G> {
  if (strength <= 0) return base;
  const active = new Set(env.state.world?.compounds.filter(c => c.isWorking).map(c => c.townId));
  function add(x: number, y: number, z: number, radius: number, beacon = false) {
    const [px, py] = P(x, y, z);
    const m = env.ctx.getTransform();
    const sx = m.a * px + m.c * py + m.e, sy = m.b * px + m.d * py + m.f;
    const r = radius * Math.hypot(m.a, m.b);
    if (sx + r < 0 || sy + r < 0 || sx - r > env.canvas.width || sy - r > env.canvas.height) return;
    lights.push({ x: sx, y: sy, radius: Math.max(1, r), alpha: env.ctx.globalAlpha, beacon });
  }
  return {
    ...base,
    drawTownCenter(g, comp, t) {
      base.drawTownCenter(g, comp, t);
      if (comp.isWorking && comp.snap.founded && !comp.f.error) {
        add(comp.cx, comp.cy, townTall(comp.maturity) * 0.5, townRx(comp.maturity) * 64 + 24);
      }
    },
    drawDistrictStructure(g, item, t) {
      base.drawDistrictStructure(g, item, t);
      if (item.isHot && (item.townId === '' || active.has(item.townId))) add(item.sub.x, item.sub.y, item.sub.tall * 0.5, (item.sub.rx + item.sub.ry) * 32 + item.sub.tall);
    },
    drawConstructionSite(g, site, comp, t) {
      base.drawConstructionSite(g, site, comp, t);
      if (!site.isQuiet) add(site.x, site.y, 12, 44, true);
    },
    drawCampfire(g, camp, t) {
      base.drawCampfire(g, camp, t);
      if (camp.lit) add(camp.x, camp.y, 5, 25, true);
    },
    drawExternalWorker(g, worker, t) {
      base.drawExternalWorker(g, worker, t);
      add(worker.x, worker.y, 11, 19, true);
    },
    drawCrewWorker(g, worker, t) {
      base.drawCrewWorker(g, worker, t);
      add(worker.x, worker.y, 11, 19, true);
    },
    drawMetaTower(g, tower, t) {
      base.drawMetaTower(g, tower, t);
      if (tower.on) add(tower.x, tower.y, 25, 64);
    },
    drawExpeditionTent(g, item, t) {
      base.drawExpeditionTent(g, item, t);
      add(item.x, item.y, 8, 24, true);
    },
  };
}
