import { setHarnessCatalog } from './harness-catalog';
/** Shared DOM-free application of a status snapshot, including replay indexes. */
import type { AppState } from './world-types.js';
import type { WorldSnapshot } from './types.js';
import { indexTemporalData } from './projection-index.js';
import { indexRecentWork } from './recent-work.js';

function syncHiddenTargets(state: AppState, data: WorldSnapshot) {
  if (state.targetsEditable || Array.isArray(data.hiddenTargets)) {
    state.hiddenTargets = new Set(data.hiddenTargets || []);
  }
}

function syncMarkers(state: AppState, data: WorldSnapshot) {
  state.markers = data.markers || [];
  state.markerDiagnostics = data.markerDiagnostics;
}

export function applyStatusPayload(state: AppState, data: WorldSnapshot) {
  state.hostRevision = data.hostRevision;
  state.harnesses = data.harnesses;
  setHarnessCatalog(data.harnesses);
  state.factories = data.factories || [];
  syncMarkers(state, data);
  state.collisions = data.collisions || [];
  state.expeditions = data.expeditions || [];
  state.expeditionTimeline = data.expeditionTimeline || [];
  state.externalAgents = data.externalAgents || [];
  state.externalAgentTimeline = data.externalAgentTimeline || [];
  state.relations = data.relations || [];
  syncHiddenTargets(state, data);
  state.loading = Boolean(data.loading);
  state.cached = data.cached;
  state.runDiscovery = data.runDiscovery;
  state.hydrating = Boolean(data.hydrating || data.loading);
  state.lastAt = data.at || state.lastAt;
  indexTemporalData(state);
  state.lastWorkByRepo = indexRecentWork(state);
}
