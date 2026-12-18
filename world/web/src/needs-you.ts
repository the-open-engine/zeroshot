/** Only current requests belong on the live map. Past outcomes stay in history. */
import { factoryLabel } from './factory-types.js';
import { parentTownIdOf, townIdOf, type TownId } from './repository-bindings.js';
import type { Expedition, ExternalAgent, Factory } from './factory-types';
import { workTitle, type RunDetails } from './run-details';
import { parseTsMs } from './time';
import type { AppState } from './world-types';

export type TownAttentionState = 'needs-you' | 'ready' | 'calm';

export interface NeedsYouItem {
  id: string;
  title: string;
  reason: string;
  repo: string;
  townId: TownId;
  atMs: number;
  selection:
    | { kind: 'external'; agentId: string; agent: ExternalAgent; townId?: TownId }
    | { kind: 'expedition'; exp: Expedition };
}

export function isLiveAgent(agent: ExternalAgent) {
  return agent.live !== false && !agent.ended && !agent.endedAt && agent.endedMs == null;
}

export function isWaitingAgent(agent: ExternalAgent) {
  return (agent.state === 'awaiting_input' || agent.state === 'needs_input') && isLiveAgent(agent);
}

export function isFailedOutcome(status?: string | null) {
  return /^(failed|error|errored|abandoned)$/i.test(status || '');
}

export function runHasEnded(e: Expedition) {
  const d = e.runDetails;
  return Boolean(e.ended || e.endedAt || e.endedMs != null || d?.endedAt != null || d?.result
    || d?.phase === 'finished' || /^(finished|failed|error|errored|abandoned|cancelled|canceled|stopped|expired|succeeded|success|completed|passed)$/i.test(e.outcome || e.state || ''));
}

function questionText(details: RunDetails) {
  if (details.phase === 'running' || details.suspensionReason === 'request') return details.waitingReason?.trim();
}

/** Hosted queue reasons describe scheduling. Only a request calls for a reply. */
export function runRequest(e: Expedition): string {
  const d = e.runDetails;
  if (!d || runHasEnded(e) || d.phase === 'stopping') return '';
  const question = questionText(d);
  if (d.hasRequest || d.suspensionReason === 'request') return question || 'Waiting for your reply';
  return question || '';
}

function agentTitle(agent: ExternalAgent) {
  return agent.title || agent.label || agent.harness || 'Agent';
}

function repoLabel(factories: Factory[], townId: TownId, fallback?: string) {
  const match = townId !== '' && factories.find(f => townIdOf(f) === townId);
  return (match && factoryLabel(match)) || fallback || '';
}

function waitingAgents(state: AppState) {
  const items: NeedsYouItem[] = [];
  for (const agent of state.externalAgents || []) {
    if (!isWaitingAgent(agent)) continue;
    const townId = parentTownIdOf(state.factories, agent);
    items.push({
      id: `wait:agent:${agent.id}`,
      title: agentTitle(agent),
      reason: agent.action?.trim() || 'Waiting for your reply',
      repo: repoLabel(state.factories, townId, agent.attachedTo),
      townId,
      atMs: parseTsMs(agent.lastActive ?? agent.startedAt) ?? 0,
      selection: { kind: 'external', agentId: agent.id, agent, townId: townId || undefined },
    });
  }
  return items;
}

export function selectNeedsYou(state: AppState): NeedsYouItem[] {
  if (!state.tlLive) return [];
  const items = waitingAgents(state);
  for (const exp of state.expeditions || []) {
    const reason = runRequest(exp);
    if (!reason) continue;
    const townId = parentTownIdOf(state.factories, exp);
    items.push({
      id: `wait:run:${exp.run}`,
      title: workTitle(exp),
      reason,
      repo: repoLabel(state.factories, townId, exp.attachedTo || exp.repoName),
      townId,
      atMs: parseTsMs(exp.stepStarted ?? exp.started) ?? 0,
      selection: { kind: 'expedition', exp },
    });
  }
  return items.sort((a, b) => b.atMs - a.atMs);
}

function readyForReview(agent: ExternalAgent) {
  return agent.unread && agent.state !== 'working' && agent.outcomes?.at(-1)?.kind !== 'failed';
}

export function townAttention(state: AppState, townId: TownId): TownAttentionState {
  if (!state.tlLive) return 'calm';
  const here = (item: ExternalAgent | Expedition) => parentTownIdOf(state.factories, item) === townId;
  if (state.externalAgents.some(a => isWaitingAgent(a) && here(a))) return 'needs-you';
  if (state.expeditions.some(e => runRequest(e) && here(e))) return 'needs-you';
  const ready = state.externalAgents.some(a => readyForReview(a) && here(a));
  return ready ? 'ready' : 'calm';
}
