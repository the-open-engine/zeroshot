import type { TownId } from '../../repository-bindings.js';
import { intake, issueClaims } from './claims';
import { milestoneKey, repoEffectKey } from '../../build-lifecycle';
/** Pure snapshot-diff micro-event bus and merge-gate hysteresis. */
import { observedCommits, feedbackSignals, type FeedbackSignal } from './signals';
import type { AppState, Compound } from '../../world-types';
import type { MainCiState, SocketHysteresis, WorldPulseEvent } from './types';

const MERGE_COOLDOWN_MS = 10 * 60_000;
const MERGE_PULSE_MS = 3_200;
const MAX_SEEN_RESULTS = 512;

interface RepoMemory {
  lastCommits: number;
  lastHead?: string;
  historyReady: boolean;
  refMs: number;
  liveFloorMs: number;
  seenResults: Map<string, number>;
  signals: Map<string, FeedbackSignal>;
  milestones: Map<string, { x: number; y: number }>;
  lastMainCi: MainCiState;
  lastPrs: Set<number>;
  lastMq: Set<number>;
  intake: ReturnType<typeof intake>;
  lastMergeAtMs: number;
}

interface EventLedger {
  repos: Map<string, RepoMemory>;
  events: WorldPulseEvent[];
  seq: number;
  live?: boolean;
  epoch?: number | null;
}

const LEDGERS = new WeakMap<AppState, EventLedger>();

function ledgerFor(state: AppState): EventLedger {
  let ledger = LEDGERS.get(state);
  if (!ledger) {
    ledger = { repos: new Map(), events: [], seq: 0 };
    LEDGERS.set(state, ledger);
  }
  return ledger;
}

export function getSocketHysteresis(
  state: AppState,
  repoKey: TownId,
  nowMs: number,
  currentMq: number[] = [],
  currentPrs: number[] = [],
): SocketHysteresis {
  const mem = LEDGERS.get(state)?.repos.get(repoKey);
  if (!mem) return { mergeGateCooling: false, recentMergePulse: 0 };
  const mqSet = new Set(currentMq);
  const prSet = new Set(currentPrs);
  const justMerged = [...mem.lastMq].some((n) => !mqSet.has(n) && !prSet.has(n));
  const mergeAt = justMerged ? nowMs : mem.lastMergeAtMs;
  if (!mergeAt) return { mergeGateCooling: false, recentMergePulse: 0 };
  const elapsed = nowMs - mergeAt;
  return {
    mergeGateCooling: elapsed >= 0 && elapsed < MERGE_COOLDOWN_MS,
    recentMergePulse: elapsed >= 0 && elapsed < MERGE_PULSE_MS ? 1 - elapsed / MERGE_PULSE_MS : 0,
  };
}

function pushEvent(ledger: EventLedger, ev: Omit<WorldPulseEvent, 'id'>) {
  ledger.seq += 1;
  ledger.events.push({ ...ev, id: `pe:${ledger.seq}` });
  if (ledger.events.length > 24) ledger.events.splice(0, ledger.events.length - 24);
}

function diffPrAndQueueArrivals(ledger: EventLedger, comp: Compound, mem: RepoMemory, nowMs: number) {
  const yard = comp.pipeline?.prYard;
  for (const pr of yard?.bays || []) {
    if (mem.lastPrs.has(pr.number)) continue;
    pushEvent(ledger, {
      townId: comp.townId, repoKey: repoEffectKey(comp), kind: 'pr', text: `PR #${pr.number}`, tone: 'cyan',
      color: pr.ribbonColor || '#38bdf8',
      x: yard!.x, y: yard!.y, z: 28, atMs: nowMs, durationMs: 2_400,
    });
  }
  const mqEntries = comp.liveMode ? (comp.f.pipeline?.mergeQueue || []) : [];
  for (const entry of mqEntries) {
    if (mem.lastMq.has(entry.prNumber)) continue;
    pushEvent(ledger, {
      townId: comp.townId, repoKey: repoEffectKey(comp), kind: 'queue', text: `Queued #${entry.prNumber}`, tone: 'ok',
      color: '#4ade80',
      x: comp.cx, y: comp.cy, z: 30, atMs: nowMs, durationMs: 2_400,
    });
  }
}

