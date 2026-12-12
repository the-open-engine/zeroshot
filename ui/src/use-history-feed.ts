import { useEffect, useRef, useState, type Dispatch, type SetStateAction } from 'react';
import { appendControlHistory, type ControlRecord } from './control-history';
import { groupedControlPage } from './grouped-history';
import { canFollowHistory, observationEnded, readHistoryRevision } from './history-contract';
import { readHistoryWhenReady } from './history-readiness';
import { HISTORY_PENDING_RETRY_MS } from './history-response';
import {
  finishRunHistory,
  type RunDetail,
  type HistoryPage,
  type HistoryEvent,
} from './run-history';
import { appendHistory, type RunHistoryReader } from './run-history-source';
import { restoredHistoryPosition, type RunViewState } from './run-view-state';

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

function needsDetail(page: HistoryPage, head?: string, cursor?: string) {
  if (page.version === 2)
    return page.headDefinitionPosition !== head || (page.complete && page.headCursor !== cursor);
  if (!page.partAfterCursor || page.partId !== page.currentPartId) return false;
  return (
    head !== page.currentPartId || (page.complete && page.finished && cursor !== page.headCursor)
  );
}

/** A part a rewind discarded is no longer in `parts`; the host binds its bookmark to the run. */
function matchesRun(run: RunDetail, id?: string) {
  return id === run.runId || (!!id && (id === run.requestedRunId || run.parts?.includes(id)));
}

function requireProgress(page: HistoryPage, after: string) {
  if (
    !page.complete &&
    ((page.version !== 2 && !page.partAfterCursor && !page.events.length) ||
      page.nextCursor === after)
  )
    throw new Error('History stopped advancing. Reload to try again.');
}

function pageRecordCount(page: HistoryPage) {
  return page.events.length + (page.imports?.length ?? 0) + (page.omittedCursors?.length ?? 0);
}

function hasHistoryBatchRoom(count: number, bytes: number) {
  return count < 5000 && bytes < 8 * 1024 * 1024;
}

function samePart(detail: RunDetail, page: HistoryPage) {
  return (
    detail.partView &&
    detail.runId === page.runId &&
    detail.partId === page.partId &&
    detail.currentPartId === page.currentPartId
  );
}

/** A queued handoff can expose retained parts before its own definition is readable. */
async function retainedStart(source: RunHistoryReader, id: string, signal: AbortSignal) {
  if (!source.forDefinition) return;
  const page = await source.page(id, undefined, signal);
  if (page.version === 2) {
    if (page.definitionPosition === page.headDefinitionPosition) return;
    const definition = await source.forDefinition(page.definitionPosition!).detail(id, signal);
    return {
      detail: {
        ...definition,
        phase: 'pending' as const,
        terminal: null,
        suspension: undefined,
        observation: page.observation,
        cursor: page.headCursor,
        history: { ...definition.history, cursor: page.headCursor, complete: false },
      },
      page,
    };
  }
  const { partId, currentPartId } = page;
  const first =
    page.historyRevision === undefined
      ? { partId: page.runId, afterCursor: 'v2:0' }
      : page.ledgerRanges?.[0];
  if (
    !partId ||
    !first ||
    partId !== first.partId ||
    !currentPartId ||
    partId === currentPartId ||
    page.partAfterCursor !== first.afterCursor
  )
    return;
  const part = await source.forDefinition(partId).detail(id, signal);
  if (!samePart(part, page)) return;
  const detail: RunDetail = {
    ...part,
    createdAt: undefined,
    partView: false,
    phase: 'pending',
    historyRevision: page.historyRevision,
    ledgerRanges: page.ledgerRanges,
    terminal: null,
    runtimeFailure: undefined,
    suspension: undefined,
    suspendRequested: false,
    workspaceRecovery: undefined,
    metadata: undefined,
    observation: page.observation,
    cursor: page.headCursor,
    history: {
      ...part.history,
      initialCursor: `${partId}@${first.afterCursor}`,
      cursor: page.headCursor,
      complete: false,
    },
  };
  return { detail, page };
}

