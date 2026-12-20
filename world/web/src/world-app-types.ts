/** Application state and the per-frame render environment built on the scene and selection types. */
import { type TownId } from './repository-bindings.js';
import type { ClipShot, ReplayClock } from './replay-types.js';
import type { Camera } from './camera.js';
import type { WorldCapabilities, SnapshotData } from './types.js';
import type { TargetState } from './target-types.js';
import type { ReleaseView } from './factory-types.js';
import type { CompoundVillageFrame, LayoutTree } from './village-types.js';
import type { VillageLayoutId } from './village-layouts/index.js';
import type { LightingMode } from './lighting/mood.js';
import type { ChromeMode, ScrollZoomMode } from './embed-options.js';
import type { World } from './world-scene-types';
import type { LayoutCache } from './world-static-layout-types';
import type { HitRegistry, PlacedLabel, Selection } from './world-selection-types';
interface TimelineState {
  releaseReplay?: ReleaseView | null;
  tlLive: boolean;
  tlFrac: number;
  /** Absolute script seek, including windows too short for the timeline rail. */
  tlEpochMs?: number;
  tlPlaying: boolean;
  tlScrubbing: boolean;
  tlDragMode: string | null;
  tlIn: number;
  tlOut: number;
  tlSpeed: number;
  tlLoop: boolean;
  followAction: boolean;
  /** Manual camera takeover for this playback only; never persisted. */
  followSuspended: boolean;
  recCounters: boolean;
  tlWinDays: number;
  tlWinStart: number | null;
  tlWinEnd: number | null;
  tlRecording: boolean;
  recStartMs: number;
  /** Chosen clip length in seconds and picture size for the frame-by-frame export. */
  recLengthS: number;
  recSize: string;
  /** Share of the export rendered so far; null unless a frame-by-frame export is running. */
  recProgress: number | null;
  snapshotStamp?: boolean;
  snapshotBusy?: boolean;
}

interface InspectorState {
  focusTownId: TownId;
  inspect: Selection | null;
  selectedStep: string | null;
  hovered: Selection | null;
  expanded: Set<string>;
  activePop: string | null;
  /** Optional explicitly selected hosted factory key per town for the central Live Stage. */
  pinnedProfileByTown?: Map<TownId, string>;
}

type LabelMode = 'off' | 'minimal' | 'all';

interface DisplayState {
  cam: Camera;
  /** Last map gesture, so a live refresh can wait until the camera settles. */
  lastMapInputMs?: number;
  villageLayoutErrors?: Map<TownId, string>;
  villageTrees?: Map<TownId, LayoutTree>;
  villageLayout?: VillageLayoutId;
  lightingMode?: LightingMode;
  zenMode: boolean;
  chromeMode?: ChromeMode;
  scrollZoom?: ScrollZoomMode;
  autoplay?: boolean;
  hostPaused?: boolean;
  labelMode?: LabelMode;
  showAllLabels?: boolean;
  showTooltips?: boolean;
}

export interface AppState extends Omit<SnapshotData, 'at' | 'defaultFocus' | 'hiddenTargets'>, TimelineState, InspectorState, TargetState, DisplayState {
  capabilities: WorldCapabilities;
  world: World | null;
  layoutCache: LayoutCache;
  loading: boolean;
  hydrating?: boolean;
  lastAt: string | null;
  onlyActive: boolean;
  onlyWorked24h: boolean;
  lastWorkByRepo: Map<string, number>;
  onlyFactories: boolean;
  minimapProj: { s: number; ox: number; oy: number } | null;
  lastPlacedLabels: PlacedLabel[];
  villageFrames?: Map<TownId, CompoundVillageFrame>;
  /** The video shot being filmed, while a timelapse is exported. */
  shot?: ClipShot;
  /** While a clip records: how much replay time before each moment still counts as now, so brief work is on screen long enough to see. */
  tlExposureMs?: number;
  /** While a replay moves with motion allowed: how its moments map to clip or playback seconds. */
  tlClock?: ReplayClock;
  /** Set by each painted frame while ground tiles or village unfolds are still loading. */
  sceneSettling?: boolean;
  startupPreview?: boolean;
}

export interface RenderEnv {
  /** Repaint the last frame without advancing motion or village discovery. */
  capture?: boolean;
  state: AppState;
  cam: Camera;
  ctx: CanvasRenderingContext2D;
  canvas: HTMLCanvasElement;
  hits: HitRegistry;
  reducedMotion: boolean;
  nowMs: number;
}

export interface TerrainCache {
  tiles: Map<string, HTMLCanvasElement>;
  createCanvas: () => HTMLCanvasElement;
  settledLevel?: number;
  preview?: { canvas: HTMLCanvasElement; pose: string };
}

export interface TerrainPass {
  tc: Pick<HTMLCanvasElement, 'width' | 'height'>;
  tctx: CanvasRenderingContext2D;
}

export interface DrawItem {
  d: number;
  draw(): void;
}
