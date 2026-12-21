/** Agent and bench labels. Routine activity appears on selection or in All. */
import type { TownId } from '../repository-bindings';
import type { AppState, Compound } from '../world-types';
import { esc } from '../format';
import { LABEL_CONFIG } from '../constants';
import { toScreen } from '../iso-primitives';
import { viewRefNow } from '../timeline-state';
import { isAllLabels, lockedFocusTownId } from '../village-labels';
import { activityLabelVisible, isPinnedMatch, type LabelContext } from './context';
import { agentOutcome } from '../agent-outcomes';
import { agentPill, benchPillText } from '../agent-words/pill';
import { liveAgentPose } from '../agent-motion';
import { resolveCompoundAgentPoses } from '../render-agent-choreography';

function benchIdleCaption(total: number, unread: number, failed: number) {
  const parts: string[] = [];
  if (failed) parts.push(`${failed} failed`);
  if (unread > failed) parts.push(`${unread - failed} done`);
  if (total > unread) parts.push(`${total - unread} idle`);
  return parts.join(' · ');
}

/** A seated agent's word: `Done`, `Failed` or `Idle`. Outcomes are a live sample, so replay says only `Idle`. */
function benchWord(ctx: LabelContext, a: Compound['extWorking'][number]['a']) {
  return ctx.state.tlLive ? benchPillText(a) : 'Idle';
}

function agentLabelHtml(word: string) {
  return `<span class="sub">${esc(word)}</span>`;
}

function benchFailures(ctx: LabelContext, agents: Compound['extWorking'][number]['a'][]) {
  return ctx.state.tlLive ? agents.filter(a => agentOutcome(a)?.kind === 'failed').length : 0;
}

function addPinnedBenchLabel(ctx: LabelContext, townId: TownId, seat: NonNullable<Compound['extBench']>['seats'][number]) {
  const a = seat.a, at = liveAgentPose(ctx.state, a.id) ?? seat;
  const [sx, sy] = toScreen(ctx.cam, at.x, at.y, 24);
  const word = benchWord(ctx, a);
  ctx.add({
    id: `extb-p-${townId}`,
    html: agentLabelHtml(word),
    cls: `wl wl-ext idle${word === 'Failed' ? ' failed' : ''}`, x: sx, y: sy, prio: LABEL_CONFIG.prio.pinned,
    selection: { kind: 'external', agentId: a.id, townId },
    onclick: () => ctx.actions.openInspect({ kind: 'external', agentId: a.id, townId }),
  });
}

function collectExternalBenchLabel(ctx: LabelContext, comp: Compound, tier: number) {
  const bench = comp.extBench;
  if (!bench) return;
  const { townId } = comp;
  const pinnedSeat = bench.seats.find(s => isPinnedMatch(ctx.state, o => o.kind === 'external' && o.agentId === s.a.id));
  if (pinnedSeat) addPinnedBenchLabel(ctx, townId, pinnedSeat);
  if (!isAllLabels(ctx.state)) return;
  collectOutcomeLabels(ctx, comp, tier, pinnedSeat?.a.id);
  if (!pinnedSeat && (lockedFocusTownId(ctx.state, ctx.cam) === townId || tier >= 2)) {
    const [bx2, by2] = toScreen(ctx.cam, bench.x, bench.y, 22);
    const unread = bench.allIdle.filter(a => a.unread).length;
    const failed = benchFailures(ctx, bench.allIdle);
    ctx.add({
      id: `extb-${townId}`, html: `<span class="sub">${benchIdleCaption(bench.allIdle.length, Math.max(unread, failed), failed)}</span>`,
      cls: `wl wl-ext idle${unread > 0 ? ' has-unread' : ''}`, x: bx2, y: by2, prio: unread > 0 ? LABEL_CONFIG.prio.active - 8 : LABEL_CONFIG.prio.detail,
      onclick: () => ctx.actions.openInspect({ kind: 'factory', townId }),
    });
  }
}

function collectOutcomeLabels(ctx: LabelContext, comp: Compound, tier: number, pinnedId?: string) {
  if (!ctx.state.tlLive || tier < 1) return;
  for (const seat of comp.extBench?.seats || []) {
    const a = seat.a;
    if (a.id === pinnedId || !agentOutcome(a)) continue;
    const at = liveAgentPose(ctx.state, a.id) ?? seat;
    const [x, y] = toScreen(ctx.cam, at.x, at.y, 26);
    const word = benchPillText(a);
    ctx.add({
      id: `outcome-${a.id}`, html: agentLabelHtml(word),
      cls: `wl wl-ext idle has-outcome${word === 'Failed' ? ' failed' : ''}`, x, y, prio: LABEL_CONFIG.prio.active,
      selection: { kind: 'external', agentId: a.id, townId: comp.townId },
      onclick: () => ctx.actions.openInspect({ kind: 'external', agentId: a.id, townId: comp.townId }),
    });
  }
}

export function collectExternalLabels(ctx: LabelContext, comp: Compound, tier: number, indoorOnly = false) {
  const { townId } = comp;
  const refNow = viewRefNow(ctx.state, Date.now());
  // Below detail zoom, verbs alone, so several agents at one folder never stack into walls of text.
  const compact = !indoorOnly && tier < 2;
  // The same slots the agents are drawn in, so a label stands over its own agent among several at one file.
  resolveCompoundAgentPoses(comp, ctx.state.villageFrames?.get(townId)).forEach(({ item, pose }) => {
    const a = item.a;
    const pinned = isPinnedMatch(ctx.state, o => o.kind === 'external' && o.agentId === a.id);
    if (!activityLabelVisible(ctx.state, tier, pinned)) return;
    if (indoorOnly && !pose.onFile) return;
    const at = liveAgentPose(ctx.state, a.id) ?? pose;
    const [ex, ey] = toScreen(ctx.cam, at.x, at.y, indoorOnly ? 26 : 35);
    const pill = agentPill(a, { compact, refNow, posture: pose.posture, filePath: pose.filePath });
    ctx.add({
      id: `ext-${townId}-${encodeURIComponent(a.id)}`,
      html: agentLabelHtml(pill.text),
      cls: `wl wl-ext${pill.tone === 'live' ? '' : ` ${pill.tone}`}`, x: ex, y: ey,
      prio: pinned ? LABEL_CONFIG.prio.pinned : pill.tone === 'live' ? LABEL_CONFIG.prio.active - 4 : LABEL_CONFIG.prio.active,
      selection: { kind: 'external', agentId: a.id, townId },
      onclick: () => ctx.actions.openInspect({ kind: 'external', agentId: a.id, townId }),
      rec: { kind: 'badge', title: pill.text },
    });
  });
  if (!indoorOnly) collectExternalBenchLabel(ctx, comp, tier);
}
