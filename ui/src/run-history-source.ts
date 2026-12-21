import { readV5Detail, readV5Page, appendV5History } from './history-v5';
import { parseLosslessJson } from './lossless-json';
import { ApiError, type ApiClient } from './api';
import { appendGroupedHistory, runPosition } from './grouped-history';
import { watchHistoryEvents, type HistoryObserver } from './history-stream';
import { historyRetryDelay } from './history-response';
import type { HistoryRetryDelay } from './history-readiness';
import {
  historyCursorSequence as cursorSequence,
  invalidRuntimeFailure,
  validateFailureContext,
  readPageRuntimeFailure,
  readRuntimeFailure,
  readObservation,
  validateLedgerRanges,
} from './history-contract';
import type { HistoryEvent, HistoryPage, RunDetail, RunSummary } from './run-history';
import {
  readPublishedFiles,
  type RunFileAccess,
  type RunFileAction,
  type WorkspaceFilesCapability,
} from './file-workflows';

/** A viewer needs a selected run, not knowledge of its host's run menu. */
export interface RunHistoryReader {
  /** Explicit host capabilities, separate from status/history authorization. */
  files?: RunFileAccess;
  /** Sources may identify transient read failures without exposing their transport to the viewer. */
  retryDelay?: HistoryRetryDelay;
  forDefinition?(position: string): RunHistoryReader;
  detail(id: string, signal?: AbortSignal): Promise<RunDetail>;
  page(id: string, after?: string, signal?: AbortSignal): Promise<HistoryPage>;
  watch?(id: string, after: string, observer: HistoryObserver, signal?: AbortSignal): () => void;
}
export interface RunHistorySource extends RunHistoryReader {
  list(
    after?: string,
    signal?: AbortSignal
  ): Promise<{ runs: RunSummary[]; nextCursor: string | null }>;
}

/** Discovered host capabilities only; standalone readers never synthesize these routes. */
export function createHostFileAccess(
  api: ApiClient,
  capability: WorkspaceFilesCapability,
  open: (selection: RunFileAction) => void
): RunFileAccess {
  return {
    actions: (['inspect', 'download'] as const).filter((action) => capability[action] === true),
    open,
    attachments: capability.requestAttachments
      ? async (runId, requestId, signal) => {
          const response = await api<{ artifacts: unknown }>(
            `runs/${encodeURIComponent(runId)}/requests/${encodeURIComponent(requestId)}/files`,
            undefined,
            signal
          );
          return readPublishedFiles(response.artifacts);
        }
      : undefined,
  };
}

/** A definition and its projection must agree before any history is replayed. */
export function readRunDetail(
  value: unknown,
  requestedRunId: string,
  requestedPartId?: string
): RunDetail {
  if ((value as Partial<RunDetail> | null)?.version === 2)
    return readV5Detail(value, requestedRunId, requestedPartId);
  const detail = value as Partial<RunDetail> | null;
  if (detail?.version !== 1 || detail?.projectionVersion !== 1)
    throw new ApiError(
      200,
      'incompatible_history',
      'This run uses incompatible definition or history versions. Reload after updating Zeroshot.'
    );
  if (
    detail.runId !== requestedRunId &&
    !(
      detail.parts?.at(-1) === detail.currentPartId &&
      ((detail.parts?.[0] === detail.runId && detail.parts?.includes(requestedRunId)) ||
        (detail.requestedRunId === requestedRunId &&
          detail.historyRevision !== undefined &&
          typeof detail.runId === 'string' &&
          detail.runId.length > 0 &&
          typeof detail.currentPartId === 'string'))
    )
  )
    throw new ApiError(
      200,
      'run_identity_mismatch',
      'The server returned a different run. Reload to try again.'
    );
  if (requestedPartId && (detail.partId !== requestedPartId || !detail.partView))
    throw new ApiError(
      200,
      'run_identity_mismatch',
      'The server returned a different run part. Reload to try again.'
    );
  for (const name of [detail.profileName, detail.environmentName]) {
    if (
      name != null &&
      (typeof name !== 'string' ||
        !name.length ||
        new TextEncoder().encode(name).length > 128 ||
        /[\u0000-\u001f\u007f-\u009f]/.test(name))
    )
      throw new ApiError(200, 'invalid_history', 'The run has an invalid launch name.');
  }
  readObservation(detail.observation);
  validateLedgerRanges(detail.ledgerRanges, detail.historyRevision);
  if (detail.terminal?.status === 'failed')
    validateFailureContext(detail.terminal.context, detail.cursor);
  validateDefinitionRuntimeFailure(detail);
  if (detail.metadata?.artifacts !== undefined) readPublishedFiles(detail.metadata.artifacts);
  return detail as RunDetail;
}

