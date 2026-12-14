import { type TownId } from './repository-bindings.js';
import { isFailedOperationState } from './activity-types.js';
/** Small projected activity overlay; no scanning, layout, or terrain work per pulse. */
import type { ExternalAgent } from './factory-types';
import { isFailedOutcome, isWaitingAgent } from './needs-you';
import type { SkinTokens } from './skin-types';
import type { WorldPulseEvent } from './layers/pipeline/types';
import type { Compound, World } from './world-types';

export type RadarKind = 'active' | 'delivery' | 'alert';
export const RADAR_FRESH_MS = 60_000;
export const DEFAULT_RADAR = { radarActive: '#baf6ff', radarDelivery: '#ffe397', radarAlert: '#ffb3a7', radarFrame: '#172b28' };

const failedState = (state?: string | null) => ['failed', 'failing', 'awaiting_input', 'needs_input'].includes(state || '');
const agentAlert = (a: ExternalAgent) => isWaitingAgent(a) || failedState(a.state);

function factoryAlert(comp: Compound) {
  const f = comp.pf;
  return Boolean(f.error || f.ownerAlerts?.length
    || f.lanes?.some(l => failedState(l.state))
    || f.operations?.workflows.some(group => isFailedOperationState(group.state)));
}

function compoundAlert(comp: Compound) {
  return factoryAlert(comp)
    || comp.extWorking.some(it => agentAlert(it.a))
    || Boolean(comp.extBench?.allIdle.some(agentAlert))
    || comp.exps.some(it => Boolean(it.e.runDetails?.waitingReason || it.e.runDetails?.hasRequest || isFailedOutcome(it.e.runDetails?.result?.status || it.e.outcome)));
}

/** Alert wins over delivery, then work. Live mode passes needsYouTowns from selectNeedsYou; replay projects the compound. */
export function classifyMinimapRadar(
  comp: Compound,
  nowMs: number,
  merged = false,
  needsYouTowns?: ReadonlySet<TownId>,
): RadarKind | null {
  const alert = needsYouTowns ? needsYouTowns.has(comp.townId) : compoundAlert(comp);
  if (alert) return 'alert';
  const at = Date.parse(comp.pf.lastDelivery || '');
  const age = (comp.epochMs ?? nowMs) - at;
  if (merged || (age >= 0 && age < RADAR_FRESH_MS)) return 'delivery';
  return comp.isWorking ? 'active' : null;
}

/** One deadline repaint removes fresh rings even when reduced motion stops ambient frames. */
export function radarExpiryDelay(world: World | null, events: WorldPulseEvent[], nowMs: number) {
  if (!world?.liveMode) return null;
  const deadlines = world.compounds.map(c => Date.parse(c.pf.lastDelivery || '') + RADAR_FRESH_MS);
  deadlines.push(...events.map(e => e.atMs + e.durationMs));
  const next = Math.min(...deadlines.filter(at => at > nowMs && at <= nowMs + RADAR_FRESH_MS));
  return Number.isFinite(next) ? next - nowMs : null;
}

function ringPath(ctx: CanvasRenderingContext2D, kind: RadarKind, x: number, y: number, r: number) {
  ctx.beginPath();
  if (kind === 'alert') {
    ctx.moveTo(x, y - r); ctx.lineTo(x + r, y); ctx.lineTo(x, y + r); ctx.lineTo(x - r, y); ctx.closePath();
  } else ctx.arc(x, y, r, 0, Math.PI * 2);
}

export function paintRadarRing(ctx: CanvasRenderingContext2D, ring: { kind: RadarKind; x: number; y: number; radius: number; seed: number }, opts: { nowMs: number; reducedMotion: boolean; dpr: number; tokens?: SkinTokens['minimap'] }) {
  const { kind, x, y, radius, seed } = ring;
  const { dpr, reducedMotion, nowMs } = opts;
  const mm = { ...DEFAULT_RADAR, ...opts.tokens };
  const period = kind === 'alert' ? 1400 : kind === 'delivery' ? 2200 : 3000;
  const phase = reducedMotion ? 0 : ((nowMs + seed * 317) % period) / period;
  const r = radius + (3 + phase * 7) * dpr;
  ctx.save();
  ctx.globalAlpha = reducedMotion ? 1 : 0.85 - phase * 0.5;
  ringPath(ctx, kind, x, y, r);
  ctx.strokeStyle = mm.radarFrame; ctx.lineWidth = 3.5 * dpr; ctx.stroke();
  ctx.strokeStyle = kind === 'alert' ? mm.radarAlert : kind === 'delivery' ? mm.radarDelivery : mm.radarActive;
  ctx.lineWidth = 1.5 * dpr; ctx.stroke();
  if (kind === 'delivery') { ringPath(ctx, kind, x, y, r + 3 * dpr); ctx.stroke(); }
  ctx.restore();
}
