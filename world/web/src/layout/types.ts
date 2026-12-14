/** Geometry and placed actors in the isometric world. */
import { type TownId } from '../repository-bindings.js';
import type { GroundSpace } from '../ground-space';
import type { CrewMember, Lane, Workflow } from '../activity-types.js';
import type { ExternalAgent, Factory, Folder } from '../factory-types.js';

export interface Position {
  x: number;
  y: number;
}

export interface Circle extends Position {
  r: number;
}

export interface DistrictSlot extends Position {
  fl: Folder;
  idx: number;
  maxR: number;
}

export interface FolderMetrics {
  loc: number;
  files: number;
  commits: number;
  fresh: boolean;
}

export interface FactoryFrame {
  founded: boolean;
  totalCommits: number;
  totalLoc: number;
  keptChanges: number;
  folders: Record<string, FolderMetrics>;
}

export interface Building extends Position {
  layoutUnit?: { ward?: import('../village-types').Ward; lot?: import('../village-types').Lot };
  rx: number;
  ry: number;
  tall: number;
  roofH: number;
  shape: string;
  roofStyle: string;
  arch: string;
  tier: number;
  townStyle: string;
  seed: number;
  variant?: number;
  chimney: boolean;
  stories: number;
  masonry: number;
  fresh: boolean;
  roof: string;
  isMain: boolean;
  peakZ: number;
  module?: { path: string; label: string; loc: number; files?: number };
}

export interface District extends Folder, Position {
  idx: number;
  locAtT: number;
  commitsAtT: number;
  filesAtT: number;
  fresh: boolean;
  subs: Building[];
  weight: number;
  masonry: number;
  arch: string;
  radius: number;
  road: number[][];
  renderRoad?: number[][];
  roadGrade: number;
}

export interface Seat extends Position {
  ang: number;
  townId: TownId;
  k: number;
  j: number;
  l: Lane;
  m: CrewMember;
  multiLane: boolean;
  laneIdle: boolean;
  color: string;
  hair: string;
  seed: number;
  stone?: boolean;
}

export interface Camp extends Position {
  benches: { pts: number[][]; stone: boolean }[];
  seats: Seat[];
  road: number[][];
  renderRoad?: number[][];
  compact: boolean;
  lit: boolean;
}

export interface Site extends Position {
  l: Lane;
  k: number;
  district: District | null;
  touchedDistricts: District[];
  allRoads: number[][][];
  renderRoads?: number[][][];
  progress: number;
  activeStage: number;
  totalStages: number;
  activeMembers: CrewMember[];
  isVerifier: boolean;
  loopIter: number;
  isQuiet: boolean;
  camp: Camp | null;
  stepLabel: string;
  jobTitle: string;
}

export interface CompoundContext {
  townId: TownId;
  f: Factory;
  pf: Factory;
  cx: number;
  cy: number;
  snap: FactoryFrame;
  coreR: number;
  dormancy: number;
  districtMap: Map<string, District>;
  liveMode: boolean;
  refNow: number;
  onlyActive: boolean;
  ground: GroundSpace;
}

export interface Ruins {
  wildFlora: (Position & { kind: string; scale: number; seed: number })[];
  rubble: (Position & { s: number; h: number; tone: string; scale?: number })[];
}

export interface SiteLayout {
  sites: Site[];
  hotDistricts: Set<string>;
  secondaryScaffolds: (Position & { townId: TownId; k: number; district: District })[];
  districtSiteCounts: Map<string, number>;
}

export interface AgentPlacement extends Position {
  a: ExternalAgent;
  townId: TownId;
  seed: number;
  district?: District | null;
  /** The building it works on, or the town square: what it faces. */
  at?: Position;
  /** The folder the building it works on stands for, such as `web/src`, when it stands at one. */
  building?: string;
}

export interface Station extends Position {
  group: Workflow;
  seed: number;
}

export interface MetaTarget {
  cx: number;
  cy: number;
  townId: TownId;
  outerR: number;
  founded: boolean;
  liveOuterR?: number;
  coreR?: number;
  allSlots?: DistrictSlot[];
}

export interface MapBounds {
  minX: number;
  minY: number;
  maxX: number;
  maxY: number;
  topZ: number;
}