function validateDefinitionRuntimeFailure(detail: Partial<RunDetail>) {
  const failure = readRuntimeFailure(detail.runtimeFailure, detail.history?.cursor);
  if (
    failure &&
    (detail.phase !== 'finished' ||
      detail.terminal?.status !== 'failed' ||
      detail.terminal.reason !== failure.reason ||
      detail.history?.complete !== false ||
      detail.cursor !== detail.history.cursor)
  )
    throw invalidRuntimeFailure();
}

export function createRunHistorySource(
  api: ApiClient,
  base: URL,
  fetcher: typeof fetch = fetch,
  partId?: string
): RunHistorySource {
  const path = (id: string, route = '', after?: string) => {
    const query = new URLSearchParams();
    if (after !== undefined) query.set('after', after);
    if (partId && !route) query.set('at', partId);
    return `runs/${encodeURIComponent(id)}${route}${query.size ? '?' + query : ''}`;
  };
  return {
    forDefinition: partId
      ? undefined
      : (position) => createRunHistorySource(api, base, fetcher, position),
    retryDelay: historyRetryDelay,
    list: (after, signal) =>
      api(`runs${after ? `?after=${encodeURIComponent(after)}` : ''}`, undefined, signal),
    detail: async (id, signal) => readV5Detail(await api(path(id), undefined, signal), id, partId),
    page: async (id, after, signal) => {
      const page = await api<HistoryPage>(path(id, '/history', after), undefined, signal);
      return readV5Page(page, id, after);
    },
    watch: (id, after, observer, signal) =>
      watchHistoryEvents(new URL(path(id, '/events', after), base), observer, signal, fetcher),
  };
}
type Example = { detail: RunDetail; definitions?: RunDetail[] } & (
  { events: HistoryEvent[] } | { pages: HistoryPage[] }
);
function exampleSummary(detail: RunDetail): RunSummary {
  const terminal: RunSummary['terminal'] =
    detail.terminal?.status === 'succeeded' ? { status: 'succeeded' } : detail.terminal;
  return {
    runId: detail.runId,
    currentPartId: detail.currentPartId,
    partCount: detail.parts?.length,
    title: detail.title,
    phase: detail.phase,
    suspension: detail.suspension,
    suspendRequested: detail.suspendRequested,
    workspaceRecovery: detail.workspaceRecovery,
    cursor: detail.cursor,
    terminal,
    runtimeFailure: detail.runtimeFailure,
    createdAt: detail.createdAt,
    historyAvailable: detail.historyAvailable,
    observation: detail.observation,
    source: detail.source,
    example: true,
  };
}
export function createExampleRunHistory(
  mount: URL,
  fetcher: typeof fetch = fetch
): RunHistorySource {
  let examplesPromise: Promise<Example[]> | undefined;
  async function examples(): Promise<Example[]> {
    if (!examplesPromise)
      examplesPromise = fetcher(new URL('./history-examples.json', mount), {
        cache: 'no-store',
      })
        .then(async (response) => {
          if (!response.ok) throw new Error('Examples could not be loaded.');
          return parseLosslessJson(await response.text()) as Example[];
        })
        .catch((error) => {
          examplesPromise = undefined;
          throw error;
        });
    return examplesPromise;
  }
  async function selected(id: string) {
    const example = (await examples()).find(
      ({ detail }) => detail.runId === id || (detail.version === 1 && detail.parts?.includes(id))
    );
    if (!example) throw new Error('Example not found.');
    return example;
  }
  const reader: RunHistorySource = {
    async list() {
      return {
        runs: (await examples()).map(({ detail }) => exampleSummary(detail)),
        nextCursor: null,
      };
    },
    forDefinition(position) {
      return {
        ...reader,
        async detail(id) {
          const example = await selected(id);
          const detail = example.definitions?.find(
            (detail) => detail.definitionPosition === position
          );
          if (!detail) throw new Error('Unknown example definition.');
          return { ...readV5Detail(detail, id, position), example: true };
        },
      };
    },
    async detail(id) {
      const example = await selected(id);
      return { ...readRunDetail(example.detail, id), example: true };
    },
    async page(id, after) {
      const example = await selected(id);
      after ??= example.detail.history.initialCursor;
      if (example.detail.version === 2 && 'events' in example) {
        const initial = example.detail.history.initialCursor;
        let start =
          after === initial ? 0 : example.events.findIndex((event) => event.cursor === after) + 1;
        if (after !== initial && start === 0) {
          start = example.events.findIndex((event) => event.definitionPosition === after);
          if (start < 0) throw new Error('Unknown example cursor.');
        }
        const events = example.events.slice(start, start + 256);
        const complete = start + events.length >= example.events.length;
        return readV5Page(
          {
            runId: id,
            version: 2,
            projectionVersion: 2,
            historyRevision: example.detail.historyRevision,
            definitionPosition: events[0]?.definitionPosition ?? example.detail.definitionPosition,
            headDefinitionPosition: example.detail.definitionPosition,
            afterCursor: after,
            events,
            nextCursor: complete ? example.detail.cursor : events.at(-1)!.cursor,
            headCursor: example.detail.cursor,
            complete,
            finished: !!example.detail.terminal,
            observation: example.detail.observation,
          },
          id,
          after
        );
      }
      if ('pages' in example) {
        const position = runPosition(after) ?? { part: id, cursor: after };
        const page = example.pages.find((page) => page.partId === position.part);
        const from = cursorSequence(position.cursor);
        if (!page || from > cursorSequence(page.partHeadCursor!))
          throw new Error('Unknown example cursor.');
        if (position.cursor === page.partAfterCursor) return page;
        const later = (cursor: string) => cursorSequence(cursor) > from;
        return {
          ...page,
          partAfterCursor: position.cursor,
          events: page.events.filter((record) => later(record.cursor)),
          imports: page.imports?.filter((record) => later(record.cursor)),
          omittedCursors: page.omittedCursors?.filter(later),
        };
      }
      const start =
        after === 'v2:0' ? 0 : example.events.findIndex((event) => event.cursor === after) + 1;
      if (after !== 'v2:0' && start === 0) throw new Error('Unknown example cursor.');
      const events = example.events.slice(start, start + 256);
      return {
        events,
        nextCursor: events.at(-1)?.cursor ?? after,
        headCursor: example.detail.history.cursor,
        complete: start + events.length >= example.events.length,
      };
    },
  };
  return reader;
}

