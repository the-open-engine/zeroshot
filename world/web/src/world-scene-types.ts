/** Computed scene objects: towns, meta towers, highways, free repositories and trees. */
import { type TownId } from './repository-bindings.js';
import type { Category, CrewMember, WorkItem } from './activity-types.js';
import type { Bounds } from './camera.js';
import type { Expedition, ExternalAgent, Factory, Folder, Relation, Settlement } from './factory-types.js';
import type { AgentPlacement, Camp, District, FactoryFrame, MapBounds, MetaTarget, Position, Ruins, Seat, SiteLayout, Station } from './layout/types.js';
import type { SettlementClearing, WorldCoast } from './terrain-types.js';
interface CompoundTerrain {
  approaches: number[][][];
  cx: number;
  cy: number;
  maturity: number;
  archStyle: string;
  ageDays: number | null;
  vitality: number;
  dormancy: number;
  ruin: number;
  outerR: number;
  liveOuterR: number;
  districts: District[];
  districtMap: Map<string, District>;
  peakZ: number;
  bounds: Bounds;
  clearing?: SettlementClearing;
}

interface CompoundActors {
  camp: Camp | null;
  carts: (Position & WorkItem & { n: number })[];
  barn: (Position & { extra: number; total: number }) | null;
  epics: (Position & WorkItem)[];
  yardStacks: (Category & Position & { idx: number; color: string })[];
  yardCrates: (Position & { h: WorkItem; n: number })[];
  yardExtra: number;
  /** One location per run, including those working inside a graph factory. */
  exps: (Position & { e: Expedition })[];
  /** Only runs that need their own outdoor plot, label, road and hit target. */
  expeditionCamps: CompoundActors['exps'];
  extWorking: AgentPlacement[];
  extBench: (Position & { townId: TownId; pts: number[][]; seats: AgentPlacement[]; postX: number; postY: number; allIdle: ExternalAgent[]; overflow: number }) | null;
  stations: Station[];
  pipelineRoads?: number[][][];
  /** Tracks out to the workflow houses and expedition camps that stand outside the town. */
  outpostRoads?: number[][][];
  pipelineRoutes?: { kind: 'backlog' | 'pr' | 'merge' | 'gate'; pts: number[][] }[];
  junctions?: {
    x: number;
    y: number;
    tx: number;
    ty: number;
    bx: number;
    by: number;
    hostW: number;
    branchW: number;
    branchLen: number;
    grade: number;
    onStone?: boolean;
  }[];
}

export interface Compound extends Ruins, Pick<SiteLayout, 'sites' | 'hotDistricts' | 'secondaryScaffolds'>, CompoundTerrain, CompoundActors {
  townId: TownId;
  appearanceSeed: number;
  f: Factory;
  pf: Factory;
  snap: FactoryFrame;
  liveMode: boolean;
  epochMs: number | null;
  isWorking: boolean;
  metaActive: boolean;
}

export interface MetaTower extends Position {
  townId: TownId;
  f: Factory;
  pf: Factory;
  depth: number;
  targets: MetaTarget[];
  activeCrew: (Position & { m: CrewMember; j: number })[];
  metaSeats: Seat[];
  liveMode: boolean;
  epochMs: number | null;
  visible: boolean;
  on: boolean;
  failed: boolean;
  bounds: Bounds;
}

/** Where a highway hands over to an earlier highway's trunk. */
export interface RoadJoin {
  x: number;
  y: number;
  host: string;
}

export interface RepoRoad {
  id: string;
  r: Relation;
  fromTownId: TownId;
  toTownId: TownId;
  fromComp: Compound;
  toComp: Compound;
  /** The whole route traffic follows, including any stretch shared with another highway. */
  pts: number[][];
  /** The surface this road adds when part of its route runs on another highway. */
  ownPts?: number[][];
  joins?: { from?: RoadJoin; to?: RoadJoin };
  /** Highways that join this one and share its surface. */
  carries?: string[];
  renderPts?: number[][];
  mid: number[];
  inBackbone: boolean;
  onGround: boolean;
  live: boolean;
  dormancy: number;
  ruin: number;
  grade: number;
  kind: string;
}

export interface FreeRepo {
  name: string;
  folders: Folder[];
  settlement?: Settlement;
  exps: Expedition[];
}

/** Procedural vegetation keeps its generating seed when the clearing changes. */
export type WorldTree = number[] & { seedId?: string; town?: string };

export interface World {
  /** Number of town sites in the current scope, including sites before their founding. */
  townSiteCount?: number;
  compounds: Compound[];
  metas: MetaTower[];
  repoRoads: RepoRoad[];
  trees: WorldTree[];
  coast?: WorldCoast | null;
  bounds: MapBounds;
  freeNodes: { repo: FreeRepo; cx: number; cy: number; districts: District[]; exps: Compound['exps']; bounds: Bounds }[];
  liveMode: boolean;
  epochMs: number | null;
}
