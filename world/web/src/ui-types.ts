/** Injected UI action contracts. */
import { type TownId } from './repository-bindings.js';
import type { SkinHooks } from './skin-types.js';
import type { SkinCatalog, WorldCapabilities, WorldSnapshot, WorldTransport } from './types.js';
import type { VillageTile, Ward } from './village-model.js';
import type { VillageTarget } from './village-stream.js';
import type { Selection } from './world-types.js';

export type LabelMode = 'off' | 'minimal' | 'all';

export interface Navigation {
  focusOn(townId: TownId, instant?: boolean, stationName?: string): void;
  fitAll(instant?: boolean): void;
  openInspect(hit: Selection): void;
  closeInspect(): void;
}

export interface MapActions extends Navigation {
  replayRelease?(townId: TownId): void;
  focusWorldArea(wx: number, wy: number, worldRadius: number, minScale?: number): void;
  villageTile(repo: string | VillageTarget, id: number): VillageTile | undefined;
  wardByPath(repo: string | VillageTarget, dirPath: string): { ward: Ward; tile?: VillageTile } | null | undefined;
  jumpToSettlement(townId: TownId): void;
  redraw(): void;
  showBar(): void;
  reloadStatus(): Promise<void> | void;
}


export interface TopbarActions extends Navigation {
  filters: import('./filter-actions').FilterActions;
}

export interface PlaybackActions {
  renderPlaybackFrame(ms: number, refreshDrawer: boolean, wallMs?: number): void;
  redraw(): void;
  closeMenus(): void;
}

export interface TimelineActions extends PlaybackActions {
  showRelease?(townId: TownId): boolean;
  endRelease?(): void;
  clearCameraPlan?(): void;
  resetCamera?(): void;
  startRecording(): void;
  stopRecording(): void;
  toggleMenu(which: string): void;
  rebuildAndRender(force: boolean): void;
  cancelScheduledFrame(): void;
  clearHover?(resetWarm?: boolean): void;
  isReducedMotion?(): boolean;
}

export interface RecorderActions extends PlaybackActions {
  isReducedMotion?(): boolean;
  stopReplay(): void;
  startReplayLoop(rec: boolean): void;
  syncTimelineUI(): void;
  onUnsupported(message: string): void;
  saveRecording?(blob: Blob, filename: string): Promise<void>;
  /** Lay the world out for the current replay moment without painting it. */
  rebuildWorld?(): void;
  /** Re-read the on-screen map size after an export borrowed the canvas. */
  resizeViewport?(): void;
}

export interface ViewportActions extends Pick<Navigation, 'openInspect' | 'closeInspect'> {
  yieldCamera?(): void;
  toggleZen?(): void;
  redraw(): void;
  toggleMenu(which: string): void;
  closeMenus(): void;
  updateNav(): void;
  syncTimelineUI(): void;
  togglePlay(): void;
  startRecording(): void;
  stopRecording(): void;
  onFilterReset(): void;
  captureSnapshot?(): void;
  cycleSkin(): void;
  toggleLabels?(): void;
  openPalette(): void;
  isReducedMotion(): boolean;
  onMapTipShow?(): void;
}

export interface SkinActions {
  onCatalogChanged?(): void;
  closeMenus(): void;
  clearTerrainCache(): void;
  baseHooks(): SkinHooks;
  fetchSkins(): Promise<SkinCatalog>;
  redraw(): void;
}

export interface SnapshotCallbacks {
  closeInspect(): void;
  rebuildWorld(): void;
  onStatusLoaded(data: WorldSnapshot, first: boolean): void;
  onControls?(): void;
  onCapabilities(caps: WorldCapabilities): void;
  onVillageAtlas?(): void;
  onVisibility?(paused: boolean): void;
  onDisplay?(display: import('./types.js').HostDisplayPatch): void;
  onOffline(): void;
}

export type TimelineSpan = NonNullable<ReturnType<typeof import('./timeline-state').timelineSpan>>;
