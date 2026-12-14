/** Orbital and Blueprint edit floaters: same rise and timing, skin-native colors on dark ground. */
import type { SkinGeometry } from '../../skin-geometry';
import type { EditFloater } from './model';
import { WORLD_FLOATER, paintFloater, type FloaterStyle } from './render';

const ORBITAL_FLOATER: FloaterStyle = { ...WORLD_FLOATER, added: '#38e089', removed: '#ff7f8e', outline: 'rgba(6,12,22,.9)' };
const BLUEPRINT_FLOATER: FloaterStyle = { ...WORLD_FLOATER, added: '#4ae89a', removed: '#ff9c9c', outline: 'rgba(7,20,39,.92)' };

export function drawOrbitalEditFloater(g: SkinGeometry, item: EditFloater) { paintFloater(g, item, ORBITAL_FLOATER); }
export function drawBlueprintEditFloater(g: SkinGeometry, item: EditFloater) { paintFloater(g, item, BLUEPRINT_FLOATER); }
