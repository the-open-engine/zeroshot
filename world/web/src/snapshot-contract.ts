import type { WorldSnapshot } from './types.js';

export const WORLD_SCHEMA_VERSION = 1;

function supportedVersion(version: unknown) {
  return version === undefined || version === WORLD_SCHEMA_VERSION;
}

/** Check the envelope at both transport boundaries. Unversioned snapshots predate v1. */
export function readSnapshot(input: unknown): WorldSnapshot {
  if (!input || typeof input !== 'object') throw new Error('Expected a world snapshot');
  const value = input as Record<string, unknown>;
  if (!supportedVersion(value.schemaVersion)) {
    throw new Error('Unsupported world snapshot version');
  }
  const targets = value.loading === true ? value.factories ?? [] : value.factories;
  if (!Array.isArray(targets)) {
    throw new Error('Expected a list of world targets');
  }
  for (const key of ['markers', 'expeditions', 'expeditionTimeline', 'externalAgents', 'externalAgentTimeline', 'relations']) {
    if (value[key] !== undefined && !Array.isArray(value[key])) throw new Error(`Expected an array for ${key}`);
  }
  return value as WorldSnapshot;
}
