/** Registration and phase validation, independent of the built-in feature list. */
import { LAYER_PHASES, type Layer, type LayerPhase, type RegisteredLayer } from './types';

const registry = new Map<string, RegisteredLayer>();
const hitKinds = new Map<string, RegisteredLayer>();
export function registerLayer<Item, Captured>(layer: Layer<Item, Captured>) {
  if (!/^[a-z][a-z0-9-]*$/.test(layer.id)) throw new Error(`Invalid layer id ${layer.id}`);
  if (registry.has(layer.id)) throw new Error(`Duplicate layer ${layer.id}`);
  validatePhase(layer);
  for (const kind of Object.keys(layer.selections ?? {})) {
    if (hitKinds.has(kind)) throw new Error(`Duplicate layer hit kind ${kind}`);
  }
  const registered = layer as unknown as RegisteredLayer;
  registry.set(layer.id, registered);
  for (const kind of Object.keys(layer.selections ?? {})) hitKinds.set(kind, registered);
  return () => { registry.delete(layer.id); for (const kind of Object.keys(layer.selections ?? {})) hitKinds.delete(kind); };
}
export const layers = () => [...registry.values()];
export const layersInPhase = (phase: LayerPhase) => layers().filter(l => l.phase === phase);
export const layerForKind = (kind: string) => hitKinds.get(kind);

function validatePhase(layer: Pick<RegisteredLayer, 'id' | 'phase' | 'lifetime'>) {
  const phase = LAYER_PHASES.indexOf(layer.phase);
  if (phase < 0 || (layer.lifetime === 'passing' ? phase < LAYER_PHASES.indexOf('work') : phase >= LAYER_PHASES.indexOf('work'))) {
    throw new Error(`Layer ${layer.id} cannot claim ${layer.phase} ground as ${layer.lifetime}`);
  }
}
