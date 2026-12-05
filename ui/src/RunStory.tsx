import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
  type RefObject,
} from 'react';
import { createPortal } from 'react-dom';
import { ChevronRight, UserRound, X } from 'lucide-react';
import type { FailureContext } from './failure-context';
import { pathTo } from './domain';
import { humanize, stateLabel } from './run-history';
import { formatDuration, projectStory, type StoryEntry, type StoryStep } from './run-story';
import { formatMoment, requestStatus } from './PersonRequestView';
import {
  firstProse,
  hasValue,
  RunResultDetail,
  RunOutcomeBar,
  RunStartDetail,
  RunViewToolbar,
  StepDetail,
  useOpenSteps,
  type RunContext,
} from './RunViewParts';

type Target = { node: string; invocation?: string };

/**
 * Steps: the run in the order its work started, from what it was given to what it returned. Each
 * step reads as one line (a status dot, its name and decision, then what it said), and opens in
 * place for the rest of its record; so do the run's own start and end.
 */
export function RunStory({
  run,
  execution,
  select,
  showInGraph,
  toolbarStart,
  failureDetails,
  revealStart,
  revealStep,
}: {
  run: RunContext;
  execution: string;
  select: (target: Target) => void;
  showInGraph: (target: Target) => void;
  toolbarStart: ReactNode;
  /** The runtime's recorded evidence for a failure, with its log links. */
  failureDetails: (context: FailureContext) => ReactNode;
  /** Changes when the run's log is asked for from elsewhere, which opens the run's start. */
  revealStart?: number;
  /** An execution shown from elsewhere (the timeline's Show node): opened in place, in view. */
  revealStep?: { invocation: string; tick: number };
}) {
  const entries = useMemo(
    () => projectStory(run.document, run.invocations, run.handoffs, run.clock.at, run.controls),
    [run.document, run.invocations, run.handoffs, run.clock.at, run.controls]
  );
  const rowForAttempt = useMemo(
    () =>
      new Map(
        entries.flatMap((entry) =>
          entry.kind === 'work'
            ? entry.steps.flatMap((step) =>
                step.attempts.map((attempt) => [attempt.id, step.invocation] as const)
              )
            : []
        )
      ),
    [entries]
  );
  const sections = useMemo(() => frameSections(entries), [entries]);
  const inPlace = useOpenSteps(rowForAttempt.get(execution) ?? '');
  // With room beside the list, one record at a time opens there and the list keeps its place.
  const layoutRef = useRef<HTMLDivElement>(null);
  const wide = useWide(layoutRef);
  const [paneElement, setPaneElement] = useState<HTMLElement | null>(null);
  const pane = wide ? paneElement : null;
  const [focused, setFocused] = useState<string>();
  const shownExecution = rowForAttempt.get(execution);
  useEffect(() => {
    if (shownExecution) setFocused(shownExecution);
  }, [shownExecution]);
  const steps = {
    isOpen: (id: string) => (wide ? focused === id : inPlace.isOpen(id)),
    toggle: (id: string) =>
      wide ? setFocused((previous) => (previous === id ? undefined : id)) : inPlace.toggle(id),
    reveal: (id: string) => {
      inPlace.reveal(id);
      setFocused(id);
    },
  };
  const closePane = () => setFocused(undefined);
  // A long run reads as one line per round. The latest round stays open, and so does any round
  // with a step that is open, still working or failed; the reader's own choice wins over both.
  const [chosen, setChosen] = useState<ReadonlyMap<string, boolean>>(new Map());
  const lastRound = sections.reduce((last, section, index) => (section.round ? index : last), -1);
  const firstRound = sections.findIndex((section) => section.round);
  const columns = useMemo(() => roundColumns(sections), [sections]);
  const isFolded = (section: Section, index: number) =>
    !!section.round &&
    (chosen.get(section.id) ??
      (index !== lastRound &&
        !section.work.some((entry) =>
          entry.steps.some(
            (step) =>
              steps.isOpen(step.invocation) ||
              step.state === 'running' ||
              step.state === 'failed' ||
              (step.state === 'suspended' && !run.terminal)
          )
        )));
  const { terminal, currentFailure } = run;
  const failure = terminal?.status === 'failed' ? terminal : currentFailure;
  const startRef = useRef<HTMLLIElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const preparing = !run.invocations.length && run.systemLogs.length > 0;
  // Before any step runs, the run's log is all there is to read; a failure opens its evidence.
  useEffect(() => {
    if (preparing) steps.reveal(START);
  }, [preparing]);
  const failed = failure !== undefined;
  useEffect(() => {
    if (failed) steps.reveal(END);
  }, [failed]);
  useEffect(() => {
    if (!revealStart) return;
    steps.reveal(START);
    startRef.current?.scrollIntoView?.({ block: 'nearest' });
  }, [revealStart]);
  useEffect(() => {
    if (!revealStep) return;
    const row = rowForAttempt.get(revealStep.invocation);
    if (!row) return;
    steps.reveal(row);
    // Asking for a step outranks an earlier fold of its round, or the step would open unseen.
    setChosen((previous) => unfoldRound(previous, sections, row));
    return scrollToRow(listRef, row);
  }, [revealStep?.tick]);
  const start = (
    <li className="story-entry" ref={startRef}>
      <RunBoundary
        name="Started"
        meta={run.clock.first === undefined ? undefined : formatMoment(run.clock.first)}
        line={firstProse(run.input)}
        open={steps.isOpen(START)}
        toggle={() => steps.toggle(START)}
        pane={pane}
        closePane={closePane}
        detail={
          (hasValue(run.input) ||
            run.systemLogs.length > 0 ||
            !!run.profileName ||
            !!run.environmentName) && <RunStartDetail run={run} />
        }
      />
    </li>
  );
  const end = (terminal || currentFailure) && (
    <li className="story-entry run-end">
      {failure ? (
        <RunBoundary
          state="failed"
          name="Failed"
          line={humanize(failure.reason)}
          open={steps.isOpen(END)}
          toggle={() => steps.toggle(END)}
          pane={pane}
          closePane={closePane}
          detail={
            (failure !== terminal || failure.context) && (
              <div className="step-detail">
                {failure !== terminal ? (
                  // Reported by the run, but past what the loaded history can replay.
                  <section aria-label="Current run status">
                    <p className="step-note">
                      The run failed. This status is separate from the available recorded playback.
                    </p>
                    {failure.context && failureDetails(failure.context)}
                  </section>
                ) : (
                  failureDetails(failure.context!)
                )}
              </div>
            )
          }
        />
      ) : (
        terminal?.status === 'succeeded' && (
          <RunBoundary
            state="succeeded"
            name="Completed"
            line={firstProse(terminal.output)}
            open={steps.isOpen(END)}
            toggle={() => steps.toggle(END)}
            pane={pane}
            closePane={closePane}
            detail={
              (hasValue(terminal.output) || Object.keys(run.artifacts ?? {}).length > 0) && (
                <RunResultDetail output={terminal.output} artifacts={run.artifacts} />
              )
            }
          />
        )
      )}
    </li>
  );
  return (
    <section className="canvas-region run-steps-view" aria-label="Run steps">
      <RunViewToolbar toolbarStart={toolbarStart} />
      <div className={`run-steps-layout ${wide ? 'wide' : ''}`} ref={layoutRef}>
        <div className="run-steps-scroll">
          <div className="run-steps-page">
            <RunOutcomeBar run={run} />
            <div className="story" ref={listRef}>
              {sections.map((section, index) => (
                <section key={section.id} className="story-section">
                  {section.round && index === firstRound && columns && (
                    // One loop: its rounds read as a table, a column per step, named once here.
                    <div className="story-round-head" style={roundGrid(columns)} aria-hidden="true">
                      <span />
                      <span>{section.round.loop}</span>
                      {columns.map((column) => (
                        <span key={column.node}>{column.label}</span>
                      ))}
                      <span />
                    </div>
                  )}
                  {section.round && (
                    <h3 className="story-round">
                      <button
                        style={columns ? roundGrid(columns) : undefined}
                        className={columns ? 'story-round-row' : undefined}
                        aria-expanded={!isFolded(section, index)}
                        onClick={() =>
                          setChosen((previous) =>
                            new Map(previous).set(section.id, !isFolded(section, index))
                          )
                        }
                      >
                        <ChevronRight
                          className="story-round-chevron"
                          size={14}
                          aria-hidden="true"
                        />
                        <span className="story-round-number">Round {section.round.round}</span>
                        {columns ? (
                          columns.map((column) => (
                            <RoundCell
                              key={column.node}
                              steps={section.work
                                .flatMap((entry) => entry.steps)
                                .filter((step) => step.node === column.node)}
                              run={run}
                            />
                          ))
                        ) : (
                          <>
                            <span className="story-round-loop">{section.round.loop}</span>
                            {isFolded(section, index) && (
                              <span className="story-round-summary">
                                {roundSummary(section, run)}
                              </span>
                            )}
                          </>
                        )}
                        <span className="story-time">
                          {roundDuration(section) !== undefined &&
                            formatDuration(roundDuration(section)!)}
                        </span>
                      </button>
                    </h3>
                  )}
                  <ol className="story-frame" hidden={isFolded(section, index)}>
                    {index === 0 && start}
                    {section.work.map((entry) => (
                      <li key={entry.id} className="story-entry">
                        {entry.group && <p className="story-group">{entry.group}</p>}
                        {entry.steps.map((step) => (
                          <StoryLine
                            key={step.invocation}
                            step={step}
                            execution={execution}
                            select={(invocation) => select({ node: step.node, invocation })}
                            run={run}
                            open={steps.isOpen(step.invocation)}
                            toggle={() => {
                              steps.toggle(step.invocation);
                            }}
                            pane={pane}
                            closePane={closePane}
                            showInGraph={(invocation) =>
                              showInGraph({ node: step.node, invocation })
                            }
                          />
                        ))}
                      </li>
                    ))}
                    {index === sections.length - 1 && end}
                  </ol>
                </section>
              ))}
            </div>
            {!run.invocations.length && (
              <p className="run-steps-empty">No steps recorded at this point in the run.</p>
            )}
          </div>
        </div>
        {wide && (
          <aside className="run-step-pane" aria-label="Step record" ref={setPaneElement}>
            {!focused && <p className="run-steps-empty">Choose a step to read its record.</p>}
          </aside>
        )}
      </div>
    </section>
  );
}

