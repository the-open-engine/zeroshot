/** Segmented Zeroshot stage pips (worker squares, verifier diamonds, active/repair/quiet states). */
import { TONE } from './constants.js';
import type { StagePip, StageSummary } from './zeroshot-stages.js';

export type PipTheme = 'world' | 'orbital' | 'blueprint';

const THEME_PALETTE: Record<PipTheme, { bg: string; border: string; done: string; active: string; verify: string; repair: string; pending: string }> = {
  world: {
    bg: 'rgba(24,22,19,.86)', border: 'rgba(245,236,216,.24)',
    done: '#2ca96a', active: '#4ade80', verify: '#38bdf8', repair: '#38d9f5', pending: 'rgba(218,210,194,.32)',
  },
  orbital: {
    bg: 'rgba(10,16,26,.88)', border: 'rgba(98,240,255,.35)',
    done: '#38e089', active: '#62f0ff', verify: '#62f0ff', repair: '#f5b638', pending: 'rgba(148,184,212,.28)',
  },
  blueprint: {
    bg: 'rgba(10,25,46,.92)', border: 'rgba(86,204,255,.55)',
    done: '#4ae89a', active: '#56ccff', verify: '#56ccff', repair: '#ffc44a', pending: 'rgba(130,206,255,.28)',
  },
};

function pipFill(pip: StagePip, pal: typeof THEME_PALETTE[PipTheme], repairing: boolean) {
  if (pip.status === 'rejected') return TONE.bad;
  if (pip.status === 'quiet') return TONE.warn;
  if (pip.status === 'done') return pal.done;
  if (pip.status === 'pending') return 'transparent';
  if (repairing) return pal.repair;
  return pip.kind === 'verifier' ? pal.verify : pal.active;
}

function drawPipShape(ctx: CanvasRenderingContext2D, x: number, y: number, kind: StagePip['kind'], r: number) {
  ctx.beginPath();
  if (kind === 'verifier') {
    ctx.moveTo(x, y - r - 0.6);
    ctx.lineTo(x + r + 0.6, y);
    ctx.lineTo(x, y + r + 0.6);
    ctx.lineTo(x - r - 0.6, y);
    ctx.closePath();
  } else {
    ctx.roundRect(x - r, y - r, r * 2, r * 2, 1.2);
  }
}

function drawSinglePip(
  ctx: CanvasRenderingContext2D,
  pip: StagePip,
  pos: { x: number; y: number; pulse: number },
  opts: { pal: typeof THEME_PALETTE[PipTheme]; repairing: boolean },
) {
  const { pal, repairing } = opts;
  const fill = pipFill(pip, pal, repairing);
  const r = pip.status === 'active' || pip.status === 'quiet' ? 2.8 + pos.pulse * 0.45 : 2.4;
  if (pip.status === 'active' || pip.status === 'quiet') {
    ctx.save();
    ctx.globalAlpha *= 0.34 + pos.pulse * 0.22;
    ctx.fillStyle = fill;
    drawPipShape(ctx, pos.x, pos.y, pip.kind, r + 1.4); ctx.fill();
    ctx.restore();
  }
  drawPipShape(ctx, pos.x, pos.y, pip.kind, r);
  if (pip.status === 'pending') {
    ctx.strokeStyle = pal.pending;
    ctx.lineWidth = 1;
    ctx.stroke();
    return;
  }
  ctx.fillStyle = fill;
  ctx.fill();
  if (pip.harnessColor) {
    ctx.strokeStyle = pip.harnessColor;
    ctx.lineWidth = 1;
    ctx.stroke();
  }
  if (pip.status === 'rejected') {
    // A cross remains legible without interpreting the rejection fill color.
    ctx.strokeStyle = '#fff';
    ctx.lineWidth = 1.2;
    ctx.beginPath();
    ctx.moveTo(pos.x - 1.5, pos.y - 1.5); ctx.lineTo(pos.x + 1.5, pos.y + 1.5);
    ctx.moveTo(pos.x + 1.5, pos.y - 1.5); ctx.lineTo(pos.x - 1.5, pos.y + 1.5);
    ctx.stroke();
  }
}

/** A drawn return arrow and the iteration count. A typed ↻ falls back to a missing-glyph box in
 * fonts without it. */
function drawLoopTag(ctx: CanvasRenderingContext2D, rightX: number, y: number, summary: StageSummary, pal: typeof THEME_PALETTE[PipTheme]) {
  if (summary.loopIter < 2) return;
  const color = summary.isQuiet ? TONE.warn : pal.repair;
  const count = String(summary.loopIter);
  ctx.fillStyle = color;
  ctx.strokeStyle = color;
  ctx.font = '700 8px ui-monospace, SFMono-Regular, Menlo, monospace';
  ctx.textAlign = 'right';
  ctx.textBaseline = 'middle';
  ctx.fillText(count, rightX - 4, y + 0.4);
  const cx = rightX - 4 - ctx.measureText(count).width - 4.4, r = 2.7, end = Math.PI * 1.3;
  ctx.lineWidth = 1.1;
  ctx.beginPath(); ctx.arc(cx, y, r, -Math.PI * 0.3, end); ctx.stroke();
  const [hx, hy] = [cx + Math.cos(end) * r, y + Math.sin(end) * r];
  const [tx, ty] = [-Math.sin(end), Math.cos(end)];
  ctx.beginPath();
  ctx.moveTo(hx + tx * 2.2, hy + ty * 2.2);
  ctx.lineTo(hx - ty * 1.8, hy + tx * 1.8);
  ctx.lineTo(hx + ty * 1.8, hy - tx * 1.8);
  ctx.closePath(); ctx.fill();
}

function capsuleStroke(summary: StageSummary, pal: typeof THEME_PALETTE[PipTheme]) {
  if (summary.isQuiet) return { color: TONE.warn, width: 1.15 };
  if (summary.repairing) return { color: pal.repair, width: 1.15 };
  return { color: pal.border, width: 0.9 };
}

export function drawStagePips(
  ctx: CanvasRenderingContext2D,
  pos: { x: number; y: number },
  summary: StageSummary,
  opts: { theme: PipTheme; t: number; reducedMotion: boolean },
) {
  const pal = THEME_PALETTE[opts.theme];
  const shown = summary.pips.slice(0, 6);
  const step = 9;
  const w = Math.max(26, shown.length * step + 8 + (summary.loopIter >= 2 ? 19 : 0));
  const left = pos.x - w * 0.5;
  const pulse = opts.reducedMotion ? 0.5 : 0.5 + 0.5 * Math.sin(opts.t * 4.8);
  const border = capsuleStroke(summary, pal);
  ctx.save();
  ctx.fillStyle = pal.bg;
  ctx.strokeStyle = border.color;
  ctx.lineWidth = border.width;
  ctx.beginPath(); ctx.roundRect(left, pos.y - 5.5, w, 11, 4); ctx.fill(); ctx.stroke();
  for (let i = 0; i < shown.length; i++) {
    const px = left + 8.5 + i * step;
    if (i > 0) {
      ctx.strokeStyle = shown[i - 1].status === 'done' ? pal.done : pal.pending;
      ctx.lineWidth = 1;
      ctx.beginPath(); ctx.moveTo(px - step + 3.2, pos.y); ctx.lineTo(px - 3.2, pos.y); ctx.stroke();
    }
    drawSinglePip(ctx, shown[i], { x: px, y: pos.y, pulse }, { pal, repairing: summary.repairing });
  }
  drawLoopTag(ctx, left + w, pos.y, summary, pal);
  ctx.restore();
}