function isRecordedAt(value: unknown): boolean {
  return typeof value === 'number' && Number.isSafeInteger(value) && value > 0;
}
/** The event without its informational time, so a resent copy matches whether or not it has one. */
function withoutRecordedAt({ recordedAt: _recordedAt, ...event }: HistoryEvent): string {
  return JSON.stringify(event);
}
/** Merge a contiguous replay prefix, accepting identical retransmitted events only. */
export function appendHistory(
  previous: readonly HistoryEvent[],
  page: HistoryPage,
  expected?: string
): HistoryEvent[] {
  if (page.version === 2) return appendV5History(previous, page, expected);
  readPageRuntimeFailure(page);
  if (page.partAfterCursor) return appendGroupedHistory(previous, page, expected);
  const seen = new Map<string, HistoryEvent>();
  let sequence = 0n;
  let latestRecordedAt = 0;
  for (const event of previous) {
    if (cursorSequence(event.cursor) !== sequence + 1n) throw historyPageError();
    seen.set(event.cursor, event);
    sequence++;
    latestRecordedAt = event.recordedAt ?? latestRecordedAt;
  }
  const next = [...previous];
  let pageSequence = -1n;
  for (const event of page.events) {
    if (event.recordedAt !== undefined && !isRecordedAt(event.recordedAt)) throw historyPageError();
    if (event.event.kind === 'terminal' && event.event.result?.status === 'failed')
      validateFailureContext(event.event.result.context, event.cursor);
    const current = cursorSequence(event.cursor);
    if (current < pageSequence) throw historyPageError();
    pageSequence = current;
    const existing = seen.get(event.cursor);
    if (existing) {
      if (withoutRecordedAt(existing) !== withoutRecordedAt(event)) throw historyPageError();
      continue;
    }
    if (current !== sequence + 1n) throw historyPageError();
    // Recorded times never decrease; an unknown time between known ones is allowed.
    if (event.recordedAt !== undefined) {
      if (event.recordedAt < latestRecordedAt) throw historyPageError();
      latestRecordedAt = event.recordedAt;
    }
    seen.set(event.cursor, event);
    next.push(event);
    sequence = current;
  }
  const tail = cursorSequence(page.nextCursor);
  const head = cursorSequence(page.headCursor);
  if (
    tail !== sequence ||
    (pageSequence >= 0n && pageSequence !== tail) ||
    head < tail ||
    page.complete !== (head === tail)
  ) {
    throw historyPageError();
  }
  return next;
}

function historyPageError(): Error {
  return new Error('History contains a gap or inconsistent cursor. Reload to try again.');
}