function diffMergeQueueEvents(ledger: EventLedger, comp: Compound, mem: RepoMemory, nowMs: number) {
  diffPrAndQueueArrivals(ledger, comp, mem, nowMs);
  const mqNow = new Set((comp.liveMode ? (comp.f.pipeline?.mergeQueue || []) : []).map((e) => e.prNumber));
  const prNow = new Set((comp.pipeline?.prYard?.bays || []).map((p) => p.number));
  const pos = { x: comp.cx, y: comp.cy };
  for (const prevPr of mem.lastMq) {
    if (mqNow.has(prevPr)) continue;
    const evicted = prNow.has(prevPr);
    if (!evicted) mem.lastMergeAtMs = nowMs;
    pushEvent(ledger, {
      townId: comp.townId, repoKey: repoEffectKey(comp), kind: evicted ? 'evict' : 'merge',
      text: evicted ? `Evicted #${prevPr}` : `Merged #${prevPr}`,
      tone: evicted ? 'bad' : 'gold',
      x: pos.x, y: pos.y, z: 32, atMs: nowMs, durationMs: 2_600,
    });
  }
  mem.lastPrs = prNow;
  mem.lastMq = mqNow;
}

function diffCommits(ledger: EventLedger, comp: Compound, mem: RepoMemory, nowMs: number) {
  const count = observedCommits(comp);
  const head = comp.liveMode ? comp.f.settlement?.head : undefined;
  const newHead = head && mem.lastHead && head !== mem.lastHead;
  if ((count > mem.lastCommits || newHead) && mem.historyReady && comp.f.settlement?.historyComplete !== false) {
    pushEvent(ledger, {
      townId: comp.townId, repoKey: repoEffectKey(comp), kind: 'commit', text: 'Commit landed', tone: 'ok',
      x: comp.cx, y: comp.cy, z: (comp.peakZ || 40) + 14, atMs: nowMs, durationMs: 2200,
    });
  }
  mem.lastCommits = count;
  mem.lastHead = head;
  mem.historyReady = comp.f.settlement?.historyComplete !== false;
}

function diffMainCi(ledger: EventLedger, comp: Compound, mem: RepoMemory, nowMs: number) {
  const now = comp.pipeline?.mainCi || 'unknown';
  if ((now === 'passing' || now === 'failing') && now !== mem.lastMainCi) {
    const ok = now === 'passing';
    pushEvent(ledger, {
      townId: comp.townId, repoKey: repoEffectKey(comp), kind: 'ci', text: ok ? 'main GREEN' : 'main RED', tone: ok ? 'ok' : 'bad',
      x: comp.cx, y: comp.cy, z: (comp.peakZ || 44) + 22, atMs: nowMs, durationMs: 2_800,
    });
  }
  mem.lastMainCi = now;
}

function initialRepoMemory(comp: Compound, nowMs: number): RepoMemory {
  const p = comp.pipeline;
  return {
    lastCommits: observedCommits(comp),
    historyReady: comp.f.settlement?.historyComplete !== false,
    refMs: comp.epochMs ?? nowMs,
    liveFloorMs: nowMs,
    seenResults: new Map(),
    lastHead: comp.f.settlement?.head,
    signals: feedbackSignals(comp, nowMs),
    milestones: new Map(comp.epics.map(ep => [milestoneKey(ep), { x: ep.x, y: ep.y }])),
    lastMainCi: p?.mainCi || 'unknown',
    lastPrs: new Set((p?.prYard?.bays || []).map((b) => b.number)),
    lastMq: new Set((comp.liveMode ? (comp.f.pipeline?.mergeQueue || []) : []).map((e) => e.prNumber)),
    intake: intake(comp),
    lastMergeAtMs: 0,
  };
}

/** Bad outcomes and core stalls must not lose their display slot to a celebration. */
export function pulsePriority(signal: Pick<WorldPulseEvent, 'tone' | 'kind'>) {
  if (signal.tone === 'bad') return 2;
  return signal.kind === 'stall' ? 1 : 0;
}

function newSignal(mem: RepoMemory, key: string, signal: FeedbackSignal, live: boolean) {
  if (mem.signals.has(key)) return false;
  const at = signal.occurredAtMs;
  if (at == null) return true;
  if (!live) return at > mem.refMs;
  return at > mem.liveFloorMs && !mem.seenResults.has(key);
}

/** Keep live discovery separate from replay crossings, including results temporarily absent from a snapshot. */
function rememberResults(mem: RepoMemory, signals: Map<string, FeedbackSignal>) {
  for (const [key, signal] of signals) {
    const at = signal.occurredAtMs;
    if (at != null && at > mem.liveFloorMs) mem.seenResults.set(key, at);
  }
  if (mem.seenResults.size <= MAX_SEEN_RESULTS) return;
  const oldest = [...mem.seenResults].sort((a, b) => a[1] - b[1]);
  const remove = oldest.slice(0, oldest.length - MAX_SEEN_RESULTS);
  for (const [key, at] of remove) {
    mem.seenResults.delete(key);
    mem.liveFloorMs = Math.max(mem.liveFloorMs, at);
  }
}

