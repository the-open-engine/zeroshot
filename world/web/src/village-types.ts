/** Pure wire & in-world quarter types for procedural village layouts. */
import type { Lot as WireLot, Ward as WireWard, VillageTile as WireTile, VillagePage as WirePage } from './generated/village.js';
import { type TownId } from './repository-bindings.js';
export type XY = [number, number];

export interface VillageTarget {
  grouping?: string;
  factory: string;
  repoId?: string;
  repoRoot?: string;
}

// Older iframe hosts may omit metrics and the selected grouping. Keep that
// compatibility at the consumer boundary while deriving every field from Rust.
type OptionalFields<T, K extends keyof T> = Omit<T, K> & Partial<Pick<T, K>>;
export type Lot = OptionalFields<WireLot, 'loc'>;
export type Ward = Omit<OptionalFields<WireWard, 'alive' | 'loc' | 'spans'>, 'landmarks'> & {
  landmarks: Lot[];
  /** Caption for a client-side bundle. The full path stays stable for selection and placement. */
  bundleLabel?: string;
  /** Stable letter label for a dependency cluster. Its path remains the selection key. */
  clusterCaption?: string;
  /** Overview only. A range points to multiple intact dependency clusters. */
  clusterRange?: string;
  estimatedLoc?: boolean;
};
export type VillageTile = Omit<WireTile, 'wards' | 'lots'> & { wards: Ward[]; lots: Lot[] };
export type VillagePage = Omit<OptionalFields<WirePage, 'grouping'>, 'root' | 'tiles'> & {
  root?: Ward;
  tiles: Record<string, VillageTile>;
};

export type Tiles = Map<number, VillageTile>;
/** Complete immutable atlas, published only after every reachable tile arrives. */
export interface LayoutTree { grouping?: string; root: Ward; tiles: Tiles; version?: string }

export interface FloorRect {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
}

export interface InteriorRoom extends FloorRect {
  id: string;
  path: string;
  label: string;
  depth: number;
  alpha: number;
  hot: boolean;
  expanded: boolean;
  files: number;
  seed: number;
}

export interface BuildingShell {
  key: string;
  path: string;
  label: string;
  cx: number;
  cy: number;
  rx: number;
  ry: number;
  tall: number;
  baseZ: number;
  arch: string;
  townStyle: string;
  masonry: number;
  roof: string;
  cutaway: number;
  hot: boolean;
  ruin: number;
  rooms: InteriorRoom[];
}

export interface NodeInterior {
  style: 'building' | 'room' | 'crate';
  rx: number;
  ry: number;
  floorZ: number;
  topZ?: number;
}

export interface QuarterNode {
  townId: TownId;
  kind: 'ward' | 'file';
  interior?: NodeInterior;
  id: string;
  path: string;
  label: string;
  wx: number;
  wy: number;
  worldR: number;
  worldScale: number;
  loc: number;
  files: number;
  tier: number;
  alpha: number;
  depth: number;
  hot: boolean;
  agents: string[];
  activeFiles: string[];
  ward?: Ward;
  lot?: Lot;
}

export interface QuarterRoad {
  pts: XY[];
  alpha: number;
  ruin: number;
  depth?: number;
}

export interface QuarterZone {
  cx: number;
  cy: number;
  r: number;
  alpha: number;
  depth: number;
  path: string;
  label: string;
}

export interface QuarterOverflow {
  townId: TownId;
  id: string;
  wx: number;
  wy: number;
  count: number;
  alpha: number;
  depth: number;
  zoneR: number;
  ward: Ward;
}

export interface CompoundVillageFrame {
  parents?: Map<string, string>;
  townId: TownId;
  repo: string;
  districtUnfold: Map<string, number>;
  buildingCutaways?: Map<string, number>;
  shells?: BuildingShell[];
  zones: QuarterZone[];
  nodes: QuarterNode[];
  roads: QuarterRoad[];
  overflows: QuarterOverflow[];
  missing: number[];
  maxDepth?: number;
  prefetch: boolean;
  transitioning: boolean;
}

export interface VillageSnapshot {
  root?: Ward;
  tiles: Tiles;
  opacity(id: number): number;
}
