/** What a working run is doing, why, and for how long, read from its own evidence at the view's moment.
 * Map tooltips, the station drawer and the run drawer all phrase runs from this one story. */
import type { Expedition } from '../../factory-types';
import { attention, awaitingNotice, stallNotice } from '../../host/status';
import { runIteration, runNodeRejected, runRepairing, type RunDetails, type RunExecution } from '../../run-details';
import { parseTsMs } from '../../time';

export function plainNodeLabel(name: string): string {
  return name.replace(/[_-]+/g, ' ').replace(/^\w/, (c) => c.toUpperCase());
}

export function formatDurationCompact(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return '';
  const mins = Math.round(ms / 60_000);
  if (mins < 1) return '<1 min';
  if (mins < 60) return `${mins} min`;
  const hrs = Math.floor(mins / 60);
  const rem = mins % 60;
  return rem ? `${hrs}h ${rem}m` : `${hrs}h`;
}

export function runDurationMs(e: Expedition, refNow: number): number | null {
  const details = e.runDetails;
  const start = details?.executions[0]?.startedAt ?? parseTsMs(e.started);
  if (start == null) return null;
  const end = details?.endedAt ?? e.endedMs ?? parseTsMs(e.ended) ?? refNow;
  return Math.max(0, end - start);
}

export type RunMood = 'healthy' | 'repairing' | 'awaiting' | 'stalled';
export type StoryTone = 'ok' | 'warn' | 'bad';

/** Lower ranks need the operator sooner: a question, then a stuck run, then a repair. */
export const MOOD_RANK: Record<RunMood, number> = { awaiting: 0, stalled: 1, repairing: 2, healthy: 3 };
export const MOOD_TONE: Record<RunMood, StoryTone> = { awaiting: 'warn', stalled: 'bad', repairing: 'warn', healthy: 'ok' };

/** Stricter evidence a caller already holds, such as a courtyard unit's crossed loop belts. */
export interface RunEvidence {
  mood: RunMood;
  nodes: string[];
  rejected: string[];
  accepted: string[];
}

export interface RunStory {
  mood: RunMood;
  /** Title-cased active steps, else the step the run paused after. */
  where: string;
  rejected: string[];
  accepted: string[];
  reviewing: boolean;
  quiet: boolean;
  notice: string;
  pass: number;
  /** How long the run has been like this, else since it started. */
  forMs: number | null;
  /** Since the run started. */
  elapsedMs: number | null;
}

const quietStall = (e: Expedition) => !!e.health?.some(h => h.kind === 'quiet-stall');

/** `repairing` overrides the run-wide repair evidence when the caller traced the loop belt itself. */
export function runMood(e: Expedition, live: boolean, repairing?: boolean): RunMood {
  const notice = attention(e.runDetails);
  if (awaitingNotice(notice)) return 'awaiting';
  // Health is a current sample, so replay never shows it.
  if (stallNotice(notice) || (live && quietStall(e))) return 'stalled';
  return (repairing ?? (!!e.runDetails && runRepairing(e.runDetails))) ? 'repairing' : 'healthy';
}

function accepted(row?: RunExecution) {
  return row?.state === 'completed' && row.outcome?.signals?.verdict === 'accepted';
}

/** Verdicts from the run's latest execution of each node. */
function evidenceOf(e: Expedition, live: boolean): RunEvidence {
  const d = e.runDetails;
  const mood = runMood(e, live);
  if (!d) return { mood, nodes: [], rejected: [], accepted: [] };
  const latest = new Map(d.executions.map(row => [row.node, row]));
  const nodes = [...new Set(d.active?.map(row => row.node))];
  return {
    mood, nodes,
    rejected: mood === 'repairing' ? d.nodes.filter(n => runNodeRejected(d, n.name)).map(n => n.name) : [],
    accepted: d.nodes.filter(n => !nodes.includes(n.name) && accepted(latest.get(n.name))).map(n => n.name),
  };
}

function running(d: RunDetails | null | undefined, nodes: string[]) {
  return d?.executions.filter(row => row.state === 'running' && nodes.includes(row.node) && row.startedAt != null) ?? [];
}

/** A quiet run has been quiet since its last logged activity; a paused one since its last step ended. */
function stateSince(e: Expedition, mood: RunMood, nodes: string[]): number | null {
  const d = e.runDetails;
  if (mood === 'stalled') {
    const last = parseTsMs(e.recent?.at(-1)?.at);
    if (last != null) return last;
  }
  const active = running(d, nodes);
  if (active.length) return Math.min(...active.map(row => row.startedAt!));
  const last = d?.executions.at(-1);
  return last?.endedAt ?? last?.startedAt ?? null;
}

