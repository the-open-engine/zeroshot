import { grouping, topFolder, buildingPath } from './village-grouping.js';
/** Replay observed live transitions without borrowing the current state or location. */
import type { ExternalAgent } from './factory-types.js';
import type { AppState } from './world-types.js';
import { EXT_IDLE_COOLDOWN_MS } from './constants.js';

/**
 * In a timelapse a pause shorter than this many frame exposures (0.75 s of film each) leaves an agent at its desk, and
 * one that stopped sits on the bench at least twice as long: an agent that works in bursts would otherwise jump
 * between its desk and the bench, and in and out of town, many times a second.
 */
const HOLD_EXPOSURES = 3;

/** How long after its last work an agent still counts as idle in town, given how long a pause it works through. */
const idleWindow = (holdMs: number) => Math.max(EXT_IDLE_COOLDOWN_MS, 2 * holdMs);

/** Work that ended up to `holdMs` before the moment still counts as going on. */
function spanHitAt(spans: number[][] | undefined, epochMs: number, holdMs: number) {
  let idleMs = null;
  for (const [sMs, eMs] of spans || []) {
    if (sMs <= epochMs && epochMs - holdMs <= eMs) return { state: 'working', lastActiveMs: Math.min(epochMs, eMs) };
    if (eMs < epochMs && epochMs - eMs <= idleWindow(holdMs)) idleMs = eMs;
  }
  return idleMs != null ? { state: 'idle', lastActiveMs: idleMs } : null;
}

function externalAgentStateAt(a: ExternalAgent, epochMs: number, exposureMs: number) {
  const hit = spanHitAt(a.spans, epochMs, exposureMs);
  if (hit) return hit;
  if (a.live && epochMs >= a.startedMs!) return { state: 'idle', lastActiveMs: a.startedMs! };
  return null;
}

const BUSY = new Set(['working', 'awaiting_input', 'needs_input']);

/**
 * An agent's activity spans are its transcript's record of when it worked; live observations are snapshots taken now
 * and then. Inside a span the agent was working, whatever the last snapshot before it said.
 */
function withSpans(observed: ExternalAgent, a: ExternalAgent, epochMs: number, exposureMs: number): ExternalAgent {
  if (BUSY.has(observed.state || '') || spanHitAt(a.spans, epochMs, exposureMs)?.state !== 'working') return observed;
  return { ...observed, state: 'working' };
}

export function externalAgentsAt(state: AppState, epochMs: number | null) {
  if (epochMs == null) return state.externalAgents || [];
  const exposureMs = (state.tlExposureMs || 0) * HOLD_EXPOSURES;
  const folders = new Map((state.factories || []).map(f => [f.factory, new Set((f.folders || []).map(fl => fl.name))]));
  return (state.externalAgentTimeline || []).flatMap(a => {
    // Resolve recorded appearance once per projection, before any frame draws it.
    const style = a.harnessStyleTrail?.findLast(([at]) => at <= epochMs)?.[1];
    if (style) a = { ...a, harnessStyle: style };
    const known = a.attachedTo ? folders.get(a.attachedTo) : undefined;
    const observed = observedAt(a, epochMs, known);
    const projected = observed === undefined ? inferredAt(a, epochMs, exposureMs, known) : observed && withSpans(observed, a, epochMs, exposureMs);
    return projected ? [projected] : [];
  });
}

/**
 * A replayed agent stands at the folder it worked in most during each half hour of the clock. Following its very last
 * file would throw it between folders many times a second in a timelapse.
 */
export const FOLDER_PERIOD_MS = 30 * 60_000;

/** A search pattern such as `{web,src}/**` that older recordings kept as the file an agent was working on. */
const isPattern = (file: string) => /[*?[\]{}]/.test(file);

/** The value seen most often, the first seen among equals. */
function busiest<T>(values: T[]) {
  const counts = new Map<T, number>();
  for (const v of values) counts.set(v, (counts.get(v) || 0) + 1);
  return [...counts].sort((x, y) => y[1] - x[1])[0]?.[0];
}

type Worked = Pick<ExternalAgent, 'fileTrail' | 'workTrail' | 'folder'>;

/**
 * Where a replayed agent works at `epochMs`: the building it worked in most that half hour, by its transcript's record
 * (`workTrail`), else by the files it was seen on. Files in folders its town has (`known`) come first, so build output or
 * run data is not taken for the code it works on.
 */
export function workAt(a: Worked, epochMs: number, known?: Set<string>): { folder?: string; workPath?: string } {
  const from = Math.floor(epochMs / FOLDER_PERIOD_MS) * FOLDER_PERIOD_MS;
  if (a.workTrail?.length) {
    const [, path] = a.workTrail.findLast(([ms]) => ms < from + FOLDER_PERIOD_MS) || a.workTrail[0];
    return { folder: grouping.topGroup(path), workPath: path };
  }
  const all = a.fileTrail?.filter(([, file]) => !isPattern(file));
  const inTown = known && all?.filter(([, file]) => known.has(topFolder(file) ?? ''));
  const trail = inTown?.length ? inTown : all;
  if (!trail?.length) return { folder: a.folder };
  const within = trail.filter(([ms]) => ms >= from && ms < from + FOLDER_PERIOD_MS).map(([, file]) => file);
  const files = within.length ? within : [(trail.findLast(([ms]) => ms <= epochMs) || trail[0])[1]];
  const folder = busiest(files.map(topFolder));
  return { folder, workPath: busiest(files.filter(f => topFolder(f) === folder).map(buildingPath)) };
}

export const folderAt = (a: Worked, epochMs: number, known?: Set<string>) => workAt(a, epochMs, known).folder;

function inferredAt(a: ExternalAgent, epochMs: number, exposureMs: number, known?: Set<string>): ExternalAgent | null {
  if (a.startedMs == null || a.startedMs > epochMs) return null;
  if (a.endedMs != null && epochMs > a.endedMs + idleWindow(exposureMs)) return null;
  const hit = externalAgentStateAt(a, epochMs, exposureMs);
  if (!hit) return null;
  const recent = (a.recent || []).filter(action => action.at && Date.parse(action.at) <= epochMs);
  return { ...a, ...workAt(a, epochMs, known), recent, health: [], steering: { canSend: false, canStop: false }, state: hit.state, lastActive: new Date(hit.lastActiveMs).toISOString() };
}

function observedAt(agent: ExternalAgent, epochMs: number, known?: Set<string>): ExternalAgent | null | undefined {
  const changes = agent.observations || [];
  for (let i = changes.length - 1; i >= 0; i--) {
    const change = changes[i];
    if (change.atMs > epochMs) continue;
    if (change.state === 'stopped') return null;
    const location = change.folder === undefined ? workAt(agent, epochMs, known) : {};
    return { ...agent, ...location, ...change, fileTrail: [],
      health: change.health || [],
      steering: { ...change.steering, canSend: false, canStop: false },
      lastActive: change.lastActive || new Date(change.atMs).toISOString() };
  }
  return undefined;
}
