import { lastMessage, latestActivity } from './transcript-model';
import type { ControlVisit } from './control-history';
import { findNode, pathTo, type Document, type GraphNode } from './domain';
import { endsEarly } from './guards';
import {
  executionDecision,
  humanize,
  suspensionStatus,
  type Invocation,
  type NodeState,
  type PersonRequest,
  type RunHandoff,
  type RunTerminal,
  type RunSummary,
} from './run-history';
import { firstProse, plainLine, readRecordedResult } from './Prose';

/**
 * The story view reads a run in recorded order: what each step did and decided, with steps that
 * ran side by side kept together and loop rounds marked as they begin. It never infers work that
 * history did not record.
 */
export type StoryStep = {
  node: string;
  label: string;
  /** Map item, when the step ran for one element of a map. */
  item?: string;
  /** The first attempt's execution ID keeps the row stable when later attempts arrive. */
  invocation: string;
  state: NodeState;
  decision?: string;
  /**
   * What the step said it did or found: its own recorded explanation, then its result, and only
   * then its last printed line, which is often a tool's bookkeeping.
   */
  line?: string;
  /** Recorded attempts in history order, available for inspection within this row. */
  attempts: Invocation[];
  /** The question a request node put to a person, and its answer or expiry. */
  request?: PersonRequest;
  /**
   * From the first attempt's start to the last one's settlement, or to the replay position while
   * it runs; unknown without ledger times, and for carried-over work, whose times are imports.
   */
  durationMs?: number;
  /** Carried over from an earlier run; its transcript and recorded times stay with that run. */
  imported?: boolean;
};
type RoundEntry = {
  kind: 'round';
  id: string;
  round: number;
  loop: string;
  /** The map item the loop ran for, when each item repeats on its own. */
  item?: string;
  /**
   * The same round in every part of the run, which a handoff can interrupt and resume. Only a
   * round the engine numbered has one: a step's own visits count afresh in each part.
   */
  place?: string;
};
export type StoryEntry =
  | RoundEntry
  /** This run picked up where an earlier one paused. */
  | { kind: 'continued'; id: string; from: string; label?: string }
  | {
      kind: 'work';
      id: string;
      state: NodeState;
      /** What kept several steps together: a parallel group or one pass over a map. */
      group?: string;
      /** The round heading this work ran under, when it ran inside a loop. */
      round?: string;
      steps: StoryStep[];
    };
export type PendingHandoff = 'Queued' | 'Continuing';
export type StoryOutcome = { text: string; state: NodeState; facts: string[] };

type Execution = StoryStep & {
  start: number;
  /**
   * Innermost enclosing loop and its round, which places round dividers. `scope` is the loop's own
   * map position and outer rounds: each map item and each outer round counts its rounds afresh.
   * `item` names the map item the loop itself ran for; items of a map inside the loop are not it.
   */
  round?: {
    loop: string;
    number: number;
    scope: string;
    place?: string;
    item?: string;
    /** The round as a later part counts it, when the step's retry ran there. */
    later?: { number: number; scope: string };
  };
  /**
   * Innermost par or map whose members run side by side, keyed by its map position and pass;
   * `lane` is the member's item of that map.
   */
  together?: { key: string; node: GraphNode; lane?: number };
};

