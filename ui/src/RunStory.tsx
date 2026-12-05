import {
  type CSSProperties,
  type ReactNode,
  type RefObject,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import { createPortal } from 'react-dom';
import { ChevronRight, Search, UserRound, X } from 'lucide-react';
import type { FailureContext } from './failure-context';
import { outcomeTone } from './outcome-tone';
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
import { Marked, TranscriptSearch } from './Transcript';
import { plainLine } from './Prose';
import { useSearchMarks } from './search-marks';
import { attemptMatches, logMatches, valueMatches } from './transcript-model';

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
  // One search for the whole run: every row says how often the words occur in its record, which
  // is what it was given, what it printed and what it returned.
  const [search, setSearch] = useState('');
  const { hits, matchingAttempt } = useRunMatches(entries, run, search);
  const searching = search.trim().length > 0;
  const inPlace = useOpenSteps(rowForAttempt.get(execution) ?? '');
  // With room beside the list, one record at a time opens there and the list keeps its place.
  const layoutRef = useRef<HTMLDivElement>(null);
  const wide = useWide(layoutRef);
  useSearchMarks(layoutRef, search);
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
  // A new search opens every round it matches in, also one the reader folded before.
  useEffect(() => setChosen((previous) => (previous.size ? new Map() : previous)), [search]);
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
              (hits.get(step.invocation) ?? 0) > 0 ||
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
        meta={
          [
            run.clock.first === undefined ? undefined : formatMoment(run.clock.first),
            ...otherInputs(run.input),
          ]
            .filter(Boolean)
            .join(' · ') || undefined
        }
        line={plainFirst(run.input)}
        matches={searching ? hits.get(START) : undefined}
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
    <RunEnd
      run={run}
      failureDetails={failureDetails}
      matches={searching ? hits.get(END) : undefined}
      open={steps.isOpen(END)}
      toggle={() => steps.toggle(END)}
      pane={pane}
      closePane={closePane}
    />
  );
  return (
    <TranscriptSearch.Provider value={search}>
      <section className="canvas-region run-steps-view" aria-label="Run steps">
        <RunViewToolbar toolbarStart={toolbarStart} />
        <div className={`run-steps-layout ${wide ? 'wide' : ''}`} ref={layoutRef}>
          <div className="run-steps-scroll">
            <div className="run-steps-page">
              <RunOutcomeBar run={run} />
              {run.invocations.length > 0 && (
                <RunSearch value={search} onChange={setSearch} hits={hits} />
              )}
              <div
                className={`story ${searching ? 'searching' : ''} ${sections.some((section) => section.round?.item) ? 'with-items' : ''}`}
                ref={listRef}
              >
                {sections.map((section, index) => (
                  <section key={section.id} className="story-section">
                    {section.round && index === firstRound && columns && (
                      // One loop: its rounds read as a table, a column per step, named once here.
                      <div
                        className="story-round-head"
                        style={roundGrid(columns)}
                        aria-hidden="true"
                      >
                        <span />
                        <span>{section.round.loop}</span>
                        {columns.map((column) => (
                          <span key={column.node}>{column.label}</span>
                        ))}
                        <span />
                      </div>
                    )}
                    {section.round && (
                      <RoundHeading
                        section={section}
                        round={section.round}
                        columns={columns}
                        folded={isFolded(section, index)}
                        toggle={() =>
                          setChosen((previous) =>
                            new Map(previous).set(section.id, !isFolded(section, index))
                          )
                        }
                        run={run}
                      />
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
                              matches={searching ? hits.get(step.invocation) : undefined}
                              matchingAttempt={matchingAttempt.get(step.invocation)}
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
    </TranscriptSearch.Provider>
  );
}

/**
 * Search of everything the run's steps printed. Each step's line then says how often the words
 * occur in it, and its transcript opens on them.
 */
function RunSearch({
  value,
  onChange,
  hits,
}: {
  value: string;
  onChange: (value: string) => void;
  hits: ReadonlyMap<string, number>;
}) {
  const counts = [...hits.values()].filter((count) => count > 0);
  const total = counts.reduce((sum, count) => sum + count, 0);
  return (
    <div className="story-search">
      <label className="transcript-search">
        <Search size={14} aria-hidden="true" />
        <input
          type="search"
          aria-label="Search this run"
          placeholder="Search what the steps were given, said and did"
          value={value}
          onChange={(event) => onChange(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === 'Escape' && value) {
              event.stopPropagation();
              onChange('');
            }
          }}
        />
        {value.trim() && (
          <>
            <span className="transcript-matches" role="status">
              {total
                ? `${total} ${total === 1 ? 'match' : 'matches'} in ${counts.length} ${counts.length === 1 ? 'row' : 'rows'}`
                : 'No matches'}
            </span>
            <button
              type="button"
              className="icon-button"
              aria-label="Clear search"
              title="Clear search"
              onClick={() => onChange('')}
            >
              <X size={14} />
            </button>
          </>
        )}
      </label>
    </div>
  );
}

/** A step's share of the run's search: how often the words occur in what it printed. */
function MatchCount({ matches }: { matches?: number }) {
  if (matches === undefined) return null;
  return (
    <span className={`story-meta story-match ${matches ? '' : 'none'}`}>
      {matches ? `${matches} ${matches === 1 ? 'match' : 'matches'}` : 'No matches'}
    </span>
  );
}

/** The run's own start and end take keys no execution can have. */
const START = 'run:start';
const END = 'run:end';

/**
 * The run's own start or end on the rail, read and opened like a step: what it was given at the
 * top, what it returned or why it failed at the bottom. With nothing more to show, it does not open.
 */
/**
 * What a run was given besides the sentence its Started row quotes: each other input by name,
 * with a short value as it is and a longer one by its size, so no input goes unmentioned.
 */
function otherInputs(input: unknown): string[] {
  if (!input || typeof input !== 'object' || Array.isArray(input)) return [];
  const quoted = firstProse(input);
  return Object.entries(input)
    .filter(([, value]) => value !== quoted && value != null && value !== '')
    .slice(0, 4)
    .map(([name, value]) => {
      const label = name.replaceAll('_', ' ');
      if (Array.isArray(value))
        return `${label}: ${value.length} ${value.length === 1 ? 'item' : 'items'}`;
      if (typeof value === 'object') return label;
      const text = String(value);
      return `${label}: ${text.length > 40 ? `${text.slice(0, 39)}…` : text}`;
    });
}

/** What a finished run handed back, by name, when it has no sentence of its own to show. */
/** The first thing a value says, read as a sentence: the rows show text, not its markup. */
function plainFirst(value: unknown): string | undefined {
  const said = firstProse(value);
  return said === undefined ? undefined : plainLine(said);
}

function returnedLine(output: unknown): string | undefined {
  if (!output || typeof output !== 'object' || Array.isArray(output)) return undefined;
  const names = Object.keys(output).map((name) => name.replaceAll('_', ' '));
  if (!names.length) return undefined;
  const shown = names.slice(0, 4).join(', ');
  return `Returned ${shown}${names.length > 4 ? ` and ${names.length - 4} more` : ''}`;
}
/**
 * How often the words occur in each row's record. A retried step counts every attempt, and opens
 * on the latest one the words occur in.
 */
function useRunMatches(entries: readonly StoryEntry[], run: RunContext, search: string) {
  return useMemo(() => {
    const hits = new Map<string, number>();
    const matchingAttempt = new Map<string, string>();
    if (!search.trim()) return { hits, matchingAttempt };
    for (const entry of entries)
      if (entry.kind === 'work')
        for (const step of entry.steps) {
          let total = 0;
          for (const attempt of step.attempts) {
            const count = attemptMatches(attempt, search);
            total += count;
            if (count) matchingAttempt.set(step.invocation, attempt.id);
          }
          hits.set(step.invocation, total);
        }
    hits.set(START, logMatches(run.systemLogs, search) + valueMatches(run.input, search));
    if (run.terminal?.status === 'succeeded')
      hits.set(END, valueMatches(run.terminal.output, search));
    return { hits, matchingAttempt };
  }, [entries, run.systemLogs, run.input, run.terminal, search]);
}

/** The run's end: why it failed, with the recorded evidence, or what it returned. */
function RunEnd({
  run,
  failureDetails,
  matches,
  ...shown
}: {
  run: RunContext;
  failureDetails: (context: FailureContext) => ReactNode;
  /** While the run is searched: how often the words occur in what it returned. */
  matches?: number;
  open: boolean;
  toggle: () => void;
  pane: HTMLElement | null;
  closePane: () => void;
}) {
  const { terminal, currentFailure } = run;
  const failure = terminal?.status === 'failed' ? terminal : currentFailure;
  return (
    <li className="story-entry run-end">
      {failure ? (
        <RunBoundary
          state="failed"
          name="Failed"
          line={humanize(failure.reason)}
          {...shown}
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
            line={plainFirst(terminal.output) ?? returnedLine(terminal.output)}
            matches={matches}
            {...shown}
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
}

function RunBoundary({
  state,
  name,
  meta,
  line,
  matches,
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
  /** While the run is searched: how often the words occur in this record. */
  matches?: number;
  open: boolean;
  toggle: () => void;
  detail: ReactNode;
  pane?: HTMLElement | null;
  closePane: () => void;
}) {
  const query = useContext(TranscriptSearch);
  const title = (
    <span className="story-title">
      <span className="story-name">{name}</span>
      {meta && <span className="story-meta">{meta}</span>}
      <MatchCount matches={matches} />
      {detail && <ChevronRight className="story-chevron" size={14} aria-hidden="true" />}
    </span>
  );
  const text = !(open && detail && !pane) && line && (
    <span className="story-text" title={line}>
      <Marked text={line} query={query} />
    </span>
  );
  return (
    <div
      className={`story-step run-boundary state-${state ?? 'start'} ${open && detail ? 'open' : ''} ${pane ? 'in-pane' : ''} ${matches === 0 ? 'no-match' : ''}`}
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
  // The items of a map take turns, so one item's round is recorded in pieces between the others'.
  // Its pieces share one section, which then reads as that item's round from start to end.
  const itemRounds = new Map<string, Section>();
  let current = sections[0];
  for (const entry of entries) {
    const last = sections.at(-1)!;
    if (entry.kind === 'work') {
      // Work outside every loop is not part of the round before it: it gets a frame of its own.
      if (!entry.round) {
        if (last.round) sections.push({ id: `after:${entry.id}`, work: [] });
        current = sections.at(-1)!;
      }
      current.work.push(entry);
    } else if (entry.kind === 'continued') {
      itemRounds.clear();
      sections.push((current = { id: entry.id, handoff: entry, work: [] }));
    } else {
      const key = entry.id.replace(/:\d+$/, '');
      const known = entry.item ? itemRounds.get(key) : undefined;
      if (known) current = known;
      else if (last.handoff && !last.round && !last.work.length) (current = last).round = entry;
      else sections.push((current = { id: entry.id, round: entry, work: [] }));
      if (entry.item) itemRounds.set(key, current);
    }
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
 * One step's place in a round: a dot and a word (ui/DESIGN.md). A decision takes green or rust
 * only where the graph itself says which way is the good one (see outcomeTone): it ends the loop
 * or keeps the run from failing. Any other decision stays ink, and a step without one shows how
 * long it worked.
 */
/** A round's line: open or fold it; folded, it says in a few words what the round did. */
function RoundHeading({
  section,
  round,
  columns,
  folded,
  toggle,
  run,
}: {
  section: Section;
  round: Entry<'round'>;
  columns: ReturnType<typeof roundColumns>;
  folded: boolean;
  toggle: () => void;
  run: RunContext;
}) {
  const duration = roundDuration(section);
  return (
    <h3 className="story-round">
      <button
        style={columns ? roundGrid(columns) : undefined}
        className={columns ? 'story-round-row' : undefined}
        aria-expanded={!folded}
        onClick={toggle}
      >
        <ChevronRight className="story-round-chevron" size={14} aria-hidden="true" />
        <span className="story-round-number">
          Round {round.round}
          {round.item && <small>{round.item}</small>}
        </span>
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
            <span className="story-round-loop">{round.loop}</span>
            {folded && <span className="story-round-summary">{roundSummary(section, run)}</span>}
          </>
        )}
        <span className="story-time">{duration !== undefined && formatDuration(duration)}</span>
      </button>
    </h3>
  );
}

function RoundCell({ steps, run }: { steps: StoryStep[]; run: RunContext }) {
  const step = steps.at(-1);
  if (!step) return <span className="story-round-cell empty" />;
  const { state, decision } = storyStepStatus(step, run);
  const graded = outcomeTone(
    run.document.graph.root,
    step.node,
    step.attempts.at(-1)?.outcome?.signals
  );
  const tone = graded ?? `state-${state}`;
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
  matches,
  matchingAttempt,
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
  /** While the run is searched: how often the words occur in this step's record. */
  matches?: number;
  /** While the run is searched: the latest attempt the words occur in. */
  matchingAttempt?: string;
  open: boolean;
  toggle: () => void;
  showInGraph: (invocation: string) => void;
  pane?: HTMLElement | null;
  closePane: () => void;
}) {
  const query = useContext(TranscriptSearch);
  const retried = step.attempts.length > 1;
  const invocation =
    step.attempts.find((attempt) => attempt.id === execution) ??
    step.attempts.find((attempt) => attempt.id === matchingAttempt) ??
    step.attempts.at(-1)!;
  const { state, decision } = storyStepStatus(step, run);
  const shown = open && !pane;
  // A step whose decision sends the loop round again, or fails the run, finished its own work,
  // but its dot says what it decided.
  const unmet =
    outcomeTone(run.document.graph.root, step.node, step.attempts.at(-1)?.outcome?.signals) ===
    'unmet';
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
      className={`story-step state-${state} ${retried ? 'retried' : ''} ${open ? 'open' : ''} ${pane ? 'in-pane' : ''} ${unmet ? 'outcome-unmet' : ''} ${matches === 0 ? 'no-match' : ''}`}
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
          <MatchCount matches={matches} />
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
            <span className="story-text">
              “<Marked text={step.request.text} query={query} />”
            </span>
            <span className="story-meta">{requestStatus(step.request, run)}</span>
          </>
        )}
        {!shown && !step.request && step.line && (
          <span className="story-text" title={step.line}>
            <Marked text={step.line} query={query} />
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
                state={unmet ? 'failed' : state}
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
