import { ApiError } from './api';
import { isRecordedObject } from './recorded-value';
import {
  readHistoryRevision,
  readObservation,
  readPageRuntimeFailure,
  readRuntimeFailure,
} from './history-contract';
import type { HistoryEvent, HistoryPage, RunDetail } from './run-history';

export function isRunPosition(value: unknown): value is string {
  return typeof value === 'string' && /^r5\.[0-9]+\.[a-f0-9]{64}$/.test(value);
}
function invalid(): never {
  throw new ApiError(
    200,
    'invalid_history',
    'History contains an invalid run position. Reload to try again.'
  );
}
function header(value: Record<string, unknown>, id: string) {
  if (value.runId !== id)
    throw new ApiError(200, 'run_identity_mismatch', 'History returned a different run.');
  if (value.version !== 2 || value.projectionVersion !== 2)
    throw new ApiError(
      200,
      'incompatible_history',
      'Upgrade the client and target to the v5 run contract.'
    );
  if (
    !isRunPosition(value.definitionPosition) ||
    readHistoryRevision(value.historyRevision) === undefined
  )
    invalid();
  for (const field of [
    'partId',
    'currentPartId',
    'parts',
    'partCount',
    'ledgerRanges',
    'partAfterCursor',
    'partHeadCursor',
    'partNextCursor',
  ])
    if (Object.hasOwn(value, field)) invalid();
  readObservation(value.observation);
}
export function readV5Detail(value: unknown, id: string, at?: string): RunDetail {
  if (!value || typeof value !== 'object') invalid();
  const detail = value as RunDetail;
  header(value as Record<string, unknown>, id);
  if (
    !isRunPosition(detail.cursor) ||
    !isRunPosition(detail.history?.initialCursor) ||
    detail.history?.cursor !== detail.cursor ||
    !detail.graph ||
    !detail.runtime ||
    (at !== undefined && at !== detail.definitionPosition)
  )
    invalid();
  readRuntimeFailure(detail.runtimeFailure, detail.cursor);
  return detail;
}
export function readV5Page(value: unknown, id: string, after?: string): HistoryPage {
  if (!value || typeof value !== 'object') invalid();
  const page = value as HistoryPage;
  header(value as Record<string, unknown>, id);
  if (
    !isRunPosition(page.afterCursor) ||
    !isRunPosition(page.nextCursor) ||
    !isRunPosition(page.headCursor) ||
    (after !== undefined && page.afterCursor !== after) ||
    !Array.isArray(page.events) ||
    page.events.length > 256 ||
    typeof page.complete !== 'boolean' ||
    typeof page.finished !== 'boolean' ||
    page.complete !== (page.nextCursor === page.headCursor)
  )
    invalid();
  const seen = new Set<string>();
  for (const record of page.events) {
    if (
      !isRunPosition(record.cursor) ||
      record.cursor === page.afterCursor ||
      seen.has(record.cursor) ||
      !isRunPosition(record.definitionPosition) ||
      record.partId !== undefined ||
      !record.event
    )
      invalid();
    validateEvent(record.event as unknown as Record<string, any>, id);
    seen.add(record.cursor);
  }
  if (page.nextCursor === page.afterCursor && page.events.length) invalid();
  readPageRuntimeFailure(page);
  return page;
}
export function appendV5History(
  previous: readonly HistoryEvent[],
  page: HistoryPage,
  expected?: string
): HistoryEvent[] {
  readV5Page(page, page.runId ?? '', expected);
  const seen = new Map(previous.map((record) => [record.cursor, record]));
  const added: HistoryEvent[] = [];
  for (const record of page.events) {
    const old = seen.get(record.cursor);
    if (old) {
      if (JSON.stringify(old) !== JSON.stringify(record)) invalid();
    } else {
      seen.set(record.cursor, record);
      added.push(record);
    }
  }
  return [...previous, ...added];
}

// These paths are contract envelopes; never scan or rewrite authored input/output values.
function validateEvent(event: Record<string, any>, root: string) {
  let reference;
  switch (event.kind) {
    case 'node_started':
    case 'execution_voided':
    case 'wait_deferred':
    case 'request_deferred':
    case 'execution_restored':
      reference = event.reference;
      break;
    case 'node_completed':
      reference = event.completion?.reference;
      break;
    case 'vector': {
      const vector = event.vector;
      if (vector?.runId !== root) invalid();
      if (vector.kind === 'answer') validateAnswer(vector);
      return;
    }
    default:
      return;
  }
  if (
    !reference ||
    reference.runId !== root ||
    !/^nv2-[a-f0-9]{64}$/.test(reference.execution) ||
    reference.originRunId !== undefined ||
    reference.publicRunId !== undefined
  )
    invalid();
}

function validateAnswer(vector: Record<string, any>) {
  const actor = vector.answeredBy;
  const answer = vector.answer;
  const unavailable = vector.answerUnavailable === undefined ? false : vector.answerUnavailable;
  if (
    typeof unavailable !== 'boolean' ||
    (unavailable
      ? Object.hasOwn(vector, 'answer') || actor?.kind !== 'unknown'
      : !isRecordedObject(answer) ||
        !Object.hasOwn(answer, 'output') ||
        !isRecordedObject(answer.signals) ||
        Object.values(answer.signals).some((label) => typeof label !== 'string')) ||
    !actor ||
    typeof actor.kind !== 'string' ||
    !actor.kind.trim() ||
    (actor.id != null && (typeof actor.id !== 'string' || !actor.id.trim())) ||
    (actor.kind === 'run' && actor.id == null) ||
    (actor.kind === 'unknown' && actor.id != null) ||
    typeof actor.displayName !== 'string' ||
    !actor.displayName.trim() ||
    new TextEncoder().encode(actor.displayName).length > 128 ||
    (actor.kind !== 'unknown' &&
      (!Number.isSafeInteger(vector.answeredAt) || vector.answeredAt <= 0))
  )
    invalid();
}