/** The run's own start and end take keys no execution can have. */
const START = 'run:start';
const END = 'run:end';

/**
 * The run's own start or end on the rail, read and opened like a step: what it was given at the
 * top, what it returned or why it failed at the bottom. With nothing more to show, it does not open.
 */
function RunBoundary({
  state,
  name,
  meta,
  line,
  open,
  toggle,
  detail,
  pane,
  closePane,
}: {
  state?: 'succeeded' | 'failed';
  name: string;
  meta?: string;
  line?: string;
  open: boolean;
  toggle: () => void;
  detail: ReactNode;
  pane?: HTMLElement | null;
  closePane: () => void;
}) {
  const title = (
    <span className="story-title">
      <span className="story-name">{name}</span>
      {meta && <span className="story-meta">{meta}</span>}
      {detail && <ChevronRight className="story-chevron" size={14} aria-hidden="true" />}
    </span>
  );
  const text = !(open && detail && !pane) && line && (
    <span className="story-text" title={line}>
      {line}
    </span>
  );
  return (
    <div
      className={`story-step run-boundary state-${state ?? 'start'} ${open && detail ? 'open' : ''} ${pane ? 'in-pane' : ''}`}
    >
      <span className="story-dot" aria-hidden="true" />
      {detail ? (
        <button className="story-step-head" aria-expanded={open} onClick={toggle}>
          {title}
          {text}
        </button>
      ) : (
        <div className="story-step-head">
          {title}
          {text}
        </div>
      )}
      {open &&
        detail &&
        (pane
          ? createPortal(
              <PaneRecord name={name} meta={line} state={state} close={closePane}>
                {detail}
              </PaneRecord>,
              pane
            )
          : detail)}
    </div>
  );
}