function diffFeedback(ledger: EventLedger, comp: Compound, mem: RepoMemory, nowMs: number) {
  const signals = feedbackSignals(comp, nowMs);
  const kinds = new Set<string>();
  const prioritized = [...signals].sort((a, b) => pulsePriority(b[1]) - pulsePriority(a[1]));
  for (const [key, signal] of prioritized) {
    if (!newSignal(mem, key, signal, comp.liveMode) || kinds.has(signal.kind)) continue;
    kinds.add(signal.kind);
    const anchor = mem.milestones.get(key);
    pushEvent(ledger, { ...signal, ...anchor, townId: comp.townId, repoKey: repoEffectKey(comp), atMs: nowMs, durationMs: 2800 });
  }
  if (comp.liveMode) rememberResults(mem, signals);
  mem.signals = signals;
  mem.refMs = comp.epochMs ?? nowMs;
  mem.milestones = new Map(comp.epics.map(ep => [milestoneKey(ep), { x: ep.x, y: ep.y }]));
}

function diffRepoEvents(ledger: EventLedger, comp: Compound, mem: RepoMemory, nowMs: number) {
  diffCommits(ledger, comp, mem, nowMs);
  diffFeedback(ledger, comp, mem, nowMs);
  diffMergeQueueEvents(ledger, comp, mem, nowMs);
  diffMainCi(ledger, comp, mem, nowMs);
  const next = intake(comp);
  const claims = issueClaims(comp, mem.intake, next);
  for (const claim of claims) {
    pushEvent(ledger, { ...claim, townId: comp.townId, repoKey: repoEffectKey(comp), kind: 'claim', tone: 'warn', atMs: nowMs });
  }
  if (!claims.length && mem.intake.total > next.total && comp.pipeline?.backlogDepot) {
    pushEvent(ledger, {
      townId: comp.townId, repoKey: repoEffectKey(comp), kind: 'claim', text: 'Claimed issue', tone: 'warn',
      x: comp.pipeline.backlogDepot.x, y: comp.pipeline.backlogDepot.y, z: 26, atMs: nowMs, durationMs: 2_400,
    });
  }
  mem.intake = next;
}

function resetEventClock(ledger: EventLedger, live: boolean, epoch: number | null) {
  if (ledger.live !== live || (epoch != null && ledger.epoch != null && epoch < ledger.epoch)) {
    ledger.repos.clear();
    ledger.events = [];
  }
  ledger.live = live;
  ledger.epoch = epoch;
}

function retainVisibleEvents(ledger: EventLedger, compounds: Compound[], nowMs: number) {
  const byKey = new Map(compounds.map(c => [repoEffectKey(c), c.townId]));
  ledger.events = ledger.events.filter(e => {
    const townId = e.repoKey ? byKey.get(e.repoKey) : e.townId;
    if (townId == null || nowMs - e.atMs >= e.durationMs) return false;
    e.townId = townId;
    return true;
  });
}

export function observePipelineWorld(state: AppState, compounds: Compound[], liveMode: boolean, nowMs: number) {
  const ledger = ledgerFor(state);
  const epoch = compounds[0]?.epochMs ?? null;
  resetEventClock(ledger, liveMode, epoch);
  const keys = new Set(compounds.map(comp => repoEffectKey(comp)));
  for (const key of ledger.repos.keys()) if (!keys.has(key)) ledger.repos.delete(key);
  for (const comp of compounds) {
    if (!comp.snap.founded || comp.f.error) continue;
    const key = repoEffectKey(comp);
    const existing = ledger.repos.get(key);
    if (!existing) ledger.repos.set(key, initialRepoMemory(comp, nowMs));
    else diffRepoEvents(ledger, comp, existing, nowMs);
  }
  retainVisibleEvents(ledger, compounds, nowMs);
}

export function activePulseEvents(state: AppState, nowMs: number): WorldPulseEvent[] {
  const ledger = LEDGERS.get(state);
  if (!ledger) return [];
  return ledger.events.filter((e) => nowMs - e.atMs >= 0 && nowMs - e.atMs < e.durationMs);
}

/** Seed a live pulse event explicitly (used by tests and demo fixtures). */
export function emitPulseEvent(state: AppState, ev: Omit<WorldPulseEvent, 'id'>) {
  pushEvent(ledgerFor(state), ev);
}