export function projectStory(
  document: Document,
  invocations: readonly Invocation[],
  handoffs: readonly RunHandoff[] = [],
  /** The latest ledger time at the replay position, which bounds a running step. */
  at?: number,
  /** Structural visits, whose identities record each loop round. */
  controls: readonly ControlVisit[] = []
): StoryEntry[] {
  const executions = foldAttempts(document, invocations, controls, at);
  const entries: StoryEntry[] = [];
  let roundKey = '';
  let round: RoundEntry | undefined;
  let group: Execution[] = [];
  const placed: Placed = new Map();
  const flush = () => {
    if (!group.length) return;
    const steps = group.map(({ start, round, together, ...step }) => step);
    const container = group[0].together?.node;
    // Keyed by where the group began, so a live group keeps its rows (and open transcripts) as
    // members join or retry.
    const start = Math.min(...group.map((execution) => execution.start));
    const id = `work:${start}`;
    const items = new Set(group.map((execution) => execution.together?.lane)).size;
    placed.set(id, { start, round });
    entries.push({
      kind: 'work',
      id,
      state: worst(steps.map((step) => step.state)),
      ...(round ? { round: round.id } : {}),
      group:
        steps.length > 1 && container
          ? container.kind === 'map'
            ? `${items} ${items === 1 ? 'item' : 'items'} · ${humanize(container.name)}`
            : `In parallel · ${humanize(container.name)}`
          : undefined,
      steps,
    });
    group = [];
  };
  for (const execution of executions) {
    const key = execution.round
      ? `${execution.round.loop}${execution.round.scope}#${execution.round.number}`
      : '';
    if (key !== roundKey) {
      flush();
      roundKey = key;
      round = execution.round && {
        kind: 'round',
        id: `round:${key}:${entries.length}`,
        round: execution.round.number,
        loop: humanize(execution.round.loop),
        item: execution.round.item,
        place:
          execution.round.place &&
          `${execution.round.loop}${execution.round.place}#${execution.round.number}`,
      };
      if (round) entries.push(round);
    }
    // One pass over a par or map stays together, however its lanes stagger the members' starts.
    const sideBySide =
      execution.together !== undefined && execution.together.key === group.at(-1)?.together?.key;
    if (!sideBySide) flush();
    group.push(execution);
  }
  flush();
  for (const handoff of handoffs) placeContinuation(entries, placed, handoff);
  return entries;
}

/** Each work entry's first start and the loop round it belongs to, which place handoffs. */
type Placed = Map<string, { start: number; round?: RoundEntry }>;

/**
 * Carried-over work keeps no timing, so a handoff is placed by what caused it: right after the
 * question its earlier run asked. Without one, it goes before the first work recorded after it.
 * A round can resume after a handoff, so work after it in the same round repeats its heading.
 */
function placeContinuation(entries: StoryEntry[], placed: Placed, handoff: RunHandoff) {
  const entry: StoryEntry = {
    kind: 'continued',
    id: `continued:${handoff.index}`,
    from: handoff.from,
    ...(handoff.label ? { label: handoff.label } : {}),
  };
  const asked = entries.findIndex(
    (candidate) =>
      candidate.kind === 'work' &&
      candidate.steps.some((step) => step.request && step.request.runId === handoff.from)
  );
  const later = entries.findIndex(
    (candidate) =>
      candidate.kind === 'work' && (placed.get(candidate.id)?.start ?? -1) > handoff.index
  );
  // Without a question, a round heading directly before the later work stays with it.
  const at =
    asked >= 0
      ? asked + 1
      : later < 0
        ? entries.length
        : later > 0 && entries[later - 1].kind === 'round'
          ? later - 1
          : later;
  entries.splice(at, 0, entry);
  const next = entries[at + 1];
  const round = next?.kind === 'work' ? placed.get(next.id)?.round : undefined;
  if (round) entries.splice(at + 1, 0, { ...round, id: `${round.id}:after:${handoff.index}` });
}

function foldAttempts(
  document: Document,
  invocations: readonly Invocation[],
  controls: readonly ControlVisit[],
  at?: number
): Execution[] {
  return loopRounds(collectAttempts(document, invocations, controls, at));
}

/**
 * Without a recorded round, a node's visit count stands in, and it is the node's own: a step that
 * skips round 1 is still in round 2. A loop only moves forward, so each execution's round is at
 * least the round of the same loop's work recorded before it, in the same item and outer round.
 */
function loopRounds(executions: Execution[]): Execution[] {
  const current = new Map<string, number>();
  for (const execution of executions) {
    if (!execution.round) continue;
    const { loop, number, scope, later } = execution.round;
    const round = Math.max(number, current.get(loop + scope) ?? 1);
    current.set(loop + scope, round);
    execution.round = { ...execution.round, number: round };
    // A retry that ran in a later part holds that part's later work in its round as well.
    if (later)
      current.set(loop + later.scope, Math.max(later.number, current.get(loop + later.scope) ?? 1));
  }
  return executions;
}

/**
 * The loop round an execution ran in, as recorded: every structural visit's identity carries the
 * rounds of its enclosing loops, so the nearest structural ancestor's latest visit before the
 * execution names them. A step that is the loop's whole body has none, and falls back to its visit.
 */
