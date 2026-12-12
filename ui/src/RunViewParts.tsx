import { useContext, useEffect, useMemo, useState, type ReactNode } from 'react';
import { ChevronRight } from 'lucide-react';
import type { ControlVisit } from './control-history';
import type { Document } from './domain';
import { PersonRequestView } from './PersonRequestView';
import { PublishedFiles } from './PublishedFiles';
import type { PublishedFiles as Files } from './file-workflows';
import { RecordedValue } from './RecordedValue';
import { RECORDED_PAGE_SIZE } from './recorded-value';
import { Transcript, TranscriptSearch } from './Transcript';
import { attemptMatches, logMatches, transcriptSummary, valueMatches } from './transcript-model';
import {
  executionDecision,
  humanize,
  stateLabel,
  type Invocation,
  type RunHandoff,
  type RunTerminal,
  type RunSummary,
  type RunDetail,
} from './run-history';
import { projectOutcome, type PendingHandoff } from './run-story';
import { firstProse, Prose } from './Prose';
import './run-story.css';

/** What the Steps view needs about the run itself, beyond its executions. */
export type RunContext = Pick<RunDetail, 'profileName' | 'environmentName'> & {
  document: Document;
  runId: string;
  input: unknown;
  invocations: readonly Invocation[];
  handoffs: readonly RunHandoff[];
  /** Structural visits, whose identities record loop rounds. */
  controls: readonly ControlVisit[];
  systemLogs: Invocation['logs'];
  /** The ledger's first and latest recorded times at this position, when it kept times. */
  clock: { first?: number; at?: number };
  terminal?: RunTerminal;
  artifacts?: Files;
  /** A failure the run reported that the loaded history does not reach yet. */
  currentFailure?: Extract<RunTerminal, { status: 'failed' }>;
  /** Unrecorded steps may still run at this position: live, or replaying before the end. */
  open: boolean;
  /** The view follows the latest event, so new output streams into open transcripts. */
  following: boolean;
  pendingHandoff?: PendingHandoff;
  /** The question is unresolved at this position. */
  waiting: boolean;
  answerable: boolean;
  now?: number;
  suspension?: RunSummary['suspension'];
  /** The run that took over this one, once the replay reaches the end of this run's history. */
  successor?: string;
};

/** The canvas toolbar for the Steps view. Details open in place there, so it has no inspector. */
export function RunViewToolbar({ toolbarStart }: { toolbarStart: ReactNode }) {
  return (
    <div className="canvas-toolbar">
      <div className="canvas-start">{toolbarStart}</div>
    </div>
  );
}

/** Where the run stands at the replay position, then what history recorded so far. */
export function RunOutcomeBar({ run }: { run: RunContext }) {
  const {
    document,
    invocations,
    terminal,
    open,
    clock,
    successor,
    controls,
    suspension,
    now,
    pendingHandoff,
  } = run;
  const outcome = useMemo(
    () =>
      projectOutcome(document, invocations, terminal, open, clock, successor, controls, {
        suspension,
        now,
        pendingHandoff,
      }),
    [
      document,
      invocations,
      terminal,
      open,
      clock,
      successor,
      controls,
      suspension,
      now,
      pendingHandoff,
    ]
  );
  // Only the run's state is announced, and only while following it live: replay and its
  // running counts would otherwise re-announce on every step.
  return (
    <div className={`run-outcome state-${outcome.state}`}>
      <span className="run-outcome-text" aria-live={run.following ? 'polite' : 'off'}>
        {outcome.text}
      </span>
      {outcome.facts.length > 0 && (
        <span className="run-outcome-facts">{outcome.facts.join(' · ')}</span>
      )}
    </div>
  );
}

/** Recorded launch text only: rendering never resolves a saved resource. */
export function RunLaunchNames({
  run,
}: {
  run: Pick<RunDetail, 'profileName' | 'environmentName'>;
}) {
  if (!run.profileName && !run.environmentName) return null;
  return (
    <dl className="run-facts">
      {run.profileName && (
        <>
          <dt>Profile</dt>
          <dd>{run.profileName}</dd>
        </>
      )}
      {run.environmentName && (
        <>
          <dt>Environment</dt>
          <dd>{run.environmentName}</dd>
        </>
      )}
    </dl>
  );
}

