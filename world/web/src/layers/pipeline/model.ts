/** Pure domain derivation & fixed 8-sector compass socket placement for conditional landmarks. */
import type { Activity } from '../../activity-types';
import type { Expedition, ExternalAgent, Factory } from '../../factory-types';
import { GroundSpace, offset } from '../../ground-space';
import type { CompoundContext, District } from '../../layout/types';
import type * as PT from './types';
import { parseTsMs } from '../../time';

type PipelineContext = Readonly<Pick<CompoundContext, 'f' | 'pf' | 'cx' | 'cy' | 'snap' | 'coreR' | 'liveMode' | 'refNow'>>;

const RIBBON_PALETTE = [
  '#0ea5e9', '#10b981', '#f59e0b', '#8b5cf6', '#f43f5e',
  '#14b8a6', '#f97316', '#6366f1', '#84cc16', '#ec4899',
];

const DEFAULT_BRANCHES = new Set(['main', 'master', 'HEAD', '']);
const DAY_MS = 86_400_000;
const STALE_PR_DAYS = 7;

function mixHash(text: string) {
  let h = 2166136261;
  for (let i = 0; i < text.length; i++) {
    h ^= text.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  h ^= h >>> 16;
  h = Math.imul(h, 0x85ebca6b);
  h ^= h >>> 13;
  return h >>> 0;
}

/** Deterministic branch/worktree ribbon color linking agents <-> PR bays <-> merge queue. */
export function branchRibbonColor(branch?: string | null): string | null {
  const clean = (branch || '').trim();
  if (!clean || DEFAULT_BRANCHES.has(clean)) return null;
  return RIBBON_PALETTE[mixHash(clean) % RIBBON_PALETTE.length];
}

export function agentHealthFlags(agent: Pick<ExternalAgent, 'state' | 'health'>): PT.AgentHealthFlags {
  const sigs = agent.health || [];
  const has = (kind: string) => sigs.some((s) => s.kind === kind);
  return {
    contextHigh: has('context-pressure'),
    rateLimited: has('rate-limited'),
    retrying: has('retry-looping'),
    stalled: has('quiet-stall'),
    needsInput: agent.state === 'awaiting_input' || agent.state === 'needs_input',
  };
}

/** In order: an edit, a test or check, reading, then any other shell command (`running`, never mislabelled `testing`). */
function classifyActionText(text: string): PT.AgentPosture | null {
  if (/(?:^|\b)(?:edit|write|patch|replace|create|modify|save|insert|delete|apply)/i.test(text)) return 'editing';
  if (/(?:^|\b)(?:test|pytest|vitest|jest|nextest|clippy|lint|opcore|typecheck|tsc\b|cargo\s+(?:check|build)|run\s+build)/i.test(text)) return 'testing';
  if (/(?:^|\b)(?:read|grep|glob|search|view|list|find|inspect|open|ls|cat|git\s+(?:log|status|diff|show))/i.test(text)) return 'reading';
  if (/(?:^|\b)(?:bash|shell|exec|command|terminal|run|cargo|npm|pnpm|yarn|git|make|node|python)/i.test(text)) return 'running';
  return null;
}

function latestActivityPosture(recent?: Activity[]): PT.AgentPosture | null {
  if (!recent?.length) return null;
  for (let i = recent.length - 1; i >= 0; i--) {
    const a = recent[i];
    const hit = classifyActionText(`${a.kind || ''} ${a.text || ''}`);
    if (hit) return hit;
  }
  return null;
}

const VALID_POSTURES = new Set<PT.AgentPosture>(['reading', 'editing', 'testing', 'running', 'thinking', 'planning', 'waiting', 'stalled']);
const READONLY_MODES = new Set(['readonly', 'plan']);

export function classifyAgentPosture(agent: Pick<ExternalAgent, 'state' | 'posture' | 'action' | 'recent' | 'health' | 'steering'>): PT.AgentPosture {
  if (agent.posture && VALID_POSTURES.has(agent.posture as PT.AgentPosture)) return agent.posture as PT.AgentPosture;
  const flags = agentHealthFlags(agent);
  if (flags.needsInput) return 'waiting';
  if (flags.stalled) return 'stalled';
  if (READONLY_MODES.has((agent.steering?.permissionMode || '').toLowerCase())) return 'planning';
  return (agent.action ? classifyActionText(agent.action) : null) || latestActivityPosture(agent.recent) || 'thinking';
}

function isPrBlocked(pr: PT.RichPullRequest) {
  return pr.reviewDecision === 'CHANGES_REQUESTED' || pr.mergeState === 'DIRTY' || pr.mergeState === 'BLOCKED';
}

function isPrReady(pr: PT.RichPullRequest) {
  return pr.ci === 'passing' && (pr.reviewDecision === 'APPROVED' || pr.mergeState === 'CLEAN');
}

function classifyPrBay(pr: PT.RichPullRequest, nowMs: number): { bayState: PT.PrBayState; stale: boolean } {
  const updated = parseTsMs(pr.updatedAt ?? undefined);
  const stale = updated != null && (nowMs - updated) > STALE_PR_DAYS * DAY_MS;
  if (pr.isDraft) return { bayState: 'draft', stale };
  if (pr.ci === 'failing') return { bayState: 'failing', stale };
  if (isPrBlocked(pr)) return { bayState: 'blocked', stale };
  if (pr.ci === 'running') return { bayState: 'checking', stale };
  if (isPrReady(pr)) return { bayState: 'ready', stale };
  return { bayState: stale ? 'stale' : 'open', stale };
}

function collectAllPrs(f: Factory, nowMs: number): PT.PipelinePr[] {
  const byNum = new Map<number, PT.RichPullRequest>();
  const add = (list?: PT.RichPullRequest[]) => {
    for (const pr of list || []) {
      if (!pr || typeof pr.number !== 'number') continue;
      const prev = byNum.get(pr.number);
      byNum.set(pr.number, prev ? { ...prev, ...pr } : pr);
    }
  };
  add(f.pullRequests as PT.RichPullRequest[] | undefined);
  for (const b of f.branches || []) add(b.pullRequests as PT.RichPullRequest[] | undefined);
  add(f.pipeline?.pullRequests);
  return [...byNum.values()]
    .sort((a, b) => a.number - b.number)
    .map((pr, slot) => {
      const { bayState, stale } = classifyPrBay(pr, nowMs);
      return { ...pr, slot, bayState, stale, ribbonColor: branchRibbonColor(pr.branch) };
    });
}

function mergeBacklogMap(waiting: NonNullable<Factory['waiting']>, pipeItems: PT.BacklogItem[]) {
  const byNum = new Map<number, PT.BacklogItem>();
  for (const w of waiting) {
    if (typeof w.number === 'number') {
      byNum.set(w.number, { number: w.number, title: w.title, url: w.link, priority: w.priority, priorityRank: w.priorityRank });
    }
  }
  for (const it of pipeItems) {
    if (typeof it.number === 'number' && !byNum.has(it.number)) byNum.set(it.number, it);
  }
  return [...byNum.values()].sort((a, b) => (a.priorityRank ?? 2) - (b.priorityRank ?? 2) || a.number - b.number);
}

/** Counts are real: `readyCount` is only the explicitly queued items, never a guess from the open list. */
export function collectBacklog(f: Factory, pf: Factory): { total: number; readyCount: number; urgentCount: number; items: PT.BacklogItem[] } {
  const waiting = pf.waiting || [];
  const items = mergeBacklogMap(waiting, f.pipeline?.backlog?.items || []);
  const total = Math.max(waiting.length, f.pipeline?.backlog?.total || 0, items.length);
  const urgentCount = items.filter((i) => (i.priorityRank ?? 2) <= 1).length;
  return { total, readyCount: waiting.length, urgentCount, items };
}

/** One line for hit labels and the drawer: ready when queued, else open, plus urgent when any. */
export function backlogCaption(depot: Pick<PT.BacklogDepot, 'total' | 'readyCount' | 'urgentCount'>) {
  return [`${depot.total} open`, depot.readyCount ? `${depot.readyCount} ready` : '',
    depot.urgentCount ? `${depot.urgentCount} urgent` : ''].filter(Boolean).join(' · ');
}

interface FailureInput {
  id: string;
  title: string;
  kind: PT.RecentFailure['kind'];
  atMs: number | null;
  source?: PT.ScrapyardEntry['source'];
  runId?: string;
}

type FailurePusher = (entry: FailureInput) => void;

function addRollbackFailures(pf: Factory, push: FailurePusher) {
  for (const ch of pf.changes || []) {
    if (ch.status !== 'rolled_back' && ch.status !== 'reverted') continue;
    push({ id: `rb:${ch.proposal}`, title: ch.proposal || 'Rolled back change', kind: 'rollback', atMs: parseTsMs(ch.at ?? ch.resolvedAt) });
  }
}

function addFactoryFailures(pf: Factory, push: FailurePusher) {
  for (const h of pf.history || []) {
    if (!h.bad) continue;
    push({ id: `hist:${h.number ?? 'job'}`, title: h.title || 'Failed job', kind: 'run', atMs: parseTsMs(h.at) });
  }
  addRollbackFailures(pf, push);
}

function addRunTimelineFailures(f: Factory, push: FailurePusher) {
  for (const run of f.runTimeline || []) {
    if (!run.outcome || !/^(?:failed|error|errored|abandoned)$/i.test(run.outcome)) continue;
    const at = run.endedMs ?? parseTsMs(run.ended);
    if (at != null) push({ id: `run:${run.id}`, title: run.title || run.id, kind: 'run', atMs: at, source: 'outcome', runId: run.id });
  }
}

/** Only real ended failures count: no still-running health warnings and no synthesized fallback entries. */
export function collectRecentFailures(ctx: PipelineContext, _exps: readonly Expedition[], refNowMs: number): PT.ScrapyardEntry[] {
  const { f, pf } = ctx;
  const out: PT.ScrapyardEntry[] = [];
  const seen = new Set<string>();
  const push: FailurePusher = ({ id, title, kind, atMs, source = 'outcome', runId }) => {
    const ts = atMs ?? refNowMs;
    const delta = refNowMs - ts;
    if (delta < 0 || delta > DAY_MS || seen.has(id)) return;
    seen.add(id);
    out.push({ id, title, kind, source, atMs: ts, ageHours: delta / 3_600_000, ...(runId ? { runId } : {}) });
  };
  for (const rf of f.pipeline?.recentFailures || []) push({ id: rf.id, title: rf.title, kind: rf.kind, atMs: rf.atMs, source: 'outcome', runId: rf.runId });
  addRunTimelineFailures(f, push);
  addFactoryFailures(pf, push);
  return out.sort((a, b) => b.atMs - a.atMs).slice(0, 6);
}

export function computeDistrictHeat(f: Factory, districts: District[], hotDistricts: Set<string>): Map<string, number> {
  const heat = new Map<string, number>();
  for (const d of districts) {
    let score = hotDistricts.has(d.name) ? 0.72 : 0;
    if (f.diff?.folders?.includes(d.name)) score = Math.max(score, 0.58);
    if (d.commits7d) score = Math.max(score, Math.min(0.45, d.commits7d / 12));
    if (d.fresh) score = Math.max(score, 0.35);
    if (score > 0.05) heat.set(d.name, Math.min(1, score));
  }
  return heat;
}

/** True isometric screen compass angles: P(x,y) = ((x-y)*32, (x+y)*16). */
const SOCKET_ANGLES = {
  west: Math.PI * 0.75,       // (-1, +1) = Screen Left (Issues)
  east: -Math.PI * 0.25,      // (+1, -1) = Screen Right (Pull requests)
};

const PIPELINE_SETBACK = 1.25;

function buildPrYard(prs: PT.PipelinePr[], ctx: PipelineContext, sockR: number): PT.PrYard | null {
  if (!prs.length) return null;
  const spot = offset({ x: ctx.cx, y: ctx.cy }, SOCKET_ANGLES.east, sockR + 0.32);
  const at = spot;
  const shown = prs.slice(0, 6);
  return {
    x: at.x, y: at.y, bays: shown, overflow: Math.max(0, prs.length - shown.length), total: prs.length,
    hasFailing: prs.some((p) => p.bayState === 'failing' || p.bayState === 'blocked'),
    hasReady: prs.some((p) => p.bayState === 'ready'),
    hasChecking: prs.some((p) => p.bayState === 'checking'),
  };
}

function buildBacklogDepot(b: ReturnType<typeof collectBacklog>, ctx: PipelineContext, sockR: number): PT.BacklogDepot | null {
  if (b.total <= 0) return null;
  const spot = offset({ x: ctx.cx, y: ctx.cy }, SOCKET_ANGLES.west, sockR + 0.28);
  const at = spot;
  const tier: 1 | 2 | 3 = b.total >= 25 ? 3 : b.total >= 8 ? 2 : 1;
  return { x: at.x, y: at.y, total: b.total, readyCount: b.readyCount, urgentCount: b.urgentCount, items: b.items.slice(0, 6), tier };
}

export function extendPipelineBounds(b: { x1: number; y1: number; x2: number; y2: number }, p: PT.CompoundPipeline) {
  const inc = (pt: { x: number; y: number } | null, pad: number) => {
    if (!pt) return;
    b.x1 = Math.min(b.x1, pt.x - pad); b.x2 = Math.max(b.x2, pt.x + pad);
    b.y1 = Math.min(b.y1, pt.y - pad); b.y2 = Math.max(b.y2, pt.y + pad);
  };
  inc(p.backlogDepot, 1.9);
  inc(p.prYard, 2.2);
}

/**
 * Stand the pipeline in its sockets round the hall. Each socket is a fixed spot, so build them before the town's building
 * sites, camps and queues, which then fit around them; the district heat comes from that work, once it is known.
 */
export function deriveCompoundPipeline(opts: {
  ctx: PipelineContext;
  liveOuterR: number;
  exps: readonly Expedition[];
  nowMs: number;
  hysteresis: PT.SocketHysteresis;
}): Omit<PT.CompoundPipeline, 'districtHeat'> {
  const { ctx, liveOuterR, nowMs } = opts;
  if (ctx.f.error || !ctx.snap.founded) {
    return { mainCi: 'unknown', backlogDepot: null, prYard: null, mergeGate: null, releaseBeacon: null, scrapyard: null };
  }
  const sockR = Math.max(ctx.coreR + 1.65, liveOuterR + 0.52);
  const refMs = ctx.liveMode ? nowMs : ctx.refNow;
  const prs = ctx.liveMode ? collectAllPrs(ctx.f, refMs) : [];
  const backlog = collectBacklog(ctx.f, ctx.pf);
  const mainCi: PT.MainCiState = ctx.liveMode ? (ctx.f.pipeline?.mainCi || 'unknown') : 'unknown';
  return {
    mainCi,
    backlogDepot: buildBacklogDepot(backlog, ctx, sockR),
    prYard: buildPrYard(prs, ctx, sockR),
    mergeGate: null,
    releaseBeacon: null,
    scrapyard: null,
  };
}

/** Placement is separate from pure snapshot projection and always runs before passing work. */
export function claimCompoundPipeline(ground: GroundSpace, pipeline: Omit<PT.CompoundPipeline, 'districtHeat'>) {
  const sockets = [
    [pipeline.backlogDepot, 1.65, SOCKET_ANGLES.west],
    [pipeline.prYard, 1.85, SOCKET_ANGLES.east],
  ] as const;
  for (const [item, radius, angle] of sockets) {
    if (item) Object.assign(item, ground.place(item, radius, angle, PIPELINE_SETBACK));
  }
}