function recordedRound(
  ancestors: GraphNode[],
  loop: GraphNode,
  invocation: Invocation,
  controls: readonly ControlVisit[]
): Execution['round'] {
  const loops = ancestors.filter((node) => node.kind === 'loop');
  const position = loops.indexOf(loop);
  const prefix = mapPrefix(ancestors, loop, invocation);
  const fallback = {
    loop: loop.name,
    number: invocation.visit,
    scope: JSON.stringify([invocation.partId, prefix]),
  };
  const nearest = ancestors.at(-1);
  if (!nearest || ancestors.indexOf(nearest) <= ancestors.indexOf(loop)) return fallback;
  const visit = latestVisit(ancestors, nearest, invocation, controls);
  const rounds = visit && loopIterations(visit.visitId);
  if (!rounds || rounds.length !== loops.length) return fallback;
  return {
    loop: loop.name,
    number: rounds[position],
    scope: JSON.stringify([fallback.scope, rounds.slice(0, position)]),
    // The engine's visit IDs number rounds across the whole run, so the place leaves the part out.
    place: JSON.stringify([prefix, rounds.slice(0, position)]),
  };
}

/** The latest structural visit of `group` in the execution's map item before it started. */
function latestVisit(
  ancestors: GraphNode[],
  group: GraphNode,
  invocation: Invocation,
  controls: readonly ControlVisit[]
): ControlVisit | undefined {
  const prefix = JSON.stringify(mapPrefix(ancestors, group, invocation));
  return controls
    .filter(
      (control) =>
        control.partId === invocation.partId &&
        control.node === group.name &&
        JSON.stringify(control.mapIndices) === prefix &&
        control.start <= invocation.start
    )
    .reduce<ControlVisit | undefined>((a, b) => (a && a.start > b.start ? a : b), undefined);
}

/**
 * The recorded pass over a par or map: members that skipped earlier rounds have their own visit
 * counts, but one pass shares the group's visit identity.
 */
function recordedPass(
  ancestors: GraphNode[],
  group: GraphNode,
  invocation: Invocation,
  controls: readonly ControlVisit[]
): string | undefined {
  return latestVisit(ancestors, group, invocation, controls)?.visitId;
}

/** A structural visit's identity is `[node, mapIndices, loopIterations]`. */
function loopIterations(visitId: string): number[] | undefined {
  try {
    const rounds: unknown = JSON.parse(visitId)?.[2];
    return Array.isArray(rounds) && rounds.every((round) => Number.isInteger(round) && round > 0)
      ? rounds
      : undefined;
  } catch {
    return undefined;
  }
}

function collectAttempts(
  document: Document,
  invocations: readonly Invocation[],
  controls: readonly ControlVisit[],
  at?: number
): Execution[] {
  const executions = new Map<string, Invocation[]>();
  // A retry is of the same step as the attempt it retries, also when the run continued in a new
  // part between the two: the step then reads as one row with all its attempts.
  const steps = new Map<string, string>();
  for (const invocation of invocations) {
    const key =
      (invocation.retries ? steps.get(invocation.retries) : undefined) ??
      JSON.stringify([invocation.partId, invocation.node, invocation.visit, invocation.mapIndices]);
    steps.set(invocation.id, key);
    executions.set(key, [...(executions.get(key) ?? []), invocation]);
  }
  return [...executions.values()]
    .map((attempts): Execution => {
      // The step stays where its first attempt ran; how it stands is its newest part's last attempt.
      // A copy carried over from a part that is not on view is not where it ran.
      const first = attempts.find((attempt) => !attempt.imported) ?? attempts[0];
      const newest = attempts.filter((attempt) => attempt.partId === attempts.at(-1)!.partId);
      const latest = newest.reduce((a, b) => (b.attempt >= a.attempt ? b : a));
      const ancestors = pathTo(document.graph.root, latest.node).slice(0, -1);
      const loop = [...ancestors].reverse().find((node) => node.kind === 'loop');
      const concurrent = [...ancestors]
        .reverse()
        .find((node) => node.kind === 'par' || node.kind === 'map');
      return {
        node: latest.node,
        label: humanize(latest.node),
        item: itemLabel(ancestors, latest.mapIndices, itemValue(document, latest)),
        invocation: attempts[0].id,
        state: latest.state,
        decision: executionDecision(latest),
        // A request's own words are its question, shown with the step rather than as output.
        line: latest.request ? undefined : stepLine(latest),
        request: latest.request,
        imported: latest.imported,
        attempts,
        durationMs: duration(attempts, latest, at),
        start: Math.min(...attempts.map((invocation) => invocation.start)),
        round: loop && {
          ...recordedRound(ancestors, loop, first, controls)!,
          item: loopItem(document, ancestors, loop, first),
          ...(latest.partId !== first.partId
            ? { later: recordedRound(ancestors, loop, latest, controls) }
            : {}),
        },
        together: concurrent && {
          // One pass over the group, as recorded; a member's own visit count stands in without one.
          key: JSON.stringify([
            first.partId,
            concurrent.name,
            mapPrefix(ancestors, concurrent, first),
            recordedPass(ancestors, concurrent, first, controls) ?? first.visit,
          ]),
          node: concurrent,
          lane:
            concurrent.kind === 'map'
              ? latest.mapIndices[mapPrefix(ancestors, concurrent, latest).length]
              : undefined,
        },
      };
    })
    .sort((a, b) => a.start - b.start);
}

