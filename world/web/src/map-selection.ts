import type { WorldApp } from './app-types';
import type { Selection } from './world-types';
import { layerForKind } from './layers/registry';

export function selectOnMap(app: WorldApp, hit: Selection) {
  const { viewport, state } = app;
  viewport.clearHover(true);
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
