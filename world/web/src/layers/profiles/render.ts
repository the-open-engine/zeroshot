/** World (Illuminated Atlas) default profile factory painter. */
import type { LayerGeometry } from '../types';
import { worldBackWalls, worldFrontWalls, worldGantry, worldGround, worldPaint, worldRoof } from './building';
import { worldCart } from './carts';
import { WORLD_PLAQUE, worldPackets } from './floor';
import { paintProfileFactory } from './floor-common';
import type { ProfileFactory } from './model';
import { conveyors } from './conveyors';
import { drawStationCrew, stationCrew } from './worker';

export function drawFactory(g: LayerGeometry, item: ProfileFactory, t: number) {
  const p = worldPaint(g.ctx, g.cam.scale, g.tokens?.canvas);
  paintProfileFactory(g, item, t, {
    shadowHeight: 14,
    ground: (_ctx, item) => worldGround(p, item),
    backWalls: (_ctx, item, state) => worldBackWalls(p, item, state),
    gantry: (_ctx, item, state) => worldGantry(p, item, state),
    belts(ctx, item, t, lit) {
      conveyors(ctx, item, t, lit);
      worldPackets(ctx, item, t);
    },
    station(ctx, node, size, t) {
      const comp = g._env.state.world?.compounds.find(c => c.townId === item.townId);
      if (!comp) return;
      ctx.save();
      ctx.scale(size * .68, size * .68);
      drawStationCrew(g, comp, stationCrew(item, node, item.stations.indexOf(node)), t);
      ctx.restore();
    },
    unit: worldCart,
    frontWalls: (_ctx, item) => worldFrontWalls(p, item),
    roof: (_ctx, item) => worldRoof(p, item),
    plaque: WORLD_PLAQUE,
  });
}