function stepLine(invocation: Invocation): string | undefined {
  const said = firstProse(invocation.outcome?.diagnostic) ?? firstProse(invocation.outcome?.output);
  if (said) return plainLine(said);
  // A step that has returned without words of its own is not summed up by its last command:
  // only what it said last stands in. A step still working shows the latest thing it did or
  // said, named as a reader would: "Running npm test".
  if (invocation.outcome) {
    const closing = lastMessage(invocation.logs);
    return closing === undefined ? undefined : plainLine(closing);
  }
  const doing = latestActivity(invocation.logs);
  if (doing) return plainLine(doing);
  const printed = invocation.logs.at(-1)?.text;
  return printed === undefined ? undefined : plainLine(readRecordedResult(printed).message);
}

function duration(attempts: readonly Invocation[], latest: Invocation, at?: number) {
  if (attempts[0].startedAt === undefined || attempts.some((attempt) => attempt.imported))
    return undefined;
  const ended =
    latest.endedAt ??
    (latest.state === 'running' || (latest.state === 'suspended' && latest.end === undefined)
      ? at
      : undefined);
  if (ended === undefined) return undefined;
  // From the first attempt to the end of the last. Attempts made before the run continued in a
  // new part count the time each took: the pause between the parts is no work.
  const current = attempts.find((attempt) => attempt.partId === latest.partId)!;
  const earlier = attempts
    .filter((attempt) => attempt.partId !== latest.partId)
    .reduce(
      (sum, { startedAt, endedAt }) =>
        sum + (startedAt === undefined || endedAt === undefined ? 0 : endedAt - startedAt),
      0
    );
  return Math.max(0, earlier + ended - (current.startedAt ?? ended));
}

