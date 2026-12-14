/** Pure replay and clip-export shapes kept on app state: the replay clock and the shot being filmed. */
import type { TownId } from './repository-bindings.js';
import type { ResolvedRenderHud } from './render-types.js';

/**
 * Maps replay moments to the seconds of clip or playback since the replay reached them. A clip export sets the
 * frames form each frame, playback sets the rate form each step. Neither is set under reduced motion.
 */
export type ReplayClock =
  | { kind: 'frames'; frame: number; fps: number; frameMs: readonly number[] }
  | { kind: 'rate'; atMs: number; msPerS: number; heldS?: number };

/** `amount` commits that just landed in `folder` of repository `townId`; `age` runs from 0 (just landed) to 1 (gone). */
export interface Floater { townId: TownId; folder: string; amount: number; age: number }

/** What the video shot being filmed is about, set for each frame. */
export interface ClipShot {
  /** The repositories the shot is about: they show their folder names at any zoom, like a focused one. */
  subjects: Set<TownId>;
  /** Whether the planned camera is mid-zoom. */
  gliding: boolean;
  /** In a close clip, the town the camera is on and how far its name has faded in, 0 to 1. */
  place?: { townId: TownId; shown: number };
  floaters?: Floater[];
  /** How far the opening title has faded in, 0 to 1. */
  opening?: number;
  /** How far the closing totals have faded in, 0 to 1. */
  ending?: number;
  /** The closing numbers of a close clip: what happened in its range. Without them the card counts what exists. */
  card?: RangeTotals;
  /** Optional custom render HUD toggles and copy overrides. */
  hud?: ResolvedRenderHud;
  /** Optional custom place label override for scripted shots. */
  placeLabel?: string;
  /** Optional preloaded logo image drawn on the opening title card. */
  logoImage?: HTMLImageElement;
}

/** What happened in a clip's range: repositories with work, agent sessions, hours agents worked, and commits. */
export interface RangeTotals { repositories: number; agents: number; agentHours: number; commits: number }