async function readHistoryStart(
  source: RunHistoryReader,
  id: string,
  signal: AbortSignal,
  allowRetained: boolean,
  pending: () => void,
  minimumRevision: () => number | undefined
): Promise<{ detail: RunDetail; page?: HistoryPage }> {
  const stale = new Error('History definition has not reached the observed revision.');
  return readHistoryWhenReady(
    async () => {
      let start: { detail: RunDetail; page?: HistoryPage };
      try {
        start = { detail: await source.detail(id, signal) };
      } catch (error) {
        if (!allowRetained || source.retryDelay?.(error) === undefined) throw error;
        const retained = await retainedStart(source, id, signal);
        if (!retained) throw error;
        start = retained;
      }
      const required = minimumRevision();
      const incoming = readHistoryRevision(start.detail.historyRevision);
      if (required !== undefined && (incoming === undefined || incoming < required)) throw stale;
      return start;
    },
    signal,
    (error) =>
      error === stale
        ? (source.retryDelay?.(error) ?? HISTORY_PENDING_RETRY_MS)
        : source.retryDelay?.(error),
    pending
  );
}

function applyObservation(
  previous: RunDetail | undefined,
  root: string,
  page: HistoryPage,
  definitionChanged: boolean
) {
  if (!previous || previous.runId !== root) return previous;
  let next = { ...previous, observation: page.observation ?? previous.observation };
  if (page.version === 2) {
    if (definitionChanged)
      next = {
        ...next,
        phase: 'running',
        terminal: null,
        suspension: undefined,
        runtimeFailure: undefined,
        suspendRequested: false,
        workspaceRecovery: undefined,
      };
    for (const { event, definitionPosition } of page.events) {
      if (definitionPosition !== page.headDefinitionPosition) continue;
      if (event.kind === 'suspended')
        next = {
          ...next,
          phase: 'suspended',
          suspension: event.suspension,
          suspendRequested: false,
        };
      else if (event.kind === 'suspend_requested') next = { ...next, suspendRequested: true };
    }
    return next;
  }
  if (!page.partAfterCursor || page.partId !== page.currentPartId) return next;
  if (next.currentPartId !== page.currentPartId || next.phase === 'pending') {
    next = {
      ...next,
      currentPartId: page.currentPartId,
      parts: next.parts?.includes(page.partId!)
        ? next.parts
        : [...(next.parts ?? []), page.partId!],
      phase: 'running',
      suspension: undefined,
      terminal: null,
      runtimeFailure: undefined,
      suspendRequested: false,
      workspaceRecovery: undefined,
    };
  }
  for (const { event } of page.events) {
    if (event.kind === 'suspended')
      next = { ...next, phase: 'suspended', suspension: event.suspension, suspendRequested: false };
    else if (event.kind === 'suspend_requested') next = { ...next, suspendRequested: true };
  }
  return next;
}

/** Head configuration and cumulative counters can change when a new part opens or closes.
 * Lifecycle state still comes from the pages delivered to the active subscription. */
function useHeadMetadata(
  source: RunHistoryReader,
  setRun: Dispatch<SetStateAction<RunDetail | undefined>>,
  setError: (message: string) => void,
  acceptRevision: (value: number | undefined, id: string) => boolean
) {
  const detailHead = useRef<string | undefined>(undefined);
  const detailCursor = useRef<string | undefined>(undefined);
  function remember(detail: RunDetail) {
    detailHead.current = detail.definitionPosition ?? detail.partId ?? detail.currentPartId;
    detailCursor.current = detail.cursor;
  }
  function refresh(root: string, page: HistoryPage, controller: AbortController | undefined) {
    if (
      controller &&
      (page.headDefinitionPosition ?? page.currentPartId) &&
      needsDetail(page, detailHead.current, detailCursor.current)
    ) {
      const head = page.headDefinitionPosition ?? page.currentPartId;
      const cursor = page.headCursor;
      detailHead.current = head;
      detailCursor.current = cursor;
      void readHistoryWhenReady(
        () => source.detail(root, controller.signal),
        controller.signal,
        source.retryDelay
      )
        .then((detail) => {
          if (
            controller.signal.aborted ||
            acceptRevision(detail.historyRevision, root) ||
            detailHead.current !== head ||
            detailCursor.current !== cursor ||
            (detail.definitionPosition ?? detail.currentPartId) !== head
          )
            return;
          // The definition and cumulative usage are current at the host. The subscription owns
          // lifecycle state until it has actually delivered the terminal page.
          setRun((previous) =>
            previous?.runId === root
              ? {
                  ...previous,
                  createdAt: detail.createdAt,
                  partId: detail.partId,
                  parts: detail.parts,
                  definitionId: detail.definitionId,
                  definitionPosition: detail.definitionPosition,
                  initialInput: detail.initialInput,
                  graph: detail.graph,
                  runtime: detail.runtime,
                  metadata: detail.metadata,
                  environment: detail.environment,
                  workspaceRecovery: detail.workspaceRecovery,
                }
              : previous
          );
        })
        .catch((cause) => {
          if (!controller.signal.aborted) setError(message(cause));
        });
    }
  }
  return { remember, refresh };
}

