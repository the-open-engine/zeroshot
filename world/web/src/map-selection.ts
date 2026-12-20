import type { WorldApp } from './app-types';
import type { Selection } from './world-types';
import { layerForKind } from './layers/registry';
import { centralCutaway, centralProfilesFor } from './layers/profiles/central';
import { floorArea } from './layers/profiles/zoom';

export function selectOnMap(app: WorldApp, hit: Selection) {
  const { viewport, state } = app;
  viewport.clearHover(true);
  // Clicking a closed central factory building zooms smoothly into its Live Stage.
  if (hit.kind === 'factory' && hit.townId) {
    const comp = state.world?.compounds.find(c => c.townId === hit.townId);
    if (comp && centralProfilesFor(comp).length && centralCutaway(state.cam, comp) < 0.5) {
      state.inspect = null;
      const area = floorArea(state.cam, { x: comp.cx, y: comp.cy });
      viewport.focusOn(comp.townId);
      viewport.focusWorldArea(area.x, area.y, area.radius, { minScale: Math.max(area.minScale, 1.55) });
      app.hud.actions.redraw();
      return;
    }
  }
  const focus = layerForKind(hit.kind)?.selections?.[hit.kind]?.focus;
  const area = focus?.(state, hit);
  if (focus && !area) return;
  state.inspect = area ? null : hit;
  if (area) {
    viewport.focusOn(area.townId);
    viewport.focusWorldArea(area.x, area.y, area.radius, { minScale: area.minScale });
  } else if (hit.townId && state.focusTownId !== hit.townId) {
    viewport.focusOn(hit.townId);
  }
  app.hud.actions.redraw();
}
