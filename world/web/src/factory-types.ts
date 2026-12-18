export type * from './generated/snapshot';
import type { Factory as WireFactory, Folder as WireFolder, ReleaseReplay } from './generated/snapshot';
/** Snapshot projection bookkeeping stays in the renderer. */
export type Factory = Omit<WireFactory, 'lanes' | 'folders'> & {
  layoutDefinition?: import('./village-layouts').VillageLayout;
  folders?: Folder[]; layoutView?: import('./village-types').LayoutTree; layoutTree?: import('./village-types').LayoutTree; layoutParents?: Map<string, string>; lanes?: import('./activity-types').Lane[]; _projectedEpochMs?: number };

/** Native display labels are independent of the v1 renderer's routing key. */
export function factoryLabel(factory: Pick<Factory, 'factory' | 'displayName'> | undefined) {
  return factory?.displayName ?? factory?.factory ?? '';
}

export function factoryTargetLabels(factory: Pick<Factory, 'targets'>, factories: Factory[]) {
  return (factory.targets ?? []).map(id => factoryLabel(factories.find(f => f.factory === id)) || id);
}
/** Usable local checkout, separate from the settlement's canonical repository identity. */
export function workingCheckout(value?: { checkoutRoot?: string | null; repoRoot?: string }) {
  return value?.checkoutRoot === undefined ? value?.repoRoot : value.checkoutRoot || undefined;
}

export type Folder = WireFolder & { sharedPlot?: number; layout?: import('./village-layouts/tree').LayoutDistrict };
/** A town shown over its pinned release range (`release`), or as-is when none is pinned. */
export interface ReleaseView { release: ReleaseReplay | null; factory: Factory }

/** Include past plots in the stable street plan, never in the live inventory or a dependency layout. */
const plotCache = new WeakMap<Factory, Folder[]>();
export function folderPlots(f: Factory): Folder[] {
  const past = f.settlement?.historicalFolders;
  if (!past?.length || f.layoutTree) return f.folders ?? [];
  let plots = plotCache.get(f);
  if (!plots) {
    // Folders that never coexist can occupy the same site. A sequence of
    // renames should not reserve a street for every name the project had.
    const seen = new Map<string, Set<number>>();
    f.settlement?.timeline?.forEach((frame, i) => {
      for (const name of Object.keys(frame.folderFiles ?? {})) {
        if (!seen.has(name)) seen.set(name, new Set());
        seen.get(name)!.add(i);
      }
    });
    const live = f.folders ?? [];
    const occupied = live.map(folder => seen.get(folder.name) ?? new Set<number>());
    plots = [...live];
    for (const folder of past) {
      const dates = seen.get(folder.name);
      if (!dates) continue;
      const index = occupied.findIndex(used => ![...dates].some(day => used.has(day)));
      if (index < 0) {
        occupied.push(dates);
        plots.push(folder);
      } else {
        dates.forEach(day => occupied[index].add(day));
        plots.push({ ...folder, sharedPlot: index });
      }
    }
    plotCache.set(f, plots);
  }
  return plots;
}
