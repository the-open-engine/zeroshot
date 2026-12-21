/** Orbital and Blueprint edit floaters: same motion and timing, skin-native chip colors on dark ground. */
import type { SkinGeometry } from '../../skin-geometry';
import type { EditFloater } from './model';
import { WORLD_FLOATER, paintFloater, type FloaterStyle } from './render';

const ORBITAL_FLOATER: FloaterStyle = {
  ...WORLD_FLOATER,
  added: '#69c998',
  removed: '#e2888f',
  bg: 'rgba(11,19,30,.9)',
  border: 'rgba(72,196,240,.3)',
};
const BLUEPRINT_FLOATER: FloaterStyle = {
  ...WORLD_FLOATER,
  added: '#78d4a6',
  removed: '#e59a9a',
  bg: 'rgba(9,24,44,.92)',
  border: 'rgba(104,206,255,.34)',
};

export function drawOrbitalEditFloater(g: SkinGeometry, item: EditFloater) { paintFloater(g, item, ORBITAL_FLOATER); }
export function drawBlueprintEditFloater(g: SkinGeometry, item: EditFloater) { paintFloater(g, item, BLUEPRINT_FLOATER); }
