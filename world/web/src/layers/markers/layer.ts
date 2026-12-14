import { registerLayer } from '../catalog';
import { nextMarkerTime, placeMarkers, type PlacedMarker } from './model';
import { drawMarker } from './render';
import { LABEL_CONFIG } from '../../constants';
import { esc } from '../../format';
import { toScreen } from '../../iso-primitives';
import type { Selection } from '../../world-types';
import type { Layer } from '../types';

export const markerLayer: Layer<PlacedMarker> = {
  key: item => item.marker.id, position: item => item,
  id: 'markers', lifetime: 'passing', phase: 'landscape',
  derive: ({ state, world, ground, streets, at }) => placeMarkers(state, world.compounds, { ground, streets }, at),
  claim(_ground, items, { state, world, at }) {
    world.markers = items;
    world.markerNextAt = world.liveMode ? nextMarkerTime(state.markers || [], at) : Infinity;
  },
  draw: drawMarker,
  legacySkin: { defaults: { drawMarker }, resolve: hooks => hooks.drawMarker as typeof drawMarker },
  hits(env, item) {
    const [x, y] = toScreen(env.cam, item.x, item.y, 0);
    const scale = Math.max(0.55, Math.min(1.3, env.cam.scale));
    env.hits.addPoint({ kind: 'marker', markerId: item.marker.id, townId: item.townId, x: x + 10 * scale, y: y - 23 * scale, r: 14,
      label: item.title, sub: item.marker.at });
  },
  labels(ctx, items) {
    for (const m of items) {
      const [x, y] = toScreen(ctx.cam, m.x, m.y, 0);
      const selection: Selection = { kind: 'marker', markerId: m.marker.id, townId: m.townId };
      const title = m.title;
      ctx.add({ id: `wl-marker-${encodeURIComponent(m.marker.id)}`, cls: 'wl wl-marker', x, y: y + 16,
        prio: LABEL_CONFIG.prio.active, html: `<span>${esc(title)}</span>`, selection,
        onclick: () => ctx.actions.openInspect(selection), rec: { kind: 'marker', title } });
    }
    return [];
  },
  selections: { marker: { id: sel => `marker:${sel.markerId}`, priority: 3 } },
};

registerLayer(markerLayer);
