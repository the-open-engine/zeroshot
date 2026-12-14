// Resolve bindings once per snapshot array. No caller retains a list offset.
import type { Factory } from './factory-types.js';
import { settlementIdentity } from './settlement-identity.js';

/** Opaque town identity. The empty string means no town (overview or unattached work). */
export type TownId = string;

/** Total order independent of locale, including distinct Unicode spellings. */
export const compareTownIds = (a: TownId, b: TownId) => a < b ? -1 : a > b ? 1 : 0;

/** Explicit targets retain their binding so two factories/checkouts of one repo stay distinct. */
export function townIdOf(factory: Factory): TownId {
  return JSON.stringify(factory.repoId
    ? ['repo', factory.repoId, factory.auto || !factory.repoRoot ? null : factory.repoRoot,
      factory.kind === 'factory' ? factory.factory : null]
    : ['binding', settlementIdentity(factory)]);
}

interface Binding { repoId?: string; attachedTo?: string; repoRoot?: string }
interface Index { byId: Map<string, Factory[]>; byName: Map<string, Factory[]>; towns: Map<TownId, Factory> }
const indexes = new WeakMap<Factory[], Index>();

function add(map: Map<string, Factory[]>, key: string | undefined, value: Factory) {
  if (!key) return;
  const entries = map.get(key);
  if (entries) entries.push(value);
  else map.set(key, [value]);
}

function indexOf(factories: Factory[]) {
  let index = indexes.get(factories);
  if (index) return index;
  index = { byId: new Map(), byName: new Map(), towns: new Map() };
  for (const f of factories) {
    add(index.byId, f.repoId, f);
    add(index.byName, f.factory, f);
    index.towns.set(townIdOf(f), f);
  }
  indexes.set(factories, index);
  return index;
}

/** Like array lookup, callers must guard an absent target at snapshot boundaries. */
export function factoryById(factories: Factory[], townId: TownId | undefined): Factory {
  return indexOf(factories).towns.get(townId ?? '')!;
}

export function attachedTownId(factories: Factory[], binding: Binding): TownId {
  const index = indexOf(factories);
  const named = index.byName.get(binding.attachedTo ?? '');
  const candidates = binding.repoId
    ? index.byId.get(binding.repoId) ?? named?.filter(f => !f.repoId)
    : named;
  if (!candidates?.length) return '';
  if (candidates.length === 1) return townIdOf(candidates[0]);
  const exact = candidates.filter(f => f.factory === binding.attachedTo);
  if (exact.length === 1) return townIdOf(exact[0]);
  const roots = (exact.length ? exact : candidates).filter(f => binding.repoRoot && f.repoRoot === binding.repoRoot);
  return roots.length === 1 ? townIdOf(roots[0]) : '';
}

export function factoryTownId(factories: Factory[], factory: Factory) {
  return attachedTownId(factories, { repoId: factory.repoId, attachedTo: factory.factory, repoRoot: factory.repoRoot });
}

export function parentTownIdOf(factories: Factory[], binding: Binding, fallback?: TownId) {
  return binding.repoId || binding.attachedTo ? attachedTownId(factories, binding) : (fallback ?? '');
}