/** What the run was given and what its runtime said outside any step, opened at the list's top. */
export function RunStartDetail({ run }: { run: RunContext }) {
  if (!hasValue(run.input) && !run.systemLogs.length && !run.profileName && !run.environmentName)
    return null;
  return (
    <div className="step-detail">
      <RunLaunchNames run={run} />
      {hasValue(run.input) && (
        <DetailSection title="Input" hint={fieldNames(run.input)}>
          <Facts value={run.input} />
        </DetailSection>
      )}
      {run.systemLogs.length > 0 && (
        <DetailSection title="Run log" count={lines(run.systemLogs.length)}>
          <Transcript title="Run log" logs={run.systemLogs} follow={run.following} titled={false} />
        </DetailSection>
      )}
    </div>
  );
}

/** What the run returned, opened at the list's end. */
export function RunResultDetail({ output, artifacts }: { output: unknown; artifacts?: Files }) {
  return (
    <div className="step-detail">
      <DetailSection title="Result" hint={fieldNames(output)}>
        <Facts value={output} />
      </DetailSection>
      <PublishedFiles files={artifacts} />
    </div>
  );
}

export { firstProse };

/**
 * One step's record, opened under it, answer first: what it decided, its own explanation (Notes)
 * and what it returned (Result), then what it was given (Input, or a person's question) and what
 * it printed while working (Transcript), which stay folded once the step has returned. Each section is a title on the paper over
 * framed rows, as on Platform's item pages; its state and decision are already on its line.
 */
export function StepDetail({
  invocation,
  attempts,
  selectAttempt,
  run,
  showInGraph,
}: {
  invocation: Invocation;
  attempts: readonly Invocation[];
  selectAttempt: (id: string) => void;
  run: RunContext;
  showInGraph: () => void;
}) {
  const outcome = invocation.outcome;
  const failure = outcome?.status === 'error' ? outcome : undefined;
  const said = new Set(invocation.logs.map((log) => log.text.trim()));
  const notes = hasValue(outcome?.diagnostic) && !repeats(outcome!.diagnostic, said);
  // Once a step has returned, its result leads and what led to it stays folded until asked for.
  const settled = hasValue(outcome?.output) || notes;
  // A search of the run opens the transcript it matches in, on the matches.
  const query = useContext(TranscriptSearch);
  const found = logMatches(invocation.logs, query) > 0;
  const matchesIn = (value: unknown) => {
    const count = valueMatches(value, query);
    return count ? `${count} ${count === 1 ? 'match' : 'matches'}` : undefined;
  };
  return (
    <div className="step-detail">
      {attempts.length > 1 && (
        <label className="step-attempt">
          Attempt
          <select
            aria-label="Attempt"
            value={invocation.id}
            onChange={(event) => selectAttempt(event.target.value)}
          >
            {attempts.map((attempt) => {
              // While the run is searched, each attempt says how often the words occur in it.
              const count = query.trim() ? attemptMatches(attempt, query) : 0;
              return (
                <option key={attempt.id} value={attempt.id}>
                  {attempt.attempt} · {executionDecision(attempt) ?? stateLabel(attempt.state)}
                  {count > 0 && ` · ${count} ${count === 1 ? 'match' : 'matches'}`}
                </option>
              );
            })}
          </select>
        </label>
      )}
      {/* What the step said comes first: it is what a reader opens the step for. Its decision is
          already on its line. */}
      {notes && (
        <DetailSection
          title="Notes"
          hint={fieldNames(outcome!.diagnostic)}
          count={matchesIn(outcome!.diagnostic)}
        >
          <Facts value={outcome!.diagnostic} />
        </DetailSection>
      )}
      {/* One decision is already on the step's line; several are named here beside their values. */}
      {!invocation.request && Object.keys(outcome?.signals ?? {}).length > 1 && (
        <DetailSection title="Signals" hint={fieldNames(outcome!.signals)}>
          <Facts value={outcome!.signals} />
        </DetailSection>
      )}
      {!invocation.request && hasValue(outcome?.output) && (
        <DetailSection
          title="Result"
          hint={fieldNames(outcome!.output)}
          count={matchesIn(outcome!.output)}
        >
          <Facts value={outcome!.output} />
        </DetailSection>
      )}
      {/* The failure's code is already the step's decision; only a further reason is new. */}
      {failure?.reason && failure.reason !== 'declared_failure' && (
        <p className="step-failure">{humanize(failure.reason)}</p>
      )}
      {invocation.reason && <p className="step-note">Stopped: {humanize(invocation.reason)}</p>}
      {invocation.request ? (
        <PersonRequestView
          request={invocation.request}
          runId={run.runId}
          context={{ ...run, waiting: run.waiting && invocation.state === 'suspended' }}
        />
      ) : (
        hasValue(invocation.input) && (
          <DetailSection
            title="Input"
            hint={fieldNames(invocation.input)}
            count={matchesIn(invocation.input)}
            open={!settled || !!matchesIn(invocation.input)}
          >
            <Facts value={invocation.input} />
          </DetailSection>
        )
      )}
      {invocation.logs.length > 0 ? (
        <DetailSection
          title="Transcript"
          count={transcriptSummary(invocation.logs)}
          open={!settled || found}
        >
          <Transcript logs={invocation.logs} follow={run.following} titled={false} />
        </DetailSection>
      ) : null}
      {invocation.usage && Object.keys(invocation.usage).length > 0 && (
        <DetailSection title="Usage" hint={tokenTotal(invocation.usage)} open={false}>
          <Facts value={tokenFacts(invocation.usage)} />
          {('cacheReadInputTokens' in invocation.usage ||
            'cacheCreationInputTokens' in invocation.usage) && (
            <p className="step-note">
              Cached input is prompt text the provider reused from an earlier request (read) or
              stored for later ones (written). It is reported beside the run total, not in it.
            </p>
          )}
        </DetailSection>
      )}
      {!!outcome?.artifacts?.length && (
        <DetailSection title="Artifacts" count={lines(outcome.artifacts.length, 'artifact')}>
          <RecordedValue value={outcome.artifacts} />
        </DetailSection>
      )}
      <button className="step-link" onClick={showInGraph}>
        Show in graph
      </button>
    </div>
  );
}