/** A compact duration for a step or a run: "<1s", "45s", "2m 05s", "1h 05m". */
export function formatDuration(ms: number) {
  const seconds = Math.round(ms / 1000);
  if (seconds < 1) return '<1s';
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m ${String(seconds % 60).padStart(2, '0')}s`;
  return `${Math.floor(minutes / 60)}h ${String(minutes % 60).padStart(2, '0')}m`;
}

/**
 * The map positions above a group: items of one map run together; the same par inside different
 * map items does not.
 */
function mapPrefix(ancestors: GraphNode[], group: GraphNode, invocation: Invocation) {
  const depth = ancestors
    .slice(0, ancestors.indexOf(group))
    .filter((node) => node.kind === 'map').length;
  return invocation.mapIndices.slice(0, depth);
}

/** The map item a loop ran for: the step's own item when no map sits between the two. */
function loopItem(
  document: Document,
  ancestors: GraphNode[],
  loop: GraphNode,
  invocation: Invocation
): string | undefined {
  const outer = mapPrefix(ancestors, loop, invocation);
  return outer.length === invocation.mapIndices.length
    ? itemLabel(ancestors, outer, itemValue(document, invocation))
    : itemLabel(ancestors.slice(0, ancestors.indexOf(loop)), outer);
}

function itemLabel(ancestors: GraphNode[], mapIndices: number[], value?: string) {
  if (!mapIndices.length) return undefined;
  const maps = ancestors.filter((node) => node.kind === 'map');
  const position = mapIndices
    .map((index, level) =>
      maps.length > 1
        ? `${humanize(maps[level]?.name ?? 'item')} ${index + 1}`
        : `Item ${index + 1}`
    )
    .join(' · ');
  return value ? `${position} · ${value}` : position;
}

/**
 * What names the item a step worked on: the first short value the step read from its map item,
 * so a row says "Item 2 · south" rather than only its position.
 */
function itemValue(document: Document, invocation: Invocation): string | undefined {
  const node = pathTo(document.graph.root, invocation.node).at(-1);
  const input = invocation.input;
  if (!node || !input || typeof input !== 'object') return undefined;
  for (const binding of Array.isArray(node.inputBindings) ? node.inputBindings : []) {
    if (binding?.value?.source !== 'item' || !Array.isArray(binding.target)) continue;
    const value = binding.target.reduce(
      (current: unknown, key: string) =>
        current && typeof current === 'object'
          ? (current as Record<string, unknown>)[key]
          : undefined,
      input
    );
    if ((typeof value === 'string' || typeof value === 'number') && String(value).length <= 48)
      return String(value);
  }
  return undefined;
}

function worst(states: NodeState[]): NodeState {
  for (const state of ['running', 'failed', 'suspended', 'skipped'] as const)
    if (states.includes(state)) return state;
  return states.length ? 'succeeded' : 'idle';
}

/**
 * Loops that ran out of rounds although the graph gives them a way to end sooner, a condition to
 * repeat until or a step inside that completes the run: what to say after their round count. A
 * loop that simply repeats a set number of times always ends at its limit, so it says nothing.
 */
function loopLimits(root: GraphNode, controls: readonly ControlVisit[]): Map<string, string> {
  const ended = new Map<string, { visits: Set<string>; atLimit: Set<string> }>();
  for (const visit of controls) {
    if (visit.detail !== 'converged' && visit.detail !== 'exhausted') continue;
    const loop = findNode(root, visit.node);
    if (loop?.kind !== 'loop') continue;
    if (!endsEarly(loop)) continue;
    const counts = ended.get(loop.name) ?? { visits: new Set(), atLimit: new Set() };
    // A part that continues the run reports the loops that ended before it again, under the
    // same visit ID; the visit number counts each report.
    const key = JSON.stringify([visit.mapIndices, visit.visitId]);
    counts.visits.add(key);
    if (visit.detail === 'exhausted') counts.atLimit.add(key);
    ended.set(loop.name, counts);
  }
  return new Map(
    [...ended]
      .filter(([, counts]) => counts.atLimit.size > 0)
      .map(([loop, { visits, atLimit }]) => [
        loop,
        visits.size === 1
          ? ', limit reached'
          : `, limit reached ${atLimit.size} of ${visits.size} times`,
      ])
  );
}

/**
 * One line both list views open with: where the run stands at this position, then the facts
 * history recorded. `open` says whether unrecorded steps may still run here.
 */
export function projectOutcome(
  document: Document,
  invocations: readonly Invocation[],
  terminal: RunTerminal | undefined,
  open: boolean,
  /** The ledger's first and latest times at this position, when it kept times. */
  clock: { first?: number; at?: number } = {},
  /** The run an answer or resume continued this one in, which took over its open question. */
  successor?: string,
  controls: readonly ControlVisit[] = [],
  position: {
    suspension?: RunSummary['suspension'];
    now?: number;
    pendingHandoff?: PendingHandoff;
  } = {}
): StoryOutcome {
  const executions = foldAttempts(document, invocations, controls, clock.at);
  const rounds = new Map<string, number>();
  for (const { round } of executions)
    if (round) rounds.set(round.loop, Math.max(rounds.get(round.loop) ?? 0, round.number));
  const retried = executions.filter((execution) => execution.attempts.length > 1).length;
  const failed = executions.filter((execution) => execution.state === 'failed').length;
  // A run can complete although a loop never got what it was repeating for: say so beside it.
  const limits = loopLimits(document.graph.root, controls);
  const running = executions.filter((execution) => execution.state === 'running');
  const asking = executions.find(
    (execution) =>
      execution.state === 'suspended' && execution.request && !execution.request.resolution
  );
  // At the end of its history, a run that handed its question on no longer waits for it.
  const handedOff = !!successor && !open;
  const facts = [
    executions.length ? `${executions.length} ${executions.length === 1 ? 'step' : 'steps'}` : '',
    ...[...rounds].map(
      ([loop, count]) =>
        `${count} ${count === 1 ? 'round' : 'rounds'} of ${humanize(loop).toLowerCase()}${limits.get(loop) ?? ''}`
    ),
    retried ? `${retried} retried` : '',
    failed ? `${failed} failed` : '',
    clock.first !== undefined && clock.at !== undefined && clock.at > clock.first
      ? `${formatDuration(clock.at - clock.first)}${terminal || handedOff || position.suspension ? '' : ' so far'}`
      : '',
    tokens(document, invocations),
  ].filter(Boolean);
  if (terminal)
    return terminal.status === 'succeeded'
      ? { text: 'Run completed', state: 'succeeded', facts }
      : { text: `Run failed · ${humanize(terminal.reason)}`, state: 'failed', facts };
  if (position.pendingHandoff) return { text: position.pendingHandoff, state: 'idle', facts };
  if (handedOff) return { text: 'Continuing', state: 'suspended', facts };
  if (running.length)
    return {
      text: `Running ${running
        .map((step) => (step.round ? `${step.label} (round ${step.round.number})` : step.label))
        .join(', ')}`,
      state: 'running',
      facts,
    };
  if (asking?.request && position.now !== undefined && position.now >= asking.request.expiresAt)
    return { text: `Request deadline passed · ${asking.request.text}`, state: 'suspended', facts };
  if (asking?.request)
    return { text: `Waiting for a person · ${asking.request.text}`, state: 'suspended', facts };
  if (position.suspension)
    return { text: suspensionStatus(position.suspension), state: 'suspended', facts };
  return open
    ? { text: 'Waiting for the next step', state: 'idle', facts }
    : { text: 'No further history recorded', state: 'idle', facts };
}

/**
 * Missing counters stay unknown: a total is a lower bound when a step that calls a model (an
 * agent or a decision) reported none. Steps that use no model (delivery, a person's answer) are
 * never counted as missing, and carried-over work is not counted at all: its usage stays with the
 * run that did it.
 */
/** Runtime bindings that call a model, so missing usage leaves the total a lower bound. */
const modelKinds = new Set(['agent', 'decision']);

function tokens(document: Document, invocations: readonly Invocation[]) {
  const nodes = document.runtime.nodes as Record<string, { kind?: string } | undefined>;
  let total = 0,
    partial = false,
    known = false;
  for (const { node, usage, imported } of invocations) {
    if (imported) continue;
    const input = usage?.inputTokens,
      output = usage?.outputTokens;
    if (typeof input === 'number' && typeof output === 'number') {
      known = true;
      total += input + output;
    } else if (modelKinds.has(nodes[node]?.kind ?? '')) partial = true;
  }
  if (!known) return '';
  const amount = new Intl.NumberFormat('en', {
    notation: 'compact',
    maximumFractionDigits: 1,
  }).format(total);
  return `${partial ? '≥ ' : ''}${amount} tokens`;
}

export type StoryEntryOf<Kind extends StoryEntry['kind']> = Extract<StoryEntry, { kind: Kind }>;
/** A titled part of the Steps list: the run's start, a round, or what followed a handoff. */
export type Section = {
  id: string;
  handoff?: StoryEntryOf<'continued'>;
  round?: StoryEntryOf<'round'>;
  work: StoryEntryOf<'work'>[];
};

const isEmptyHandoff = (section: Section) =>
  !!section.handoff && !section.round && !section.work.length;

/**
 * A round or a handoff titles a section; the steps after it share one frame. A round that starts
 * right after a handoff shares its section; one the handoff interrupted goes on in the section it
 * started in. The first section holds the run's start, so a list that opens with a round gets one
 * without a title before it.
 */
export function frameSections(entries: readonly StoryEntry[]): Section[] {
  const sections: Section[] = [{ id: 'start', work: [] }];
  // The items of a map take turns, so one item's round is recorded in pieces between the others'.
  // Its pieces share one section, which then reads as that item's round from start to end.
  const itemRounds = new Map<string, Section>();
  // A round a handoff interrupted goes on in its own row, whichever rounds come back first.
  const placed = new Map<string, Section>();
  const resumable = new Map<string, Section>();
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
      for (const [place, section] of placed) resumable.set(place, section);
      sections.push((current = { id: entry.id, handoff: entry, work: [] }));
    } else {
      const key = entry.id.replace(/:\d+$/, '');
      const resumed = entry.place ? resumable.get(entry.place) : undefined;
      const known = (entry.item ? itemRounds.get(key) : undefined) ?? resumed;
      if (resumed) while (isEmptyHandoff(sections.at(-1)!)) sections.pop();
      if (known) current = known;
      else if (isEmptyHandoff(last)) (current = last).round = entry;
      else sections.push((current = { id: entry.id, round: entry, work: [] }));
      if (entry.item) itemRounds.set(key, current);
      if (entry.place) placed.set(entry.place, current);
    }
  }
  return sections;
}
