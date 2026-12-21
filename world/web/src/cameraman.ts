/** Films a planned clip frame by frame: points the camera where the plan says, and records what each shot is about. */
import { type TownId } from './repository-bindings.js';
import { applyCameraGoal, type CameraPose } from './camera.js';
import type { AppState } from './world-types.js';

export interface ShotPlan {
  /** The planned picture at shot position `at` (shots are counted from 0, fractions are in between). */
  camera(at: number): CameraPose;
  /** The repositories the shot at `at` is about. */
  subject(at: number): TownId[];
  /** In a close clip, the town the shot at `at` is on and how far its name has faded in. */
  place?(at: number): { townId: TownId; shown: number } | null;
}

/**
 * Returns the function that points the camera for the shot position of each frame, in order. It also records what the
 * shot is about and whether the camera is mid-zoom, so the ground keeps its stepped zoom level while it moves.
 */
export function cameraman(state: AppState, plan: ShotPlan) {
  let zoom = NaN;
  return (at: number) => {
    const pose = plan.camera(at);
    applyCameraGoal(state.cam, pose, true);
    const place = plan.place?.(at) || undefined;
    state.shot = { subjects: new Set(plan.subject(at)), gliding: Math.abs(Math.log(pose.scale) - zoom) > 1e-6, place };
    zoom = Math.log(pose.scale);
  };
}
