/** Shared external-agent focus for the roster and scripted navigation. */
import { liveAgentPose } from './agent-motion';
import type { Bounds } from './camera';
import type { AppState } from './world-types';

export function externalAgentBounds(state: AppState, id: string): Bounds | undefined {
  // A seek may precede its first paint, so never reuse a cached live walk in replay.
  const live = state.tlLive && state.world?.liveMode ? liveAgentPose(state, id) : undefined;
  const placed = state.world?.compounds.flatMap(comp => [...comp.extWorking, ...comp.extBench?.seats ?? []])
    .find(agent => agent.a.id === id);
  const position = live ?? placed;
  if (!position) return;
  return { x1: position.x - 2, x2: position.x + 2, y1: position.y - 2, y2: position.y + 2, topZ: 35 };
}
