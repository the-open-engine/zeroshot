/** Line 2 of a single agent's hover tooltip: `<harness> · Editing auth.ts · +48 -12 · 4 min`, and the session diff it counts. */
import type { ExternalAgent } from '../factory-types.js';
import { harnessMeta, short } from '../format.js';
import { branchRibbonColor, classifyAgentPosture } from '../layers/pipeline/model.js';
import { isWaitingAgent } from '../needs-you.js';
import { parseTsMs } from '../time.js';
import { capital, cleanAgentTitle, shortAgo } from './names.js';
import { agentPill, benchPillText, quietMinutes } from './pill.js';

export interface LineDiff { added: number; removed: number }

/**
 * Lines the session's edits added and removed by `epochMs`, or by now when it is null. Edits older than the published
 * trail are counted from the session totals once the replay is past the trail's start.
 */
export function editDiffAt(a: Pick<ExternalAgent, 'editTrail' | 'linesAdded' | 'linesRemoved'>, epochMs: number | null): LineDiff {
  const total = { added: a.linesAdded || 0, removed: a.linesRemoved || 0 };
  const trail = a.editTrail || [];
  if (epochMs == null || !trail.length) return epochMs == null ? total : { added: 0, removed: 0 };
  const sum = (list: typeof trail) => list.reduce((s, [, add, rem]) => ({ added: s.added + add, removed: s.removed + rem }), { added: 0, removed: 0 });
  const all = sum(trail);
  if (epochMs < trail[0][0]) return { added: 0, removed: 0 };
  const seen = sum(trail.filter(([at]) => at <= epochMs));
  return { added: Math.max(0, total.added - all.added) + seen.added, removed: Math.max(0, total.removed - all.removed) + seen.removed };
}

/** `+48 -12`, leaving out a zero side; empty when nothing changed. */
export function fmtDiff({ added, removed }: LineDiff) {
  return [added ? `+${added}` : '', removed ? `-${removed}` : ''].filter(Boolean).join(' ');
}

/** `4 min`, `1 h 5 min`, `3 d`. */
export function fmtDuration(ms: number) {
  const mins = Math.max(0, Math.round(ms / 60_000));
  if (mins < 1) return '<1 min';
  if (mins < 60) return `${mins} min`;
  if (mins < 2880) return `${Math.floor(mins / 60)} h${mins % 60 ? ` ${mins % 60} min` : ''}`;
  return `${Math.round(mins / 1440)} d`;
}

function agoText(iso: string | null | undefined, refNow: number) {
  const ago = shortAgo(iso, refNow);
  return ago === 'now' ? 'just now' : ago && `${ago} ago`;
}

/** When this stretch of work began: the activity span holding `refNow`, else the session's start. */
function workStartMs(a: ExternalAgent, refNow: number) {
  const span = a.spans?.findLast(s => s[0] <= refNow && refNow <= (s[1] ?? refNow) + 60_000);
  return span?.[0] ?? parseTsMs(a.startedAt) ?? parseTsMs(a.started);
}

/** Line 2 stays on one line in the tooltip: a branch joins it only within this many characters. */
const TIP_LINE_MAX = 48;

/** `line` with a non-default branch appended when it still fits; nothing on `main` or `master`. */
function withBranch(line: string, a: ExternalAgent) {
  const note = a.branch && branchRibbonColor(a.branch) ? ` · ${short(a.branch, 20)}` : '';
  return note && line.length + note.length <= TIP_LINE_MAX ? line + note : line;
}

export interface AgentTipOptions { refNow: number; epochMs: number | null; working: boolean }

/** Line 2 of a single agent's tooltip: who, doing what, lines changed, and for how long. */
export function agentTipLine(a: ExternalAgent, opts: AgentTipOptions) {
  const who = harnessMeta(a).name;
  const { refNow } = opts;
  if (!opts.working) {
    const ended = benchPillText(a), when = agoText(a.lastActive, refNow);
    return [who, when ? `${ended} ${when}` : ended].join(' · ');
  }
  if (isWaitingAgent(a)) {
    const since = parseTsMs(a.lastActive);
    return [who, 'Waiting for your reply', since == null ? '' : fmtDuration(refNow - since)].filter(Boolean).join(' · ');
  }
  const posture = classifyAgentPosture(a);
  if (posture === 'stalled') {
    const mins = quietMinutes(a, refNow);
    const where = a.folder ? ` in ${a.folder}/` : '';
    return `${who} · Quiet${where}${mins == null ? '' : ` for ${fmtDuration(mins * 60_000)}`}`;
  }
  const doing = capital(agentPill(a, { refNow, posture }, 40).text);
  const start = workStartMs(a, refNow);
  return withBranch([who, doing, fmtDiff(editDiffAt(a, opts.epochMs)), start == null ? '' : fmtDuration(refNow - start)].filter(Boolean).join(' · '), a);
}

/** Line 1: the session's own title, trimmed of compaction banners. */
export function agentTipTitle(a: ExternalAgent) {
  return short(cleanAgentTitle(a.title, harnessMeta(a).name), 44);
}
