/** A town's Git tag releases: one banner at its hall instead of a flag per tag. */
import { registerLayer } from '../catalog';
import type { Layer } from '../types';
import { bannerGround, placeReleases, type PlacedRelease } from './model';
import { WORLD_BANNER, bannerFrame, drawRelease } from './render';

export const releaseLayer: Layer<PlacedRelease> = {
  id: 'releases', lifetime: 'passing', phase: 'landscape',
  key: item => item.townId, position: item => item, townId: item => item.townId,
  derive: ({ state, world, at }) => placeReleases(state, world.compounds, at),
  // Passing ground only: marker flags placed after this stand clear of the pole and the ground under the cloth,
  // so a tool's flag never reads as part of the release. Lasting ground, streets and trees are untouched.
  claim(ground, items) {
    for (const item of items) for (const c of bannerGround(item)) ground.add(c);
  },
  draw: drawRelease,
  hits(env, item) {
    const { tx, ty, cloth } = bannerFrame(env.ctx, env.cam, item, WORLD_BANNER);
    const w = cloth.w + cloth.tail, h = cloth.h, n = Math.max(1, Math.round(w / h));
    // Points spaced along the cloth cover its text and +N count without reaching far above or below it.
    for (let k = 0; k < n; k++) {
      env.hits.addPoint({ kind: 'marker', markerId: item.marker.id, townId: item.townId, x: tx + (w * (k + 0.5)) / n, y: ty + h / 2,
        r: Math.max(8, Math.hypot(w / n, h) / 2), label: `Release ${item.marker.label || item.text}`, sub: item.marker.at });
    }
  },
};

registerLayer(releaseLayer);
