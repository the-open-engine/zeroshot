export type * from './generated/snapshot';
import type { Factory as WireFactory, Folder as WireFolder, ReleaseReplay } from './generated/snapshot';
/** Snapshot projection bookkeeping stays in the renderer. */
export type Factory = Omit<WireFactory, 'lanes' | 'folders'> & {
  layoutDefinition?: import('./village-layouts').VillageLayout;
  folders?: Folder[]; layoutView?: import('./village-types').LayoutTree; layoutTree?: import('./village-types').LayoutTree; layoutParents?: Map<string, string>; lanes?: import('./activity-types').Lane[]; _projectedEpochMs?: number };
/** Usable local checkout, separate from the settlement's canonical repository identity. */
export function workingCheckout(value?: { checkoutRoot?: string | null; repoRoot?: string }) {
  return value?.checkoutRoot === undefined ? value?.repoRoot : value.checkoutRoot || undefined;
}

export type Folder = WireFolder & { layout?: import('./village-layouts/tree').LayoutDistrict };
/** A town shown over its pinned release range (`release`), or as-is when none is pinned. */
export interface ReleaseView { release: ReleaseReplay | null; factory: Factory }
