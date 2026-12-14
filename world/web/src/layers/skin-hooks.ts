/** Resolve legacy skin names once at load time. Frames only use the namespaced layer hook. */
import { layers } from './registry';
import type { LegacyLayerSkinHooks, SkinHooks } from '../skin-types';
import type { SkinGeometry } from '../skin-geometry';
import type { LayerDrawHooks, LayerGeometry } from './types';

type Hooks = Partial<SkinHooks>;
export function legacyLayerHookNames() {
  return layers().flatMap(layer => Object.keys(layer.legacySkin?.defaults ?? {})) as (keyof LegacyLayerSkinHooks<LayerGeometry>)[];
}
export function legacyLayerHooks(): LegacyLayerSkinHooks<LayerGeometry> {
  return Object.assign({}, ...layers().map(layer => layer.legacySkin?.defaults)) as LegacyLayerSkinHooks<LayerGeometry>;
}
function legacyOverrides(hooks: Hooks, names: string[]) {
  return Object.fromEntries(names.flatMap(name => {
    const fn = hooks[name as keyof Hooks];
    return typeof fn === 'function' ? [[name, fn]] : [];
  }));
}
export function mergeLayerHooks(base: Hooks, overrides: Hooks): LayerDrawHooks<SkinGeometry> {
  const resolved = { ...base.layers, ...overrides.layers };
  for (const layer of layers()) {
    if (overrides.layers?.[layer.id] || !layer.legacySkin) continue;
    const names = Object.keys(layer.legacySkin.defaults);
    const legacy = legacyOverrides(overrides, names);
    if (!Object.keys(legacy).length && base.layers?.[layer.id]) continue;
    resolved[layer.id] = layer.legacySkin.resolve({ ...layer.legacySkin.defaults, ...legacyOverrides(base, names), ...legacy });
  }
  return Object.freeze(resolved);
}
