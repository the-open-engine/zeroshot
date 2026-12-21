/** Live and replayed `+N -M` edit floaters over single coding agents. Passing: claims no ground. */
import { registerLayer } from '../catalog';
import type { Layer } from '../types';
import { captureFirstSeen, placeEditFloaters, type EditFloater } from './model';
import { drawEditFloater } from './render';

export const editFloaterLayer: Layer<EditFloater, ReadonlyMap<string, number>> = {
  id: 'edit-floaters', lifetime: 'passing', phase: 'landscape',
  key: item => item.agentId, position: item => item, townId: item => item.townId,
  capture: ({ state, world, nowMs }) => captureFirstSeen(state, world.compounds, nowMs, world.liveMode),
  derive: ({ state, world, at, nowMs }, seen) => placeEditFloaters(state, world.compounds, { at, nowMs, liveMode: world.liveMode, seen }),
  draw: drawEditFloater,
};

registerLayer(editFloaterLayer);
