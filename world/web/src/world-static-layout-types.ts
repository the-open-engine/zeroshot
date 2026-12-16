/** The static layout every snapshot and replay of a revision shares: town cells, plots and the forest, plus seat memory. */
import { type TownId } from './repository-bindings.js';
import type { Bounds } from './camera.js';
import type { DistrictSlot, MapBounds } from './layout/types.js';

export interface StaticSlot {
  cx: number;
  cy: number;
  liveMat: number;
  liveCoreR: number;
  allSlots: DistrictSlot[];
  siteCount: number;
  liveBounds: Bounds;
  /** Bearings of the highways that will leave this town, kept clear of plots. */
  highways: number[];
}

export interface StaticLayout {
  key: string;
  cellX: number;
  cellY: number;
  slotsByTown: Map<TownId, StaticSlot>;
  layout: { cells: Map<TownId, { gx: number; gy: number }>; anchors: Map<TownId, TownId>; roads: Set<string>; nextGx: number; midGy: number };
  rawTrees: number[][];
  baseBounds: MapBounds;
}

export interface LayoutCache {
  current: StaticLayout | null;
  /** The seat each coding agent took in its town, so it keeps it while others come and go. */
  seats: Map<string, Map<string, number>>;
}
