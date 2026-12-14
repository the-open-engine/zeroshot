/** A layout chooses containment and the quantity that occupies ground. */
export interface VillageLayout {
  readonly id: string;
  readonly label: string;
  readonly grouping: string;
  readonly measure: 'loc' | 'importers';
}
export const villageLayouts: Record<string, VillageLayout> = {
  folders: { id: 'folders', label: 'Folders', grouping: 'folders', measure: 'loc' },
  dependencies: { id: 'dependencies', label: 'Dependencies', grouping: 'dependencies', measure: 'importers' },
};
export type VillageLayoutId = keyof typeof villageLayouts;

/** Preserve the snapshot's original folder geometry for the default grouping and measure. */
export function usesFolderSnapshot(layout: VillageLayout) {
  return layout.grouping === 'folders' && layout.measure === 'loc';
}
