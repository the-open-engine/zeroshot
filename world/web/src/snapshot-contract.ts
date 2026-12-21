import type { WorldSnapshot } from './types.js';

export const WORLD_SCHEMA_VERSION = 1;

/** Check the versioned envelope at both transport boundaries. */
export function readSnapshot(input: unknown): WorldSnapshot {
  if (!input || typeof input !== 'object') throw new Error('Expected a world snapshot');
  const value = input as Record<string, unknown>;
  if (value.schemaVersion !== WORLD_SCHEMA_VERSION) {
    throw new Error('Unsupported world snapshot version');
  }
  const targets = value.loading === true ? value.factories ?? [] : value.factories;
  if (!Array.isArray(targets)) {
    throw new Error('Expected a list of world targets');
  }
  for (const key of ['markers', 'expeditions', 'expeditionTimeline', 'externalAgents', 'externalAgentTimeline', 'relations', 'workspaces']) {
    if (value[key] !== undefined && !Array.isArray(value[key])) throw new Error(`Expected an array for ${key}`);
  }
  return value as WorldSnapshot;
}