function sinceMs(from: number | null, refNow: number) {
  return from == null || from > refNow ? null : refNow - from;
}

/** Without a moment (`refNow` null), the story carries no durations. */
export function runStory(e: Expedition, refNow: number | null, opts: { live: boolean; evidence?: RunEvidence }): RunStory {
  const d = e.runDetails;
  const ev = opts.evidence ?? evidenceOf(e, opts.live);
  const stepNames = ev.nodes.length ? ev.nodes : [d?.executions.at(-1)?.node].filter((n): n is string => !!n);
  const kinds = new Map(d?.nodes.map(n => [n.name, n.kind]));
  const elapsedMs = refNow == null ? null : runDurationMs(e, refNow);
  const notice = attention(d);
  return {
    mood: ev.mood,
    where: stepNames.map(plainNodeLabel).join(' + '),
    rejected: ev.rejected.map(plainNodeLabel),
    accepted: ev.accepted.map(plainNodeLabel),
    reviewing: ev.nodes.length > 0 && ev.nodes.every(n => kinds.get(n) === 'verifier'),
    quiet: ev.mood === 'stalled' && !stallNotice(notice),
    notice,
    pass: d ? runIteration(d) : 1,
    forMs: refNow == null ? null : sinceMs(stateSince(e, ev.mood, ev.nodes), refNow) ?? elapsedMs,
    elapsedMs,
  };
}

const named = (names: string[]) => names.join(' & ');
const took = (ms: number | null) => (ms == null ? '' : formatDurationCompact(ms));

const at = (prefix: string, where: string) => (where ? `${prefix}${where}` : '');
const rejectedBy = (s: RunStory) => (s.rejected.length ? ` · ${named(s.rejected)} rejected` : '');

const LINES: Record<RunMood, (s: RunStory, t: string) => string> = {
  awaiting: (s, t) => 'Waiting for your reply' + at(' · paused at ', s.where) + (t ? ` (${t})` : ''),
  stalled: (s, t) => [s.where, s.quiet ? (t ? `quiet for ${t}` : 'quiet') : s.notice].filter(Boolean).join(' · '),
  repairing: (s, t) => `Fixing in ${s.where || 'Worker'}${rejectedBy(s)} (${['pass ' + s.pass, t].filter(Boolean).join(' · ')})`,
  healthy: (s, t) => [s.notice || s.where, t].filter(Boolean).join(' · ') + (s.accepted.length ? ` (${named(s.accepted)} passed)` : ''),
};

const REASONS: Record<RunMood, (s: RunStory) => string> = {
  awaiting: s => 'Needs your reply' + at(' · ', s.where),
  stalled: s => (s.quiet ? `Quiet ${took(s.forMs)}`.trim() + at(' in ', s.where) : s.notice),
  repairing: s => 'Repairing' + (rejectedBy(s) || at(' in ', s.where)),
  healthy: s => s.notice || (s.where ? `${s.reviewing ? 'Reviewing' : 'Working'} in ${s.where}` : 'Starting'),
};

/** The hover card's second line: what the run is doing, why, and for how long. */
export function storyLine(s: RunStory): string {
  return LINES[s.mood](s, took(s.forMs));
}

/** A short reason for a list row, beside its elapsed time. */
export function storyReason(s: RunStory): string {
  return REASONS[s.mood](s);
}

/** The run drawer's headline says where and how far; its banner says who sent the run back and why. */
export function storyHeadline(s: RunStory): string {
  return s.mood === 'repairing' ? `Repairing${at(' in ', s.where)} · pass ${s.pass}` : storyReason(s);
}

type Mood = Pick<RunStory, 'mood' | 'quiet'>;

/** `4 runs · 1 repairing, 1 quiet`, naming only the exceptions; all healthy reads `4 runs`. */
export function moodBreakdown(stories: Mood[], total = stories.length): string {
  if (!total) return '';
  const count = (test: (s: Mood) => boolean) => stories.filter(test).length;
  const tally: [number, string, string][] = [
    [count(s => s.mood === 'awaiting'), 'needs you', 'need you'],
    [count(s => s.mood === 'stalled' && !s.quiet), 'stalled', 'stalled'],
    [count(s => s.mood === 'stalled' && s.quiet), 'quiet', 'quiet'],
    [count(s => s.mood === 'repairing'), 'repairing', 'repairing'],
  ];
  const parts = tally.filter(([n]) => n > 0)
    .map(([n, one, many]) => (total === 1 ? one : `${n} ${n === 1 ? one : many}`));
  return `${total} ${total === 1 ? 'run' : 'runs'}` + (parts.length ? ' · ' + parts.join(', ') : '');
}