/**
 * A round or a handoff titles a section; the steps after it share one frame. A round that resumes
 * right after a handoff shares its section. The first section holds the run's start, so a list
 * that opens with a round gets one without a title before it.
 */
function frameSections(entries: readonly StoryEntry[]): Section[] {
  const sections: Section[] = [{ id: 'start', work: [] }];
  for (const entry of entries) {
    const last = sections.at(-1)!;
    if (entry.kind === 'work') last.work.push(entry);
    else if (entry.kind === 'continued') sections.push({ id: entry.id, handoff: entry, work: [] });
    else if (last.handoff && !last.round && !last.work.length) last.round = entry;
    else sections.push({ id: entry.id, round: entry, work: [] });
  }
  return sections;
}

type RoundColumn = { node: string; label: string };
const MAX_ROUND_COLUMNS = 5;

/**
 * The steps a single loop's rounds ran, in the order they first appear. Several loops, or more
 * steps than fit side by side, read as one line of words per round instead.
 */
function roundColumns(sections: readonly Section[]): RoundColumn[] | undefined {
  const rounds = sections.filter((section) => section.round);
  if (rounds.length < 2 || new Set(rounds.map((section) => section.round!.loop)).size > 1)
    return undefined;
  const columns = new Map<string, string>();
  for (const section of rounds)
    for (const entry of section.work)
      for (const step of entry.steps) columns.set(step.node, step.label);
  return columns.size > 0 && columns.size <= MAX_ROUND_COLUMNS
    ? [...columns].map(([node, label]) => ({ node, label }))
    : undefined;
}

