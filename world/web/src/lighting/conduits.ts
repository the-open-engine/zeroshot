/** Relight Orbital energy routes to active districts and sites without redrawing roads or hidden surfaces. */
import { strokeMapBand, withFlattenedRoad } from '../road-surface';
import type { Compound, RenderEnv } from '../world-types';

export function conduitMask(env: RenderEnv, mask: CanvasRenderingContext2D) {
  if (!env.state.activeSkin?.tokens?.lighting?.conduits) return;
  mask.save();
  const { cam } = env;
  mask.setTransform(cam.dpr * cam.scale, 0, 0, cam.dpr * cam.scale, cam.dpr * cam.x, cam.dpr * cam.y);
  const path = (raw: number[][]) => withFlattenedRoad(mask, raw, pts => {
    strokeMapBand(mask, pts, { width: 0.16, color: '#ffffff' });
  });
  for (const comp of env.state.world?.compounds ?? []) {
    if (comp.isWorking) activePaths(comp).forEach(path);
  }
  mask.restore();
}
function activePaths(comp: Compound) {
  return [
    ...comp.districts.filter(d => comp.hotDistricts.has(d.name)).map(d => d.renderRoad ?? d.road),
    ...comp.sites.filter(site => !site.isQuiet).flatMap(site => site.renderRoads ?? site.allRoads),
  ];
}
