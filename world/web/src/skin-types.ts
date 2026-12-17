/** Drawing contracts shared by bundled and drop-in skins. */
import { type TownId } from './repository-bindings.js';
import type { PipelineSkinHooks } from './layers/pipeline/skin-hooks';
import type { BuildEffect } from './build-lifecycle';
import type { AgentPosture, WorldPulseEvent } from './layers/pipeline/types';
import type { CrewMember } from './activity-types.js';
import type { Camera } from './camera.js';
import type { AgentPlacement, Building, Camp, District, Position, Ruins, Seat, Site, SiteLayout, Station } from './layout/types.js';
import type { PipelineCourier } from './layers/pipeline/couriers';
import type { SkinGeometry } from './skin-geometry.js';
import type { Compound, DrawItem, MetaTower, RepoRoad, TerrainPass, World } from './world-types.js';

export interface RoofSpec extends Position {
  rx: number;
  ry: number;
  baseZ: number;
  height: number;
  roofHex: string;
  style?: string | boolean;
  wallHex?: string;
  lit?: boolean;
  seedKey?: string;
  heavy?: boolean;
  finial?: boolean;
}

export interface DistrictItem {
  sub: Building;
  d: District;
  townId: TownId;
  isHot: boolean;
  ruin: number;
}

export interface RoadFocus {
  roadId?: string | null;
  townId: TownId;
}

export interface RoadHighlight {
  highlight: boolean;
  dimmed: boolean;
}

export interface RoadLayer {
  pts: number[][];
  grade: number;
  ruin?: number;
}

export interface AgentMotionVisual {
  walking: boolean;
  transit: boolean;
  dx: number;
  dy: number;
  stepPhase: number;
  speedNorm: number;
  faceX: number;
  settle: number;
}

export interface SkinnedAgent extends AgentPlacement {
  hs?: { name: string; color: string; glow: string; cloak: string };
  indoor?: boolean;
  posture?: AgentPosture;
  motion?: AgentMotionVisual;
}

export interface SkinnedCrewWorker extends Position {
  townId: TownId;
  k: number;
  j: number;
  wi: number;
  member: CrewMember;
  comp: Compound;
  site?: Site;
  /** A smaller target, such as a package, can share the crew's work animation. */
  workTarget?: Position & { z: number };
  working: boolean;
  motion?: AgentMotionVisual;
}

export type ScreenCamera = Pick<Camera, 'x' | 'y' | 'w' | 'h' | 'dpr' | 'scale'>;
export type CanvasStyle = 'atlas' | 'tactical' | 'cad';
export interface CanvasTokens {
  style: CanvasStyle;
  floor: string;
  floorSeam: string;
  wall: string;
  roof: string;
  accent: string;
  active: string;
  warn: string;
  bad: string;
  idle: string;
  ink: string;
  inkMuted: string;
  plaqueBg: string;
  plaqueBorder: string;
}
export interface LightingTokens {
  dusk: string;
  night: string;
  glow: string;
  conduits: boolean;
}
export interface SkinTokens {
  css: Readonly<Record<string, string>>;
  /** Optional hudBg, hudBorder, hudInk, hudMuted, hudTrack, hudAccent, hudAdded and hudFont style the video date/counters. */
  recording: Readonly<Record<string, string>>;
  /** Optional radar colors fall back to the base theme for older custom skins. */
  minimap: Readonly<Record<string, string>> & Readonly<Partial<Record<'radarActive' | 'radarDelivery' | 'radarAlert' | 'radarFrame', string>>>;
  tone: Readonly<Record<string, string>>;
  canvas: Readonly<CanvasTokens>;
  lighting: Readonly<LightingTokens>;
  roofs: readonly string[];
  districtRoofs: readonly string[];
}