function useHistoryRecords(setRun: Dispatch<SetStateAction<RunDetail | undefined>>) {
  const [events, setEvents] = useState<HistoryEvent[]>([]);
  const retained = useRef<HistoryEvent[]>([]);
  const [control, setControl] = useState<ControlRecord[]>([]);
  const [controlError, setControlError] = useState('');
  const retainedControl = useRef<ControlRecord[]>([]);
  function retainEvents(next: HistoryEvent[]) {
    retained.current = next;
    setEvents(next);
    if (!next.at(-1)?.partId && next.some(({ event }) => event.kind === 'suspend_requested'))
      setRun((previous) =>
        previous && previous.version !== 2 ? { ...previous, suspendRequested: true } : previous
      );
  }
  function retainControl(next: ControlRecord[]) {
    retainedControl.current = next;
    setControl(next);
  }
  function acceptControl(page: HistoryPage) {
    try {
      retainControl(
        appendControlHistory(
          retainedControl.current,
          page.partAfterCursor ? groupedControlPage(page) : page,
          retained.current
        )
      );
      if (page.controlError)
        setControlError(
          page.controlError === 'control_projection_limit'
            ? 'Control history reached its replay limit. Worker history remains available.'
            : 'Control history could not be reconstructed. Worker history remains available.'
        );
    } catch (error) {
      setControlError(message(error));
    }
  }
  return {
    events,
    retained,
    control,
    controlError,
    setControlError,
    retainEvents,
    retainControl,
    acceptControl,
  };
}

function useHistoryCursor() {
  const [cursorIndex, setCursorIndex] = useState(-1);
  const [following, setFollowing] = useState(false);
  const followLatest = useRef(false);
  const cursorIntent = useRef(0);
  const restoreCursor = useRef<string | undefined>(undefined);
  const [restorePending, setRestorePending] = useState(false);
  function restorePosition(collected: HistoryEvent[], complete: boolean) {
    const position = restoredHistoryPosition(
      followLatest.current ? undefined : restoreCursor.current,
      collected,
      complete
    );
    if (position === undefined) setRestorePending(true);
    else {
      setCursorIndex(position);
      restoreCursor.current = undefined;
      setRestorePending(false);
    }
  }
  function follow(value: boolean, restoring = false) {
    if (!restoring) {
      restoreCursor.current = undefined;
      setRestorePending(false);
    }
    cursorIntent.current++;
    followLatest.current = value;
    setFollowing(value);
  }
  return {
    cursorIndex,
    setCursorIndex,
    following,
    followLatest,
    cursorIntent,
    restoreCursor,
    restorePending,
    restorePosition,
    follow,
  };
}

function restoredRevisionChanged(
  reset: boolean,
  previous: number | undefined,
  incoming: number | undefined
) {
  return reset && incoming !== undefined && previous !== incoming;
}

/** A finished archive or bounded stream does not end the selected logical run's recovery. */
function useHistoryRevision(
  source: RunHistoryReader,
  run: RunDetail | undefined,
  accept: (revision: number | undefined, id: string) => void
) {
  const id = run && !run.example && !run.partView && run.historyRevision ? run.runId : undefined;
  const acceptLatest = useRef(accept);
  acceptLatest.current = accept;
  useEffect(() => {
    if (!id) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout>;
    async function poll() {
      try {
        let value: number | undefined;
        try {
          value = (await source.detail(id!, controller.signal)).historyRevision;
        } catch (cause) {
          if (source.retryDelay?.(cause) === undefined) throw cause;
          value = (await source.page(id!, undefined, controller.signal)).historyRevision;
        }
        if (!controller.signal.aborted) acceptLatest.current(value, id!);
      } catch {
        // Auxiliary reads retry without interrupting the feed or changing its own errors.
      } finally {
        if (!controller.signal.aborted) timer = setTimeout(poll, 4000);
      }
    }
    timer = setTimeout(poll, 4000);
    return () => {
      controller.abort();
      clearTimeout(timer);
    };
  }, [id, source]);
}