/** Every string a diagnostic holds already appears in what the step printed. */
function repeats(value: unknown, said: ReadonlySet<string>): boolean {
  if (typeof value === 'string') return said.has(value.trim());
  if (value && typeof value === 'object')
    return Object.values(value).every((field) => repeats(field, said));
  return false;
}

/**
 * A titled section on the paper. Every section starts open and folds the same way; folded, its
 * title is followed by a muted hint of what is inside, like Platform's "Technical details".
 */
function DetailSection({
  title,
  hint,
  count,
  open = true,
  children,
}: {
  title: string;
  /** Folded sections keep their hint visible, so the reader knows what opening them shows. */
  open?: boolean;
  /** What is inside, shown only while the section is folded. */
  hint?: string;
  /** How much is inside, shown always. */
  count?: string;
  children: ReactNode;
}) {
  // The reader's own opening or closing holds until the run is searched for something else.
  const query = useContext(TranscriptSearch);
  const [chosen, setChosen] = useState<boolean>();
  useEffect(() => setChosen(undefined), [query]);
  const shown = chosen ?? open;
  return (
    <details
      className="step-section"
      open={shown}
      onToggle={(event) => {
        if (event.currentTarget.open !== shown) setChosen(event.currentTarget.open);
      }}
    >
      <summary>
        <ChevronRight size={14} aria-hidden="true" />
        {title}
        {count && <small>{count}</small>}
        {hint && <small className="step-section-hint">{hint}</small>}
      </summary>
      <div className="step-section-body">{children}</div>
    </details>
  );
}

const compactCount = new Intl.NumberFormat(undefined, {
  notation: 'compact',
  maximumFractionDigits: 1,
});
const exactCount = new Intl.NumberFormat();