const roundGrid = (columns: readonly RoundColumn[]) =>
  ({ '--round-columns': columns.length }) as CSSProperties;

/**
 * One step's place in a round: a dot and a word (ui/DESIGN.md). A verifier's verdict is the one
 * decision the graph itself defines as passed or not, so only it takes green or rust; any other
 * decision stays ink, and a step without one shows how long it worked.
 */
function RoundCell({ steps, run }: { steps: StoryStep[]; run: RunContext }) {
  const step = steps.at(-1);
  if (!step) return <span className="story-round-cell empty" />;
  const { state, decision } = storyStepStatus(step, run);
  const verdict =
    pathTo(run.document.graph.root, step.node).at(-1)?.kind === 'verifier'
      ? step.attempts.at(-1)?.outcome?.signals?.verdict
      : undefined;
  const tone =
    verdict === 'accepted' ? 'passed' : verdict === 'rejected' ? 'rejected' : `state-${state}`;
  const word =
    decision ??
    (state === 'succeeded'
      ? step.durationMs === undefined
        ? 'Done'
        : formatDuration(step.durationMs)
      : stateLabel(state));
  return (
    <span className={`story-round-cell ${tone} ${decision ? '' : 'quiet'}`}>
      <span className="story-round-dot" aria-hidden="true" />
      {word}
      {steps.length > 1 && <small>×{steps.length}</small>}
    </span>
  );
}

/** A folded round in one line: each step and what it decided, in the order they started. */
function roundSummary(section: Section, run: RunContext) {
  return section.work
    .flatMap((entry) => entry.steps)
    .map((step) => {
      const { decision } = storyStepStatus(step, run);
      return decision ? `${step.label} ${decision.toLowerCase()}` : step.label;
    })
    .join(' · ');
}

/** Steps that ran side by side share their time, so a group counts its longest member. */
function roundDuration(section: Section) {
  const times = section.work.map((entry) =>
    Math.max(-1, ...entry.steps.map((step) => step.durationMs ?? -1))
  );
  return times.length && times.every((time) => time >= 0)
    ? times.reduce((total, time) => total + time, 0)
    : undefined;
}

type Entry<Kind extends StoryEntry['kind']> = Extract<StoryEntry, { kind: Kind }>;
/** The reader's fold choices, without the one for the round that holds a step. */
function unfoldRound(chosen: ReadonlyMap<string, boolean>, sections: Section[], row: string) {
  const round = sections.find((section) =>
    section.work.some((entry) => entry.steps.some((step) => step.invocation === row))
  );
  if (!round || !chosen.has(round.id)) return chosen;
  const next = new Map(chosen);
  next.delete(round.id);
  return next;
}

/** Scrolls to a step's row once the next frame has drawn it, so a round that opens has the row. */
function scrollToRow(list: RefObject<HTMLElement | null>, row: string) {
  const frame = requestAnimationFrame(() => {
    const rows = list.current?.querySelectorAll<HTMLElement>('[data-invocation]') ?? [];
    [...rows]
      .find((element) => element.dataset.invocation === row)
      ?.scrollIntoView?.({ block: 'start' });
  });
  return () => cancelAnimationFrame(frame);
}

type Section = {
  id: string;
  handoff?: Entry<'continued'>;
  round?: Entry<'round'>;
  work: Entry<'work'>[];
};

/** Row state and decision use the same selected terminal, handoff and deadline context. */
function storyStepStatus(step: StoryStep, run: RunContext) {
  // Deferred work has no synthetic completion when the run stops; only the selected terminal
  // closes it. Before that cursor it still waits, just as the graph's projection shows.
  const stopped = !!run.terminal && step.state === 'suspended';
  const state = stopped ? 'skipped' : step.state;
  // At the end of its history, a question this run handed to its successor no longer waits here.
  const handedOff =
    step.state === 'suspended' &&
    !!step.request &&
    !step.request.resolution &&
    (!!run.successor || !!run.pendingHandoff);
  const deadlinePassed =
    step.request &&
    !step.request.resolution &&
    run.waiting &&
    run.now !== undefined &&
    run.now >= step.request.expiresAt;
  const decision = stopped
    ? 'Stopped'
    : handedOff
      ? 'Handed off'
      : step.request && !step.request.resolution && !run.waiting
        ? 'Closed without an answer'
        : deadlinePassed
          ? 'Deadline passed'
          : step.decision;
  return { state, decision };
}

