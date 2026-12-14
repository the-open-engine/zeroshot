/** Internal map feature contract. Runtime geometry and UI are consumers of cached items. */
import type { WorldApp } from '../app-types';
import type { Camera } from '../camera';
import type { GroundSpace } from '../ground-space';
import type { CompoundContext, District, FactoryFrame, Position, Station } from '../layout/types';
import type { Expedition, Factory } from '../factory-types';
import type { PaletteCommand } from '../palette-commands';
import type { SearchEntry } from '../palette-search';
import type { SkinGeometry } from '../skin-geometry';
import type { AppState, Compound, LabelCaption, RenderEnv, Selection, World } from '../world-types';

export const LAYER_PHASES = ['towns', 'highways', 'folders', 'metaTowers', 'streets', 'work', 'landscape'] as const;
export type LayerPhase = typeof LAYER_PHASES[number];
export type LayerGeometry = Pick<SkinGeometry, '_env' | 'ctx' | 'cam'> & { readonly tokens?: SkinGeometry['tokens'] };
/** Founded town anchors exist at towns; folder geometry and stations appear as their phases finish. */
export interface LayerTown {
  readonly townId: string;
  readonly cx: number;
  readonly cy: number;
  readonly f: Readonly<Factory>;
  readonly snap: Readonly<FactoryFrame>;
  readonly folders?: Readonly<Pick<CompoundContext, 'pf' | 'coreR' | 'liveMode' | 'refNow'> & {
    liveOuterR: number;
    districts: readonly Readonly<District>[];
    districtMap: ReadonlyMap<string, Readonly<District>>;
    runs: readonly Expedition[];
  }>;
  readonly stations?: readonly Readonly<Station>[];
}
export interface DeriveContext {
  state: AppState;
  world: World;
  at: number;
  nowMs: number;
  readonly towns: readonly LayerTown[];
  /** Read-only during derive. Only claim may reserve ground. */
  ground: GroundSpace;
  streets: number[][];
}
export interface LayerLabel extends Position {
  id: string; html: string; cls: string; prio: number;
  wx?: number; wy?: number;
  selection?: Selection; onclick(): void; rec?: LabelCaption | null;
  allowIconOverlap?: boolean;
}
export interface LayerLabelContext {
  state: AppState; cam: Camera; spotlightTownId?: string; add(spec: LayerLabel): void;
  actions: { openInspect(selection: Selection): void };
}
export interface LayerFrame {
  env: RenderEnv; t: number;
  shown: Compound[];
}
export interface Layer<Item, Captured = undefined> {
  id: string;
  lifetime: 'lasting' | 'passing';
  phase: LayerPhase;
  /** Snapshot feature-local observation memory once, before pure derivation. Never called in frames. */
  capture?(ctx: DeriveContext): Captured;
  derive(ctx: DeriveContext, captured: Captured): Item[];
  key(item: Item): string;
  position(item: Item): Position;
  claim?(ground: GroundSpace, items: Item[], ctx: DeriveContext): void;
  /** Defaults are owned by the feature, so omitted hooks in older skins still draw. */
  draw(g: LayerGeometry, item: Item, t: number): void;
  /** Compatibility belongs to the feature that owns the old names, not to frame dispatch. */
  legacySkin?: {
    defaults: Readonly<Record<string, (...args: never[]) => void>>;
    resolve(hooks: Readonly<Record<string, unknown>>): (g: LayerGeometry, item: Item, t: number) => void;
  };
  depth?(item: Item): number;
  visible?(item: Item, state: AppState): boolean;
  townId?(item: Item): string | undefined;
  hits?(env: RenderEnv, item: Item): void;
  labels?(ctx: LayerLabelContext, items: readonly Item[]): { x: number; y: number; w: number; h: number }[];
  selections?: Record<string, {
    id?(sel: Selection): string;
    priority?: number;
    /** Map-only selections resolve their current location instead of opening a drawer. */
    focus?(state: AppState, selection: Selection): (Position & { townId: string; radius: number; minScale?: number }) | undefined;
  }>;
  commands?(app: WorldApp): PaletteCommand[];
  /** Unlike static commands, these entries follow the current map and its filters. */
  targets?(app: WorldApp): SearchEntry[];
}
/** Type erasure happens only at registration; each layer's own callbacks retain Item. */
export interface RegisteredLayer extends Omit<Layer<unknown, unknown>, 'claim'> {
  claim?: Layer<unknown, unknown>['claim'];
}
export interface LayerBatch { layer: RegisteredLayer; items: unknown[] }
export type LayerDrawHook<G = LayerGeometry> = (g: G, item: never, t: number) => void;
export type LayerDrawHooks<G = LayerGeometry> = Readonly<Record<string, LayerDrawHook<G>>>;
