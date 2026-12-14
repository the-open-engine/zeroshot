import type { RichPullRequest, MergeQueueEntry, BacklogItem, RepoRelease, RecentFailure, RepoPipelineData } from '../../generated/snapshot';
export type { RichPullRequest, MergeQueueEntry, BacklogItem, RepoRelease, RecentFailure, RepoPipelineData } from '../../generated/snapshot';
export type MainCiState = NonNullable<import('../../generated/snapshot').RepoPipelineData['mainCi']>;
/** Pure domain contracts for conditional pipeline landmarks, agent posture, and live pulse events. */
import { type TownId } from '../../repository-bindings.js';
import type { PullRequest } from '../../branch-status';
import type { Position } from '../../layout/types';
export type PrBayState = 'draft' | 'checking' | 'ready' | 'failing' | 'blocked' | 'stale' | 'open';
/** `testing` runs a test or check; `running` is any other shell command. */
export type AgentPosture = 'reading' | 'editing' | 'testing' | 'running' | 'thinking' | 'planning' | 'waiting' | 'stalled';

export interface PipelinePr extends RichPullRequest {
  slot: number;
  bayState: PrBayState;
  ribbonColor: string | null;
  stale: boolean;
}

export interface BacklogDepot extends Position {
  total: number;
  /** Items explicitly queued or ready to start; zero when nothing is labelled. */
  readyCount: number;
  /** Open p0/p1 items. */
  urgentCount?: number;
  items: BacklogItem[];
  tier: 1 | 2 | 3;
}

export interface PrYard extends Position {
  bays: PipelinePr[];
  overflow: number;
  total: number;
  hasFailing: boolean;
  hasReady: boolean;
  hasChecking: boolean;
}

export interface MergeGate extends Position {
  entries: MergeQueueEntry[];
  total: number;
  cooling: boolean;
  activeCheck: boolean;
  recentMergePulse: number;
}

export interface ReleaseBeacon extends Position, RepoRelease {
  recent: boolean;
}

/** The scrapyard also displays health alerts on still-running executions. */
export interface ScrapyardEntry extends RecentFailure {
  source: 'outcome' | 'health';
}

export interface Scrapyard extends Position {
  failures: ScrapyardEntry[];
  intensity: number;
}

export interface SocketHysteresis {
  mergeGateCooling: boolean;
  recentMergePulse: number;
}

export interface CompoundPipeline {
  mainCi: MainCiState;
  backlogDepot: BacklogDepot | null;
  prYard: PrYard | null;
  mergeGate: MergeGate | null;
  releaseBeacon: ReleaseBeacon | null;
  scrapyard: Scrapyard | null;
  districtHeat: Map<string, number>;
}
// The pipeline layer owns this compound field, so core world types never import this layer.
declare module '../../world-scene-types' { interface Compound { pipeline?: CompoundPipeline } }

export interface AgentHealthFlags {
  contextHigh: boolean;
  rateLimited: boolean;
  retrying: boolean;
  stalled: boolean;
  needsInput: boolean;
}

export interface WorldPulseEvent extends Position {
  id: string;
  repoKey?: string;
  townId: TownId;
  kind: 'commit' | 'merge' | 'evict' | 'ci' | 'claim' | 'pr' | 'queue' | 'milestone' | 'delivery' | 'failure' | 'stall' | 'repair';
  text: string;
  tone: 'ok' | 'bad' | 'warn' | 'gold' | 'cyan';
  color?: string;
  z: number;
  atMs: number;
  durationMs: number;
  route?: { pts: number[][]; length: number };
}