function StoryLine({
  step,
  execution,
  select,
  run,
  open,
  toggle,
  showInGraph,
  pane,
  closePane,
}: {
  step: StoryStep;
  execution: string;
  select: (invocation: string) => void;
  run: RunContext;
  open: boolean;
  toggle: () => void;
  showInGraph: (invocation: string) => void;
  pane?: HTMLElement | null;
  closePane: () => void;
}) {
  const retried = step.attempts.length > 1;
  const invocation =
    step.attempts.find((attempt) => attempt.id === execution) ?? step.attempts.at(-1)!;
  const { state, decision } = storyStepStatus(step, run);
  const shown = open && !pane;
  // A reviewer that rejected finished its own work, but its dot says what it found.
  const rejected =
    pathTo(run.document.graph.root, step.node).at(-1)?.kind === 'verifier' &&
    step.attempts.at(-1)?.outcome?.signals?.verdict === 'rejected';
  const detail = open && (
    <StepDetail
      key={invocation.id}
      invocation={invocation}
      attempts={step.attempts}
      selectAttempt={select}
      run={run}
      showInGraph={() => showInGraph(invocation.id)}
    />
  );
  return (
    <div
      className={`story-step state-${state} ${retried ? 'retried' : ''} ${open ? 'open' : ''} ${pane ? 'in-pane' : ''} ${rejected ? 'verdict-rejected' : ''}`}
      data-invocation={step.invocation}
    >
      <span className="story-dot" aria-hidden="true" />
      <button
        className="story-step-head"
        aria-expanded={open}
        onClick={() => {
          if (!open) select(invocation.id);
          toggle();
        }}
      >
        <span className="story-title">
          {step.request && <UserRound size={14} aria-label="Asked a person" />}
          <span className="story-name">{step.label}</span>
          {decision && <span className="story-decision">{decision}</span>}
          {step.item && <span className="story-meta">{step.item}</span>}
          {retried && <span className="story-meta">{step.attempts.length} attempts</span>}
          {state === 'running' && <span className="story-meta">In progress</span>}
          <ChevronRight className="story-chevron" size={14} aria-hidden="true" />
          {step.durationMs !== undefined && (
            <span className="story-time" title="Recorded duration at this position">
              {formatDuration(step.durationMs)}
            </span>
          )}
        </span>
        {/* A request's question, or the step's latest output; open steps show both in full. */}
        {!shown && step.request && (
          <>
            <span className="story-text">“{step.request.text}”</span>
            <span className="story-meta">{requestStatus(step.request, run)}</span>
          </>
        )}
        {!shown && !step.request && step.line && (
          <span className="story-text" title={step.line}>
            {step.line}
          </span>
        )}
      </button>
      {detail &&
        (pane
          ? createPortal(
              <PaneRecord
                name={step.label}
                decision={decision}
                meta={step.durationMs === undefined ? undefined : formatDuration(step.durationMs)}
                state={rejected ? 'failed' : state}
                close={closePane}
              >
                {detail}
              </PaneRecord>,
              pane
            )
          : detail)}
    </div>
  );
}

/** The record open beside the list: which step it is, then everything it recorded. */
function PaneRecord({
  name,
  decision,
  meta,
  state,
  close,
  children,
}: {
  name: string;
  decision?: string;
  meta?: string;
  state?: string;
  close: () => void;
  children: ReactNode;
}) {
  return (
    <>
      <header className={`pane-head state-${state ?? 'start'}`}>
        <span className="story-dot" aria-hidden="true" />
        <h3>
          {name}
          {decision && <span className="story-decision">{decision}</span>}
        </h3>
        {meta && <span className="pane-meta">{meta}</span>}
        <button className="icon-button" title="Close" aria-label="Close record" onClick={close}>
          <X size={15} />
        </button>
      </header>
      {children}
    </>
  );
}

const PANE_FROM = 1240;

/** Whether the view is wide enough to read a record beside the list. */
function useWide(ref: RefObject<HTMLElement | null>) {
  const [wide, setWide] = useState(false);
  useEffect(() => {
    const element = ref.current;
    if (!element || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(([entry]) => setWide(entry.contentRect.width >= PANE_FROM));
    observer.observe(element);
    return () => observer.disconnect();
  }, [ref]);
  return wide;
}
