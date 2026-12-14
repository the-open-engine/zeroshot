/**
 * `+24 -6` rising from an agent as it edits a file. Derived at world rebuilds from each working agent's `editTrail`:
 * live, from when an edit was first seen; in replay, from when the replay reached it (`secondsSinceReached`).
 */
import type { Position } from '../../layout/types';
import type { TownId } from '../../repository-bindings.js';
import { secondsSinceReached } from '../../timeline-state';
import type { AppState, Compound } from '../../world-types';

/** Seconds a floater rises and fades. */
export const FLOAT_S = 3.5;
/** A live edit already older than this when first seen is history, not news: it never floats. */
export const FRESH_MS = 20_000;
/** First-seen times are forgotten once well past any floater. */
const FORGET_MS = 120_000;

export interface EditFloater extends Position {
  townId: TownId;
  agentId: string;
  added: number;
  removed: number;
  /** Live: the wall clock when its edits were first seen. Frames age it against `env.nowMs`. */
  startMs: number | null;
  /** Replay: clip or playback seconds since the replay reached the edit, at this step. */
  ageS: number | null;
}

type Agent = Compound['extWorking'][number]['a'];
type Trail = NonNullable<Agent['editTrail']>;

/** Edits that share a timestamp (parallel tool calls) stay apart by their order. */
function editKeys(agentId: string, trail: Trail) {
  const seen = new Map<number, number>();
  return trail.map(([at]) => {
    const n = seen.get(at) ?? 0;
    seen.set(at, n + 1);
    return `${agentId}\0${at}\0${n}`;
  });
}

/** When each live edit was first seen, kept between rebuilds per app state. Only `capture` writes it. */
const FIRST_SEEN = new WeakMap<AppState, Map<string, number>>();

function firstSeenFor(state: AppState) {
  let seen = FIRST_SEEN.get(state);
  if (!seen) FIRST_SEEN.set(state, seen = new Map());
  return seen;
}

/**
 * Note the edits this snapshot shows for the first time. An edit already older than `FRESH_MS`, such as a session's
 * history on page load, gets no time and never floats. Replay keeps no memory.
 */
export function captureFirstSeen(state: AppState, compounds: readonly Compound[], nowMs: number, liveMode: boolean): ReadonlyMap<string, number> {
  const firstSeen = firstSeenFor(state);
  if (!liveMode) return firstSeen;
  for (const comp of compounds) {
    for (const { a } of comp.extWorking) {
      const trail = a.editTrail || [];
      editKeys(a.id, trail).forEach((key, i) => {
        if (!firstSeen.has(key)) firstSeen.set(key, nowMs - trail[i][0] <= FRESH_MS ? nowMs : -Infinity);
      });
    }
  }
  for (const [key, at] of firstSeen) if (at < nowMs - FORGET_MS) firstSeen.delete(key);
  return firstSeen;
}

/** Live: the newest batch of edits first seen less than `FLOAT_S` ago, summed. */
function liveFloat(a: Agent, seen: ReadonlyMap<string, number>, nowMs: number) {
  const trail = a.editTrail || [];
  const starts = editKeys(a.id, trail).map(key => seen.get(key) ?? -Infinity);
  const start = Math.max(-Infinity, ...starts);
  if (nowMs - start >= FLOAT_S * 1000) return null;
  let added = 0, removed = 0;
  trail.forEach(([, add, rem], i) => { if (starts[i] === start) { added += add; removed += rem; } });
  return { added, removed, startMs: start, ageS: null };
}

/** Replay: the newest edit at or before `at`, while the replay is still within `FLOAT_S` of reaching it. */
function replayFloat(state: AppState, a: Agent, at: number) {
  const edit = (a.editTrail || []).findLast(([ms]) => ms <= at);
  const ageS = edit ? secondsSinceReached(state, edit[0]) : null;
  if (!edit || ageS === null || ageS >= FLOAT_S) return null;
  return { added: edit[1], removed: edit[2], startMs: null, ageS };
}

export function placeEditFloaters(state: AppState, compounds: readonly Compound[], opts: { at: number; nowMs: number; liveMode: boolean; seen: ReadonlyMap<string, number> }): EditFloater[] {
  return compounds.flatMap(comp => comp.extWorking.flatMap(({ a, x, y }) => {
    const float = opts.liveMode ? liveFloat(a, opts.seen, opts.nowMs) : replayFloat(state, a, opts.at);
    return float && (float.added || float.removed) ? [{ x, y, townId: comp.townId, agentId: a.id, ...float }] : [];
  }));
}

/** How far along a floater is, 0 to 1, in a frame at `nowMs`; null once it has finished. */
export function floaterProgress(item: Pick<EditFloater, 'startMs' | 'ageS'>, nowMs: number) {
  const ageS = item.ageS ?? (item.startMs === null ? null : (nowMs - item.startMs) / 1000);
  return ageS === null || ageS < 0 || ageS >= FLOAT_S ? null : ageS / FLOAT_S;
}
