/** Pinned or detailed run activity at a work site or expedition camp. */
import type { Compound } from '../world-types';
import { esc, short } from '../format';
import { LABEL_CONFIG } from '../constants';
import { toScreen } from '../iso-primitives';
import { activityLabelVisible, isPinnedMatch, type LabelContext } from './context';
import { branchLabel } from '../branch-labels';
import { badgeHtml } from '../agent-badges';
import { runRequest } from '../needs-you.js';
import { expeditionStageSummary, siteStageSummary } from '../zeroshot-stages.js';

function stageMetaHtml(summary: ReturnType<typeof siteStageSummary>) {
  const step = summary.stageCount > 1 ? `<span class="sub">${summary.stageIndex + 1}/${summary.stageCount}</span>` : '';
  const rt = summary.loopIter >= 2 ? `<span class="rt" title="Repair loop ${summary.loopIter}"><svg class="rt-loop" viewBox="0 0 10 10" aria-hidden="true"><path d="M8.2 5.6A3.3 3.3 0 1 1 7 2.4"/><path d="M7.6 .6v2.4H5.2"/></svg>${summary.loopIter}</span>` : '';
  return `${step}${rt}`;
}

export function collectCompoundSitesAndExps(ctx: LabelContext, comp: Compound, tier: number) {
  const { townId } = comp;
  const { prio: P_ } = LABEL_CONFIG;
  comp.sites.forEach(site => {
    const pinned = isPinnedMatch(ctx.state, o => (o.kind === 'site' || o.kind === 'worker') && o.townId === townId && o.k === site.k);
    if (!activityLabelVisible(ctx.state, tier, pinned)) return;
    const [sx, sy] = toScreen(ctx.cam, site.x, site.y, 66);
    const summary = siteStageSummary(site);
    const stateCls = summary.isQuiet ? ' quiet' : summary.repairing ? ' repairing' : '';
    ctx.add({
      id: `st-${townId}-${site.k}`, html: `${esc(site.stepLabel)}${stageMetaHtml(summary)}${branchLabel(site.l)}${badgeHtml(site.l)}`,
      cls: `wl wl-site${stateCls}`, x: sx, y: sy, prio: pinned ? P_.pinned : P_.active,
      selection: { kind: 'site', townId, k: site.k },
      onclick: () => ctx.actions.openInspect({ kind: 'site', townId, k: site.k }),
      rec: { kind: 'badge', title: site.stepLabel + (site.loopIter >= 2 ? ` ↻${site.loopIter}` : '') },
    });
  });
  comp.expeditionCamps.forEach((item, ei) => {
    const pinned = isPinnedMatch(ctx.state, o => o.kind === 'expedition' && o.exp?.run === item.e.run);
    if (!activityLabelVisible(ctx.state, tier, pinned)) return;
    const [ex, ey] = toScreen(ctx.cam, item.x, item.y, runRequest(item.e) ? 80 : 56); // above a waiting wagon's pennant
    const summary = expeditionStageSummary(item.e);
    const cap = runRequest(item.e) ? 'Waiting for you' : summary.pips.some(p => p.status === 'active' && p.kind === 'verifier') ? 'Reviewing' : short(item.e.step || item.e.title, 24);
    const stateCls = summary.isQuiet ? ' quiet' : summary.repairing ? ' repairing' : '';
    ctx.add({
      id: `ex-${townId}-${ei}`, html: `${esc(cap)}${stageMetaHtml(summary)}${branchLabel(item.e)}${badgeHtml(item.e)}`, cls: `wl wl-site${stateCls}`, x: ex, y: ey,
      prio: pinned ? P_.pinned : P_.active,
      selection: { kind: 'expedition', exp: item.e },
      onclick: () => ctx.actions.openInspect({ kind: 'expedition', exp: item.e }),
      rec: { kind: 'badge', title: cap },
    });
  });
}
