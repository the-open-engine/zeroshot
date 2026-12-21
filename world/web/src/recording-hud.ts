/** Canvas recording overlay. Optional tokens inherit safe defaults for older drop-in skins. */
import { factoryLabel } from './factory-types.js';
import { factoryById } from './repository-bindings.js';
import { stepsStateAt } from './projection';
import type { Expedition } from './factory-types';
import type { Camera } from './camera';
import type { AppState } from './world-types';
import { drawCanvasRoundedRect } from './iso-primitives';
import { fmtDate, fmtEpochLabel } from './time';
import { replayEpoch, timelineSpan } from './timeline-state';
import { releaseLabel } from './release-replay';

export const RECORDING_HUD_DEFAULTS = {
  hudBg: 'rgba(250,247,241,.94)', hudBorder: 'rgba(23,20,17,.17)',
  hudInk: '#171411', hudMuted: '#6f675a', hudTrack: 'rgba(23,20,17,.12)', hudAccent: '#c2240c',
  hudAdded: '#2d6e44',
  hudFont: '"Spline Sans", -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif',
};

export function recordingHudTokens(tokens: Readonly<Record<string, string>> = {}) {
  return { ...RECORDING_HUD_DEFAULTS, ...tokens };
}

/** Replay step spans are authoritative; current executions must never leak into historical counts. */
function expeditionWorkers(e: Expedition, epoch: number | null) {
  if (epoch != null && e.steps?.length) return stepsStateAt(e.steps, epoch).active.size;
  if (epoch == null && e.executions) return e.executions.length;
  if (e.step) return e.step.split(' + ').filter(Boolean).length;
  return e.crew?.filter(member => member.active !== false).length ?? 1;
}

/** Counts the actors and founded settlements in the current, already-projected map. */
export function recordingCounters(state: AppState) {
  const towns = (state.world?.compounds || []).filter(c => c.snap.founded);
  const agents = towns.reduce((n, c) => n + c.extWorking.length
    + c.sites.reduce((sum, site) => sum + site.activeMembers.length, 0)
    + c.exps.reduce((sum, exp) => sum + expeditionWorkers(exp.e, state.world!.epochMs), 0), 0);
  const loc = towns.reduce((n, c) => n + c.snap.totalLoc, 0);
  const repoWord = towns.length === 1 ? 'repo' : 'repos';
  const agentWord = agents === 1 ? 'agent' : 'agents';
  return `${towns.length} ${repoWord} · ${agents} ${agentWord} · ${loc.toLocaleString('en-US')} LOC`;
}

function hudCaption(state: AppState) {
  const span = timelineSpan(state);
  if (!span) return null;
  const ep = state.tlLive ? span.fullMaxT : replayEpoch(state, span)!;
  const scopeName = state.releaseReplay ? releaseLabel(state.releaseReplay) : factoryLabel(factoryById(state.factories, state.focusTownId)) || null;
  const dateStr = (span.maxT - span.minT) <= 2 * 86400000 ? fmtEpochLabel(ep, span) : fmtDate(ep);
  return { scopeName, dateStr };
}

/** Use the same geometry for video layout and painting, independent of the browser window. */
export function datePanel(c: CanvasRenderingContext2D, state: AppState, cam: Camera) {
  if (state.shot?.hud?.date === false) return;
  const tok = recordingHudTokens(state.activeSkin?.tokens?.recording);
  if (state.shot?.hud?.accent) tok.hudAccent = state.shot.hud.accent;
  const caption = hudCaption(state);
  if (!caption) return;
  const { scopeName, dateStr } = caption;
  const prog = Math.max(0, Math.min(1, (state.tlFrac - state.tlIn) / Math.max(0.001, state.tlOut - state.tlIn)));
  // Keep the progress rail and label exclusion box fixed as the date and counts change.
  const dateWidth = 128;
  const countersWidth = state.recCounters ? 224 : 0;
  c.font = `500 12px ${tok.hudFont}`;
  const sW = scopeName ? Math.min(c.measureText(scopeName + ' · ').width, Math.max(0, cam.w - dateWidth - 64)) : 0;
  const counters = state.recCounters ? recordingCounters(state) : '';
  const hw = Math.min(cam.w - 36, Math.max(sW + dateWidth, countersWidth) + 28);
  const hx = cam.w - hw - 18;
  const height = counters ? 53 : 34;
  const hy = cam.h - height - 18;
  return { hx, hy, hw, height, tok, scopeName, dateStr, sW, counters, prog };
}

export function drawTimelapseHud(c: CanvasRenderingContext2D, state: AppState, cam: Camera) {
  const date = datePanel(c, state, cam);
  if (!date) return;
  const { hx, hy, hw, height, tok, scopeName, dateStr, sW, counters, prog } = date;
  drawCanvasRoundedRect(c, { x: hx, y: hy, w: hw, h: height, r: 7 });
  c.fillStyle = tok.hudBg; c.fill();
  c.strokeStyle = tok.hudBorder; c.lineWidth = 1; c.stroke();
  let tx = hx + 14;
  if (scopeName) {
    c.font = `500 12px ${tok.hudFont}`;
    c.fillStyle = tok.hudMuted; c.fillText(scopeName + ' · ', tx, hy + 14.5, sW); tx += sW;
  }
  c.font = `600 13px ${tok.hudFont}`;
  c.fillStyle = tok.hudInk; c.fillText(dateStr, tx, hy + 14.5, Math.max(1, hw - 28 - sW));
  const bx = hx + 14;
  if (counters) {
    c.font = `500 12px ${tok.hudFont}`; c.fillStyle = tok.hudMuted;
    c.fillText(counters, hx + 14, hy + 33, hw - 28);
  }
  const by = hy + height - 7.5;
  const bw = hw - 28;
  drawCanvasRoundedRect(c, { x: bx, y: by, w: bw, h: 2.5, r: 1.5 });
  c.fillStyle = tok.hudTrack; c.fill();
  if (prog > 0.005) {
    drawCanvasRoundedRect(c, { x: bx, y: by, w: Math.max(4, bw * prog), h: 2.5, r: 1.5 });
    c.fillStyle = tok.hudAccent; c.fill();
  }
}