type HistoryFeedCallbacks = {
  restore?: Partial<RunViewState>;
  onLoad: () => void;
  onReset: (invalidated?: boolean) => void;
  onOpen: (detail: RunDetail, invalidated?: boolean) => void;
  onMissing: () => void;
};
export function useHistoryFeed(
  runId: string | undefined,
  source: RunHistoryReader,
  callbacks: HistoryFeedCallbacks,
  listedPartId?: string,
  listedHistoryRevision?: number
) {
  const [run, setRun] = useState<RunDetail>();
  const [loadedHead, setLoadedHead] = useState(false);
  const {
    events,
    retained,
    control,
    controlError,
    setControlError,
    retainEvents,
    retainControl,
    acceptControl,
  } = useHistoryRecords(setRun);
  const {
    cursorIndex,
    setCursorIndex,
    following,
    followLatest,
    cursorIntent,
    restoreCursor,
    restorePending,
    restorePosition,
    follow,
  } = useHistoryCursor();
  const [connection, setConnection] = useState<
    'idle' | 'connecting' | 'connected' | 'reconnecting' | 'limited' | 'error'
  >('idle');
  const [loading, setLoading] = useState(false),
    [historyPending, setHistoryPending] = useState(false),
    [error, setError] = useState('');
  const loadGeneration = useRef(0),
    loadAbort = useRef<AbortController | undefined>(undefined);
  const liveAbort = useRef<AbortController | undefined>(undefined);
  const pageCursor = useRef('v2:0');
  const observedDefinition = useRef<string | undefined>(undefined);
  const metadata = useHeadMetadata(source, setRun, setError, (value, id) =>
    acceptRevision(value, id, source)
  );
  const revision = useRef<number | undefined>(undefined);
  const isLiveRun = !!run && canFollowHistory(run);
  useHistoryRevision(source, run, (value, id) => acceptRevision(value, id, source));
  async function loadHistory(
    id: string,
    dataSource: RunHistoryReader,
    reset: boolean,
    invalidated = false
  ) {
    const generation = ++loadGeneration.current;
    loadAbort.current?.abort();
    liveAbort.current?.abort();
    const controller = new AbortController();
    loadAbort.current = controller;
    setLoading(true);
    setHistoryPending(false);
    callbacks.onLoad();
    setError('');
    setConnection('idle');
    if (reset) {
      setRun(undefined);
      retainEvents([]);
      retainControl([]);
      setControlError('');
      setCursorIndex(-1);
      follow(false);
      restoreCursor.current = invalidated ? undefined : callbacks.restore?.cursor;
      setLoadedHead(false);
      callbacks.onReset(invalidated);
      pageCursor.current = 'v2:0';
    }
    try {
      const pending = () => {
        if (!controller.signal.aborted && generation === loadGeneration.current)
          setHistoryPending(true);
      };
      const { detail, page: first } = await readHistoryStart(
        dataSource,
        id,
        controller.signal,
        reset,
        pending,
        () => revision.current
      );
      let initialPage = first;
      if (controller.signal.aborted || generation !== loadGeneration.current) return;
      setHistoryPending(false);
      const incomingRevision = readHistoryRevision(detail.historyRevision);
      if (acceptRevision(incomingRevision, id, dataSource)) return;
      if (restoredRevisionChanged(reset, callbacks.restore?.historyRevision, incomingRevision)) {
        invalidated = true;
        restoreCursor.current = undefined;
        callbacks.onReset(true);
      }
      setRun(detail);
      observedDefinition.current = detail.definitionPosition;
      metadata.remember(detail);
      if (reset) {
        pageCursor.current = detail.history.initialCursor;
        callbacks.onOpen(detail, invalidated);
        follow(
          (invalidated ? true : (callbacks.restore?.following ?? true)) &&
            !!dataSource.watch &&
            canFollowHistory(detail),
          true
        );
      }
      // A saved position owns its seek; later pages must not replace an already restored cursor.
      const initialIntent = restoreCursor.current ? undefined : cursorIntent.current;
      let collected = retained.current;
      let count = 0,
        bytes = 0,
        complete = false;
      while (!complete && hasHistoryBatchRoom(count, bytes)) {
        const page =
          initialPage ??
          (await readHistoryWhenReady(
            () => dataSource.page(id, pageCursor.current, controller.signal),
            controller.signal,
            dataSource.retryDelay,
            pending
          ));
        initialPage = undefined;
        if (controller.signal.aborted || generation !== loadGeneration.current) return;
        if (acceptRevision(page.historyRevision, id, dataSource)) return;
        setHistoryPending(false);
        requireProgress(page, pageCursor.current);
        collected = appendHistory(collected, page, pageCursor.current);
        acceptControl(page);
        count += pageRecordCount(page);
        bytes += JSON.stringify(page).length;
        pageCursor.current = page.nextCursor;
        complete = page.complete;
        retainEvents(collected);
        setLoadedHead(complete);
        if (
          (reset && cursorIntent.current === initialIntent) ||
          followLatest.current ||
          restoreCursor.current
        )
          restorePosition(collected, complete);
        acceptObservation(id, page, collected);
      }
    } catch (error) {
      if (!controller.signal.aborted && generation === loadGeneration.current) {
        setHistoryPending(false);
        setError(message(error));
      }
    } finally {
      if (!controller.signal.aborted && generation === loadGeneration.current) setLoading(false);
    }
  }
  useEffect(() => {
    revision.current = undefined;
    if (runId) void loadHistory(runId, source, true);
    else {
      loadAbort.current?.abort();
      liveAbort.current?.abort();
      setRun(undefined);
      retainEvents([]);
      retainControl([]);
      setControlError('');
      callbacks.onMissing();
      setLoading(false);
      setHistoryPending(false);
      setError('');
    }
    return () => {
      loadAbort.current?.abort();
      liveAbort.current?.abort();
    };
  }, [runId, source]);
  function acceptRevision(value: number | undefined, id: string, dataSource: RunHistoryReader) {
    const incoming = readHistoryRevision(value);
    if (incoming === undefined) return revision.current !== undefined;
    if (revision.current === undefined) {
      revision.current = incoming;
      return false;
    }
    if (incoming < revision.current) return true;
    if (incoming === revision.current) return false;
    revision.current = incoming;
    void loadHistory(id, dataSource, true, true);
    return true;
  }
  useEffect(() => {
    if (!runId) return;
    if (listedHistoryRevision !== undefined && acceptRevision(listedHistoryRevision, runId, source))
      return;
    if (
      listedPartId &&
      run?.phase === 'finished' &&
      !run.partView &&
      run.parts &&
      !run.parts.includes(listedPartId) &&
      !loading &&
      !error
    ) {
      void loadHistory(runId, source, false);
    }
  }, [listedHistoryRevision, listedPartId, runId, source, run?.currentPartId, run?.phase]);
  function acceptObservation(id: string, page: HistoryPage, collected: HistoryEvent[]) {
    const root = page.runId ?? id;
    const changed =
      page.version === 2 && page.headDefinitionPosition !== observedDefinition.current;
    if (page.version === 2) observedDefinition.current = page.headDefinitionPosition;
    metadata.refresh(root, page, loadAbort.current);
    setRun((previous) => {
      const next = applyObservation(previous, root, page, changed);
      return next?.runId === root && page.complete && page.finished
        ? finishRunHistory(next, collected, page)
        : next;
    });
  }
  useEffect(() => {
    if (
      !source.watch ||
      !isLiveRun ||
      !run ||
      !matchesRun(run, runId) ||
      loading ||
      !loadedHead ||
      error ||
      connection === 'limited'
    )
      return;
    const controller = new AbortController();
    liveAbort.current = controller;
    const id = run.runId;
    let count = 0,
      bytes = 0;
    const dispose = source.watch(
      id,
      pageCursor.current,
      {
        page(page) {
          if (controller.signal.aborted || acceptRevision(page.historyRevision, id, source)) return;
          const collected = appendHistory(retained.current, page, pageCursor.current);
          acceptControl(page);
          const added = collected.length - retained.current.length;
          pageCursor.current = page.nextCursor;
          if (added) {
            count += added;
            bytes += JSON.stringify(page).length;
            retainEvents(collected);
            if (followLatest.current) setCursorIndex(collected.length - 1);
          }
          acceptObservation(id, page, collected);
          if (page.complete && observationEnded(page.observation, page.finished === true)) {
            setConnection('idle');
          } else if (!hasHistoryBatchRoom(count, bytes)) {
            controller.abort();
            setConnection('limited');
          }
        },
        revision(value) {
          if (!controller.signal.aborted) acceptRevision(value, id, source);
        },
        status(status) {
          if (!controller.signal.aborted) setConnection(status);
        },
        error(error) {
          if (!controller.signal.aborted) {
            setError(message(error));
            setConnection('error');
          }
        },
      },
      controller.signal
    );
    return () => {
      controller.abort();
      dispose();
    };
  }, [source, isLiveRun, run?.runId, runId, loading, loadedHead, error, connection === 'limited']);
  return {
    run,
    events,
    loadedHead,
    control,
    controlError,
    cursorIndex,
    setCursorIndex,
    following,
    connection,
    loading,
    historyPending,
    error,
    retained,
    restoreCursor,
    restorePending,
    isLiveRun,
    follow,
    loadHistory,
  };
}
