/** The application shell is available while its controllers are being wired. */
import type { WorldDom } from './dom.js';
import type { HudStore } from './hud/hud-store';
import type { PrefStore } from './store.js';
import type { WorldTransport } from './types.js';
import type { AppState, HitRegistry } from './world-types.js';

export interface AppControllers {
  replay: ReturnType<typeof import('./replay-controls').createReplayControls>;
  zen: ReturnType<typeof import('./zen-mode').createZenMode>;
  snapshots: Pick<ReturnType<typeof import('./snapshot-controller').createSnapshotController>, 'loadStatus' | 'showRelease' | 'endRelease' | 'holdLive'>;
  palette: ReturnType<typeof import('./command-palette').createCommandPalette>;
  village: import('./village-store').VillageStore;
  topbar: ReturnType<typeof import('./topbar').createTopbar>;
  targets: import('./target-actions').TargetActions;
  skins: ReturnType<typeof import('./skins-runtime').createSkinRuntime>;
  timeline: ReturnType<typeof import('./timeline-ui').createTimelineUI>;
  viewport: ReturnType<typeof import('./viewport').createViewport>;
  snapshot: ReturnType<typeof import('./png-snapshot').createPngSnapshot>;
  recorder: ReturnType<typeof import('./recorder').createRecorder>;
}

export interface WorldApp extends AppControllers {
  dom: WorldDom;
  hud: HudStore;
  state: AppState;
  prefs: PrefStore;
  transport: WorldTransport;
  still: MediaQueryList;
  ctx: CanvasRenderingContext2D;
  hits: HitRegistry;
  labels: ReturnType<typeof import('./labels').createLabelController>;
  rebuildWorld(): void;
  resetAuditLayout(): void;
}

export interface RenderLoop {
  redraw(): void;
  paintNow(): void;
  paintSnapshot(canvas: HTMLCanvasElement, dpr: number): void;
  renderPlaybackFrame(ms: number, refreshDrawer: boolean, wallMs?: number): void;
  clearTerrainCache(): void;
  cancelScheduledFrame(): void;
}