/** Provider-reported token counters, named as people read them, each exact. */
function tokenFacts(usage: Record<string, number>) {
  const names: Record<string, string> = {
    inputTokens: 'Input',
    outputTokens: 'Output',
    cacheReadInputTokens: 'Cached input read',
    cacheCreationInputTokens: 'Cached input written',
  };
  const { inputTokens, outputTokens } = usage;
  return Object.fromEntries([
    // The run's own total counts these two; cached input is reported beside it, not in it.
    ...(typeof inputTokens === 'number' && typeof outputTokens === 'number'
      ? [
          [
            'Counted in the run total',
            `${exactCount.format(inputTokens + outputTokens)} (input and output)`,
          ],
        ]
      : []),
    ...Object.entries(usage).map(([key, count]) => [names[key] ?? key, exactCount.format(count)]),
  ]);
}

function tokenTotal(usage: Record<string, number>) {
  const { inputTokens, outputTokens } = usage;
  return typeof inputTokens === 'number' && typeof outputTokens === 'number'
    ? `${compactCount.format(inputTokens + outputTokens)} tokens`
    : undefined;
}

export const fieldNames = (value: unknown) =>
  value && typeof value === 'object' && !Array.isArray(value)
    ? Object.keys(value).map(sentence).join(', ')
    : undefined;
const lines = (count: number, unit = 'line') => `${count} ${unit}${count === 1 ? '' : 's'}`;

/** Long text keeps the recorded value's paging rather than rendering every character at once. */
const INLINE_TEXT = 600;

/** Values that read as identifiers (no spaces, short) are code; prose stays in the UI face. */
const identifier = (value: string) => value.length <= 80 && !/\s/.test(value);

/** A flat record as framed rows: a name column beside each value (Platform's framed rows). */
function Facts({ value }: { value: unknown }) {
  // A record that is one piece of prose is read as prose, without a frame or a name column.
  const sole = soleProse(value);
  if (sole) return <Prose text={sole} />;
  // A record too large for one page goes to the recorded-value view, which pages its fields.
  if (
    !value ||
    typeof value !== 'object' ||
    Array.isArray(value) ||
    Object.keys(value).length > RECORDED_PAGE_SIZE
  )
    return (
      <div className="step-frame">
        <div className="step-row step-row-wide">
          <RecordedValue value={value} />
        </div>
      </div>
    );
  return (
    <dl className="step-frame">
      {Object.entries(value).map(([key, field]) => (
        <div className="step-row" key={key}>
          <dt>{sentence(key)}</dt>
          <dd>
            {typeof field === 'string' && field.length <= INLINE_TEXT ? (
              !field ? (
                <span className="step-empty">Empty</span>
              ) : identifier(field) ? (
                <code title={field}>{field}</code>
              ) : (
                <Prose text={field} />
              )
            ) : typeof field === 'number' || typeof field === 'boolean' ? (
              <code>{String(field)}</code>
            ) : field === null ? (
              <span className="step-empty">None</span>
            ) : (
              <RecordedValue value={field} />
            )}
          </dd>
        </div>
      ))}
    </dl>
  );
}

function soleProse(value: unknown): string | undefined {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return undefined;
  const fields = Object.values(value);
  const [only] = fields;
  return fields.length === 1 &&
    typeof only === 'string' &&
    only.length <= INLINE_TEXT * 20 &&
    /\s/.test(only.trim())
    ? only
    : undefined;
}

/** Rows opened by the reader, plus whichever execution is selected from elsewhere. */
export function useOpenSteps(execution: string) {
  const [open, setOpen] = useState<Set<string>>(new Set());
  useEffect(() => {
    if (execution) setOpen((previous) => new Set(previous).add(execution));
  }, [execution]);
  const toggle = (id: string) =>
    setOpen((previous) => {
      const next = new Set(previous);
      if (!next.delete(id)) next.add(id);
      return next;
    });
  const reveal = (id: string) => setOpen((previous) => new Set(previous).add(id));
  return { isOpen: (id: string) => open.has(id), toggle, reveal };
}

/** Field names in sentence case (ui/DESIGN.md): "headRevision" reads "Head revision". */
function sentence(key: string) {
  const words = humanize(key);
  return words.charAt(0) + words.slice(1).toLowerCase();
}

export function hasValue(value: unknown) {
  if (value == null) return false;
  if (typeof value === 'object') return Object.keys(value).length > 0;
  return value !== '';
}
