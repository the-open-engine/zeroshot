/** What the user can select, hover or hit on the map, and the labels placed for it. */
import { type TownId } from './repository-bindings.js';
import type { WorkItem } from './activity-types.js';
import type { Expedition, ExternalAgent, Factory, Folder } from './factory-types.js';
import type { Position } from './layout/types.js';
import type { Lot, QuarterNode, Ward } from './village-types.js';
interface SelectionData {
  lastAgent?: ExternalAgent;
  lastFactory?: Factory;
  kind: string;
  id?: string;
  townId?: TownId;
  k?: number;
  j?: number;
  n?: number;
  folder?: Folder;
  epic?: WorkItem;
  exp?: Expedition;
  step?: string;
  category?: string;
  roadId?: string;
  collisionId?: string;
  markerId?: string;
  layerId?: string;
  itemId?: string;
  ciUrl?: string;
  agentId?: string;
  agent?: ExternalAgent;
  name?: string;
  jobId?: string;
  fromTownId?: TownId;
  label?: string;
  sub?: string;
  filePath?: string;
  quarter?: QuarterNode;
  lot?: Lot;
  wardId?: number;
  wardPath?: string;
  wardObj?: Ward;
  prNumber?: number;
  drone?: { label?: string; file?: string; folder?: string; action?: string };
}

export type Selection = SelectionData & (
  | { kind: 'factory' | 'queue' | 'backlog' | 'mergequeue' | 'release' | 'scrapyard'; townId: TownId }
  | { kind: 'pr'; townId: TownId; prNumber?: number }
  | { kind: 'site'; townId: TownId; k: number } | { kind: 'worker'; townId: TownId; k: number; j: number }
  | { kind: 'folder'; townId: TownId; folder: Folder } | { kind: 'wait' | 'done'; townId: TownId; n: number }
  | { kind: 'file'; townId: TownId; filePath: string; quarter?: QuarterNode; lot?: Lot }
  | { kind: 'ward'; townId: TownId; wardId: number; wardPath: string; quarter?: QuarterNode; wardObj?: Ward }
  | { kind: 'epic'; townId: TownId; epic: WorkItem } | { kind: 'category'; townId: TownId; category: string }
  | { kind: 'operation'; townId: TownId; name: string } | { kind: 'road'; roadId: string }
  | { kind: `layer:${string}`; layerId: string; itemId: string }
  | { kind: 'marker'; markerId: string }
  | { kind: 'collision'; collisionId: string }
  | { kind: 'external'; agentId: string } | { kind: 'expedition'; exp: Expedition }
);
export interface PlacedLabel extends Position {
  w: number;
  h: number;
  rec: LabelCaption | null;
}

export interface LabelCaption {
  /** Canvas scale reserved by the video layout. Interactive snapshots use native size. */
  videoScale?: number;
  kind: string;
  title: string;
  sub?: string;
  age?: string | null;
  isFac?: boolean;
  isRuin?: boolean;
}

export interface HitRect {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
  z?: number;
  topZ?: number;
}

export interface HitRegistry {
  points: (Selection & Position & { r: number; worldRect?: HitRect })[];
  roads: (Selection & { pts: number[][] })[];
  clear(): void;
  addPoint(hit: HitRegistry['points'][number]): void;
  addRoad(hit: HitRegistry['roads'][number]): void;
}