interface GroundHooks<G> {
  drawTerrain(g: G, cache: TerrainPass): void;
  /** Reserved hook passed through to drop-in skins. */
  drawMinimap?: (...args: never[]) => unknown;
  drawGroundLayers(g: G, world: World | null, focus: RoadFocus, t: number): void;
  drawOrganicRoad(g: G, item: RoadLayer): void;
  drawRegionalRoad(g: G, road: RepoRoad, options: RoadHighlight): void;
  drawTree(g: G, item: Position & { variant: number }, t: number): void;
  drawWildFlora(g: G, item: Ruins['wildFlora'][number], t: number): void;
  drawRubbleStone(g: G, item: Ruins['rubble'][number]): void;
  drawRuinMist(g: G, item: Compound, t: number): void;
  drawRuinCrows(g: G, item: Compound, t: number): void;
}

interface SettlementHooks<G> {
  drawBuildEffect(g: G, effect: BuildEffect): void;
  drawDeliveryEffect(g: G, event: WorldPulseEvent): void;
  pushTownWalls(g: G, compound: Compound, things: DrawItem[], t: number): void;
  drawTownCenter(g: G, item: Compound, t: number): void;
  drawDistrictStructure(g: G, item: DistrictItem, t: number): void;
  drawStation(g: G, station: Station, townId: TownId, t: number): void;
  drawMetaTower(g: G, item: MetaTower, t: number): void;
  drawConstructionSite(g: G, site: Site, compound: Compound, t: number): void;
  drawSecondaryScaffold(g: G, item: SiteLayout['secondaryScaffolds'][number], t: number): void;
  drawEpicMonument(g: G, item: Compound['epics'][number], townId: TownId, t: number): void;
  drawCart(g: G, item: Compound['carts'][number], townId: TownId, t: number): void;
  drawBarn(g: G, item: NonNullable<Compound['barn']>, townId: TownId, t: number): void;
  drawCategoryStack(g: G, item: Compound['yardStacks'][number], townId: TownId): void;
  drawCrate(g: G, item: Compound['yardCrates'][number], townId: TownId): void;
  drawExpeditionTent(g: G, item: Compound['exps'][number], t: number): void;
  drawMainHealthAtmosphere(g: G, comp: Compound, t: number): void;
  drawPipelineCourier(g: G, courier: PipelineCourier, t: number): void;
}

/** Retained public names for existing local skins. Resolved into hooks.layers at load time. */
export interface LegacyLayerSkinHooks<G> extends PipelineSkinHooks<G> {
  drawCollision(g: G, item: import('./layers/collisions/model').CollisionMarker, t: number): void;
  drawMarker(g: G, item: import('./layers/markers/model').PlacedMarker, t: number): void;
}
export interface SkinHooks<G = SkinGeometry> extends GroundHooks<G>, SettlementHooks<G>, LegacyLayerSkinHooks<G> {
  layers?: import('./layers/types').LayerDrawHooks<G>;
  drawCampfire(g: G, item: Camp, t: number): void;
  drawBenchLog(g: G, points: number[][], stone: boolean): void;
  drawRestingFigure(g: G, item: Seat, t: number): void;
  drawCrewWorker(g: G, item: SkinnedCrewWorker, t: number): void;
  drawExternalWorker(g: G, item: SkinnedAgent, t: number): void;
  drawExternalSeated(g: G, item: SkinnedAgent, t: number): void;
  drawExternalBenchPad(g: G, item: NonNullable<Compound['extBench']>, t: number): void;
}

/** Terrain that also has a GPU shader. The skin's `drawTerrain` hook paints the same picture without one. */
export type NativeTerrain = 'contours' | 'canyon';

export interface SkinDefinition {
  id?: string;
  name?: string;
  tagline?: string;
  mode?: string;
  tokens?: Partial<SkinTokens>;
  hooks?: Partial<SkinHooks>;
  nativeTerrain?: NativeTerrain;
}

export interface ResolvedSkin {
  id: string;
  name: string;
  tagline: string;
  mode: string;
  tokens: SkinTokens;
  hooks: Readonly<SkinHooks>;
  nativeTerrain?: NativeTerrain;
}
// Skins own the resolved theme on app state, so core world types never import skin hooks.
declare module './world-app-types' { interface AppState { activeSkin?: ResolvedSkin } }
