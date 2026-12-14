export type * from './generated/snapshot';
import type { Lane as WireLane, Expedition, Run } from './generated/snapshot';
export type Lane = WireLane & { _replayedRun?: Run };
export type StepSpan = NonNullable<Expedition['steps']>[number];

/** Shared job/workflow failure states for replay and station alert presentation. */
export function isFailedOperationState(state: string | null | undefined) {
  return state === 'failed' || state === 'abandoned';
}
