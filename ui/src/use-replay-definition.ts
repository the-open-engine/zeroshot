import { useEffect, useMemo, useRef, useState } from 'react';
import type { RunDetail } from './run-history';
import type { RunHistoryReader } from './run-history-source';
import { readHistoryWhenReady } from './history-readiness';

/** A resume can override the runtime for later parts. Keep a small per-view cache for scrubbing. */
export function useReplayDefinition(
  run: RunDetail | undefined,
  part: string | undefined,
  source: RunHistoryReader
) {
  const root = run?.runId;
  const historical =
    source.forDefinition &&
    !run?.partView &&
    part !== (run?.definitionPosition ?? run?.currentPartId)
      ? part
      : undefined;
  const cache = useMemo(() => new Map<string, RunDetail>(), [source, root, run?.historyRevision]);
  const [, setRevision] = useState(0);
  const [failure, setFailure] = useState<{ part: string; message: string }>();
  const [retryKey, setRetry] = useState(0);
  useEffect(() => {
    if (!historical || !root || !source.forDefinition || cache.has(historical)) return;
    if (run?.phase === 'pending' && run.partId === historical) {
      cache.set(historical, run);
      return;
    }
    const controller = new AbortController();
    const exact = source.forDefinition(historical);
    setFailure(undefined);
    void readHistoryWhenReady(
      () => exact.detail(root, controller.signal),
      controller.signal,
      exact.retryDelay,
      () => {}
    )
      .then((detail) => {
        if (controller.signal.aborted) return;
        cache.set(historical, detail);
        if (cache.size > 6) cache.delete(cache.keys().next().value!);
        setRevision((value) => value + 1);
      })
      .catch((cause) => {
        if (!controller.signal.aborted)
          setFailure({
            part: historical,
            message: cause instanceof Error ? cause.message : String(cause),
          });
      });
    return () => controller.abort();
  }, [historical, root, source, cache, retryKey, run?.partId, run?.phase]);
  // While another part's definition loads, the last one stays shown. A resume can replace the
  // runtime but never the graph, so the views keep their place instead of closing to "Loading run".
  const shown = useRef<{ key: string; detail: RunDetail }>(undefined);
  const key = `${root}:${run?.historyRevision}`;
  const loaded = recordedDefinition(run, part, historical, cache);
  if (loaded) shown.current = { key, detail: loaded };
  const failed = failure !== undefined && failure.part === historical;
  const selected =
    loaded ?? (!failed && shown.current?.key === key ? shown.current.detail : undefined);
  const document = useMemo(
    () => selected && { name: selected.runId, graph: selected.graph, runtime: selected.runtime },
    [selected]
  );
  return {
    document,
    artifacts: selected?.metadata?.artifacts,
    error: failure?.part === historical ? failure?.message : undefined,
    loading: Boolean(run && !loaded),
    retry: () => setRetry((n) => n + 1),
  };
}

function recordedDefinition(
  run: RunDetail | undefined,
  part: string | undefined,
  historical: string | undefined,
  cache: Map<string, RunDetail>
) {
  if (historical)
    return (
      cache.get(historical) ??
      (historical === (run?.definitionPosition ?? run?.partId) ? run : undefined)
    );
  if (!run?.partView && run?.partId && part === run.currentPartId && part !== run.partId) return;
  return run;
}
