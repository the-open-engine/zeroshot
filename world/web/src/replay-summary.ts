import { clipTotals } from './clip-feedback.js';
import { fmtLoc, fmtNum } from './format.js';
import { replayLayout } from './reveal.js';
import type { recordingHudTokens } from './recording-hud.js';
import type { AppState } from './world-types.js';

const day = new Intl.DateTimeFormat('en-GB', { day: 'numeric', month: 'short', year: 'numeric', timeZone: 'UTC' });
const month = new Intl.DateTimeFormat('en-US', { month: 'short', timeZone: 'UTC' });

/** Git-only exports use the recording skin's colours and the map's own counts. */
export function drawReplaySummary(
  c: CanvasRenderingContext2D, state: AppState, span: { minT: number; maxT: number },
  tok: ReturnType<typeof recordingHudTokens>,
) {
  const shot = state.shot!;
  const { title, watermark, closingCard } = shot.hud!;
  const { unit, header, footer } = replayLayout(state.cam, Boolean(watermark));
  const w = state.cam.w / unit, h = state.cam.h / unit;
  const repos = state.factories.length;
  const name = title || (repos === 1 ? state.factories[0].factory : 'Git history');
  const progress = Math.max(0, Math.min(1, state.tlFrac));
  const date = new Date(span.minT + progress * (span.maxT - span.minT));
  const from = day.format(span.minT), to = day.format(span.maxT);
  const range = from === to ? from : from + ' – ' + to;
  const text = (s: string, x: number, y: number, size: number, weight: number, ink: string, align: CanvasTextAlign, max: number) => {
    c.fillStyle = ink;
    c.textAlign = align;
    c.font = weight + ' ' + size + 'px ' + tok.hudFont;
    const width = c.measureText(s).width;
    if (width > max) c.font = weight + ' ' + Math.max(22, size * max / width) + 'px ' + tok.hudFont;
    c.fillText(s, x, y, max);
  };
  c.save();
  c.scale(unit, unit);
  c.textBaseline = 'middle';
  c.fillStyle = tok.hudBg;
  c.fillRect(0, 0, w, header / unit);
  c.fillStyle = tok.hudTrack;
  c.fillRect(0, 142, w, 6);
  c.fillStyle = tok.hudAccent;
  c.fillRect(0, 142, w * progress, 6);
  text(name, 42, 51, 58, 700, tok.hudInk, 'left', w - 390);
  text(repos + (repos === 1 ? ' repo' : ' repos') + '  ·  ' + range, 44, 106, 31, 500, tok.hudMuted, 'left', w - 390);
  text(String(date.getUTCFullYear()), w - 42, 72, 68, 700, tok.hudInk, 'right', 158);
  text(month.format(date), w - 216, 77, 45, 600, tok.hudAccent, 'right', 110);
  if (shot.ending && closingCard) {
    const totals = clipTotals(state.world?.compounds ?? []);
    const cells = [
      [fmtNum(totals.commits), totals.commits === 1 ? 'commit' : 'commits'],
      [fmtNum(totals.files), totals.files === 1 ? 'file' : 'files'],
      [fmtLoc(totals.lines), totals.lines === 1 ? 'line of code' : 'lines of code'],
    ];
    const y = h - footer / unit, width = Math.min(w - 64, 1100);
    c.globalAlpha = shot.ending;
    c.fillStyle = tok.hudBg;
    c.beginPath();
    c.roundRect((w - width) / 2, y, width, footer / unit - 32, 19);
    c.fill();
    cells.forEach(([value, label], i) => {
      const x = w / 2 + (i - 1) * width / 3;
      text(value, x, y + 54, 57, 700, tok.hudInk, 'center', width / 3 - 22);
      text(label, x, y + 109, 33, 500, tok.hudMuted, 'center', width / 3 - 22);
    });
    if (watermark) text(watermark, w / 2, h - 68, 28, 500, tok.hudAccent, 'center', width - 80);
  }
  c.restore();
}
