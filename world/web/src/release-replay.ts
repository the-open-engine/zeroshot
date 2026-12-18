/** A release is a pinned Git range, never a date filter over the live snapshot. */
import { factoryLabel } from './factory-types.js';
import { attachedTownId, factoryTownId } from './repository-bindings.js';
import type { Factory, ReleaseView } from './factory-types';
import type { WorldSnapshot } from './types';

export function releaseView(factory: Factory): ReleaseView {
  const release = factory.settlement?.releaseReplay;
  if (!release) return { release: null, factory };
  return { release, factory: {
    // Projection changes history and activity, never the fields that identify this town.
    factory: factory.factory, displayName: factory.displayName, kind: factory.kind, auto: factory.auto, repoId: factory.repoId,
    repoRoot: factory.repoRoot, webUrl: factory.webUrl,
    // The village endpoint serves current checkout history; range districts come from this pinned settlement.
    folders: release.folders, settlement: { ...release.settlement, head: undefined },
  } };
}

export function releaseSnapshot(source: WorldSnapshot, view: ReleaseView): WorldSnapshot {
  return { ...source, at: view.release?.settlement.lastAt || source.at || '', defaultFocus: 0,
    factories: [view.factory], relations: [], collisions: [], ...weekSessions(source, view), loading: false, hydrating: false };
}

function weekSessions(source: WorldSnapshot, view: ReleaseView) {
  if (view.release) return { expeditions: [], externalAgents: [], expeditionTimeline: [], externalAgentTimeline: [] };
  const factories = source.factories || [];
  const townId = factoryTownId(factories, view.factory);
  const belongs = (item: Parameters<typeof attachedTownId>[1]) => townId !== '' && attachedTownId(factories, item) === townId;
  return { expeditions: (source.expeditions || []).filter(belongs), externalAgents: (source.externalAgents || []).filter(belongs),
    expeditionTimeline: (source.expeditionTimeline || []).filter(belongs), externalAgentTimeline: (source.externalAgentTimeline || []).filter(belongs) };
}

export function releaseLabel(view: ReleaseView) {
  if (!view.release) return factoryLabel(view.factory);
  return `${factoryLabel(view.factory)} · ${view.release.previousTag} → ${view.release.latestTag}`;
}
