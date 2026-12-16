/** Shared pure types for customizable CLI / headless timeline renders. */
import type { CameraPose } from './camera.js';
import type { LightingMode } from './lighting/mood.js';
import type { TownId } from './repository-bindings.js';
import type { VillageLayoutId } from './village-layouts/index.js';

export type RenderFormat = 'mp4' | 'webm' | 'gif' | 'png' | 'frames';
export type RenderPace = 'activity' | 'linear';
export type RenderCameraMode = 'auto' | 'reveal' | 'overview' | 'static' | 'script';
export type ShotEase = 'smooth' | 'linear' | 'cut';

export interface RenderShotKeyframe {
  at?: number;
  seconds?: number;
  target?: string;
  pose?: CameraPose;
  padding?: number;
  ease?: ShotEase;
  label?: string;
}

interface HudToggles {
  date?: boolean;
  counters?: boolean;
  floaters?: boolean;
  locator?: boolean;
  place?: boolean;
  openingCard?: boolean;
  closingCard?: boolean;
}

export interface RenderVersion { at: number; label: string }

interface HudCopy {
  versions?: readonly RenderVersion[];
  summary?: boolean;
  watermark?: string;
  title?: string;
  subtitle?: string;
  endTitle?: string;
  accent?: string;
  logoUrl?: string;
}

export interface RenderHudConfig extends HudToggles, HudCopy {}

export interface ResolvedRenderHud extends Required<HudToggles>, HudCopy {
  watermark: string;
}

interface RenderVideoConfig {
  width: number;
  height: number;
  dpr: number;
  fps: number;
  durationS: number;
  bitrate: number;
  format: RenderFormat;
}

interface RenderTimeConfig {
  from?: string;
  to?: string;
  days?: number;
  release?: boolean | string;
  pace: RenderPace;
  quietShare?: number;
  endHoldS: number;
  exposureS: number;
}

interface RenderCameraConfig {
  camera: RenderCameraMode;
  followAction: boolean;
  focus?: string;
  pose?: CameraPose;
  shots?: RenderShotKeyframe[];
}

interface RenderVisualConfig {
  skin?: string;
  skinUrl?: string;
  lighting?: LightingMode;
  labels?: 'off' | 'minimal' | 'all';
  villageLayout?: VillageLayoutId;
  reducedMotion?: boolean;
  dissolve?: boolean;
  at?: number;
  captureThumbnail?: boolean;
  hud: ResolvedRenderHud;
  planOnly?: boolean;
}

export interface RenderJobConfig
  extends RenderVideoConfig, RenderTimeConfig, RenderCameraConfig, RenderVisualConfig {}

export interface ResolvedShotTarget {
  pose: CameraPose;
  subjects: TownId[];
  place?: TownId;
  label?: string;
}

export interface PlannedShotKey {
  at: number;
  seconds: number;
  target?: string;
  pose: CameraPose;
  ease: ShotEase;
  subjects: TownId[];
  label?: string;
}
