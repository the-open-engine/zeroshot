import type { GraphNode } from './domain';
import type { FailureContext, FailureDiagnostic } from './failure-context';
import { outcomeTone } from './outcome-tone';
import { humanize } from './run-history';
import { Prose, readRecordedResult } from './Prose';

/** Failure evidence is recorded by the runtime, never inferred from transcript ordering. */
export function RunFailureDetails({
  context,
  root,
  openLog,
  hasLog,
}: {
  context: FailureContext;
  /** The run's graph: it says which results it was waiting for, whatever they are called. */
  root?: GraphNode;
  openLog: (cursor: string) => void;
  hasLog: (cursor: string) => boolean;
}) {
  const recorded = context.recorded ?? [];
  /** A result the graph was waiting for is not why the run stopped. */
  const passed = (entry: FailureDiagnostic) =>
    !!root &&
    !!entry.execution &&
    outcomeTone(root, entry.execution.node, readRecordedResult(entry.message).signals) === 'met';
  const log = (entry: FailureDiagnostic) =>
    entry.cursor &&
    (hasLog(entry.runCursor ?? entry.cursor) ? (
      <button className="text-button" onClick={() => openLog(entry.runCursor ?? entry.cursor!)}>
        View log · {entry.cursor}
      </button>
    ) : (
      <span className="history-muted">Log not loaded · {entry.cursor}</span>
    ));
  const diagnostic = (entry: FailureDiagnostic, key: string) => {
    const { message, decisions } = readRecordedResult(entry.message);
    const accepted = passed(entry);
    const error = errorOutput(message);
    const name = entry.execution && (
      <strong>
        {humanize(entry.execution.node)}
        {entry.execution.mapIndices?.map((index) => `[${index}]`).join('')}
        {decisions.length > 0 && (
          <span className="failure-decision">{decisions.map(humanize).join(', ')}</span>
        )}
      </strong>
    );
    // Such a result stays one line until asked for.
    if (accepted && name)
      return (
        <details className="failure-diagnostic passed" key={key}>
          <summary>{name}</summary>
          <Prose text={message} />
          {log(entry)}
        </details>
      );
    return (
      <div className="failure-diagnostic" key={key}>
        {name}
        {error ? (
          <>
            <p className="failure-error">{error}</p>
            <details className="failure-record">
              <summary>Full record</summary>
              <Prose text={message} />
            </details>
          </>
        ) : (
          <Prose text={message} />
        )}
        {log(entry)}
      </div>
    );
  };
  const reviews = [...(context.verifiers ?? [])].sort(
    (first, second) => Number(passed(first)) - Number(passed(second))
  );
  return (
    <section className="run-failure-details" aria-label="Failure details">
      {context.exhaustedLoops?.map((loop, index) => (
        <p className="failure-limit" key={`loop-${index}`}>
          Loop{' '}
          <strong>
            {humanize(loop.node)}
            {loop.mapIndices?.map((item) => `[${item}]`).join('')}
          </strong>{' '}
          reached its limit of {loop.completedIterations} rounds.
        </p>
      ))}
      {context.primary && (
        <>
          <h3>Failure</h3>
          {diagnostic(context.primary, 'primary')}
        </>
      )}
      {recorded.length > 0 && (
        <>
          <h3>Recorded failures</h3>
          {recorded.map((entry, index) => diagnostic(entry, `recorded-${index}`))}
        </>
      )}
      {(context.verifiers?.length ?? 0) > 0 && (
        <>
          <h3>Last results</h3>
          {reviews.map((entry, index) => diagnostic(entry, `verifier-${index}`))}
        </>
      )}
      {context.incomplete && (
        <p className="history-muted">Additional failure details may be missing. See the run log.</p>
      )}
    </section>
  );
}

/**
 * What a failed command printed as its error, when the record carries it under a `stderr` label
 * (`stderr:` locally, `stderr (truncated=false):` from a hosted run). It ends where `stdout` begins.
 */
function errorOutput(message: string): string | undefined {
  const labels = [...message.matchAll(/\nstderr[^\n:]*:/g)];
  const last = labels.at(-1);
  if (!last) return undefined;
  const rest = message.slice(last.index + last[0].length);
  return rest.split(/\nstdout[^\n:]*:/)[0].trim() || undefined;
}
