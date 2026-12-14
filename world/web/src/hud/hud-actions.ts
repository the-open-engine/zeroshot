/** Navigation, filter, menu, and architectural-quarter HUD action contracts. */
import { type TownId } from '../repository-bindings.js';
import type { BrowseFolderResult, RepoSuggestion } from '../target-types';
import type { MapActions, Navigation } from '../ui-types';
import type { LabelMode } from '../ui-types';
import type { TimelineHudActions } from './hud-timeline-actions';

type QuarterNavActions = Pick<MapActions, 'focusWorldArea' | 'villageTile' | 'wardByPath' | 'jumpToSettlement'>;

export interface NavigationHudActions extends Navigation, QuarterNavActions {
  openPalette(): void;
  toggleMenu(which: string | null): void;
  closeMenus(): void;
  selectSkin(id: string): void;
  setLabelMode(mode: LabelMode): void;
  setVillageLayout(mode: import('../village-layouts/controls').LayoutChoice): void;
  setLightingMode(mode: import('../lighting/mood').LightingMode): void;
  setTooltips(enabled: boolean): void;
  captureSnapshot(): void;
  setSnapshotStamp(enabled: boolean): void;
  toggleZen(): void;
}

export interface ControlHudActions {
  applyFilters(): void;
  resetFilters(): void;
  toggleActiveFilter(): void;
  toggleWorked24hFilter(): void;
  toggleFactoriesFilter(): void;
  loadTargetsCatalog(force?: boolean): Promise<void>;
  setSettlementVisible(townId: TownId, visible: boolean): Promise<void>;
  addTargetPath(path: string): Promise<{ ok: boolean; name?: string; path?: string; error?: string }>;
  removeTarget(townId: TownId): Promise<void>;
  clearHiddenTargets(): Promise<void>;
  suggestTargets(query: string): Promise<RepoSuggestion[]>;
  browseTargetFolder(): Promise<BrowseFolderResult>;
  reloadStatus(): void | Promise<void>;
}

export type HudActions = NavigationHudActions &
  ControlHudActions &
  TimelineHudActions &
  {
    redraw(): void;
  };
