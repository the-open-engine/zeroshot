import type { HostLink, HostConfig, SnapshotData, WorldSnapshot } from './generated/snapshot';
export type { HostLink, HostConfig, SnapshotData, WorldSnapshot } from './generated/snapshot';
import type { BrowseFolderResult, RepoSuggestion, TargetCatalog, TargetMutationResult } from './target-types.js';

export type WorldEntity = { kind: 'repository' | 'run'; id: string };

export interface WorldCapabilities {
  openRepository?: boolean;
  openRun?: boolean;
  runActions?: boolean;
  runHistory?: boolean;
  village?: boolean;
  localActions: boolean;
  recording: boolean;
}

export interface SkinCatalogItem {
  id: string;
  builtin: boolean;
  url?: string;
  name?: string;
  tagline?: string;
}

export interface SkinCatalog {
  skins: SkinCatalogItem[];
}

export interface HostDisplayPatch {
  skin?: string;
  lighting?: 'day' | 'night';
}

export interface PushHandlers {
  onError?: (message: string) => void;
  onStatus?: (data: WorldSnapshot, controlsOnly?: boolean) => void;
  onCapabilities?: (caps: WorldCapabilities) => void;
  onVillageAtlas?: () => void;
  onVisibility?: (paused: boolean) => void;
  onDisplay?: (display: HostDisplayPatch) => void;
}

interface HostNavigation {
  navigate?(entity: WorldEntity): void;
}

export interface WorldTransport extends HostNavigation {
  readonly capabilities: WorldCapabilities;
  fetchVillage?: import('./village-stream').FetchVillage;
  fetchStatus(): Promise<WorldSnapshot>;
  refreshHistory?(): Promise<void>;
  fetchSkins(): Promise<SkinCatalog>;
  reportError?(message: string): void;
  fetchTargets?(): Promise<TargetCatalog>;
  suggestTargets?(query: string): Promise<RepoSuggestion[]>;
  addTarget?(path: string): Promise<TargetMutationResult>;
  removeTarget?(target: string, alsoHide?: boolean): Promise<TargetMutationResult>;
  setTargetVisibility?(target: string, visible: boolean, promote?: boolean): Promise<TargetMutationResult>;
  clearHiddenTargets?(): Promise<TargetMutationResult>;
  browseTargetFolder?(initialDir?: string): Promise<BrowseFolderResult>;
  subscribeStatus?(receive: (data: WorldSnapshot) => void, connection: (open: boolean) => void): () => void;
  subscribePush?(handlers: PushHandlers): () => void;
}
