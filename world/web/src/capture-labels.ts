/** Canvas label compositing shared by PNG snapshots and timelapse recording. */
import type { Position } from './layout/types';
import type { AppState, LabelCaption, PlacedLabel } from './world-types';
import { drawCanvasRoundedRect } from './iso-primitives';

const DEFAULT_REC_TOKENS = {
  townBg: 'rgba(252,250,245,.93)', townFacBg: 'rgba(253,249,240,.96)', townRuinBg: 'rgba(244,244,240,.94)',
  townBorder: 'rgba(38,34,26,.16)', townFacBorder: 'rgba(82,66,46,.34)', townRuinBorder: 'rgba(82,92,98,.34)',
  townInk: '#26221a', townRuinInk: '#3d444a', subInk: '#635c4e',
  ageBg: 'rgba(82,92,98,.11)', ageInk: '#5d6770', cogInk: '#6d5840',
  dirBg: 'rgba(252,250,245,.88)', dirBorder: 'rgba(38,34,26,.14)', dirInk: '#3c362c',
};

export function recTokens(state: AppState) {
  return { ...DEFAULT_REC_TOKENS, ...state?.activeSkin?.tokens?.recording };
}

const SANS = '"Spline Sans", -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif';
const MONO = 'ui-monospace, "SFMono-Regular", Menlo, monospace';
const TOWN = `600 11.5px ${SANS}`;
const SMALL = `500 10px ${SANS}`;
const DIR = `600 10.5px ${MONO}`;
const BUILDING = `500 10px ${MONO}`;
const AGE = `600 9.5px ${MONO}`;
const BADGE = `600 10px ${SANS}`;

function drawTownGearGlyph(c: CanvasRenderingContext2D, curX: number, y: number, cogInk: string) {
  const gx = curX + 4.5;
  c.strokeStyle = cogInk; c.lineWidth = 1.4;
  for (let ti = 0; ti < 6; ti++) {
    const a = (ti / 6) * Math.PI * 2;
    c.beginPath(); c.moveTo(gx + Math.cos(a) * 2.5, y + Math.sin(a) * 2.5); c.lineTo(gx + Math.cos(a) * 4.7, y + Math.sin(a) * 4.7); c.stroke();
  }
  c.beginPath(); c.arc(gx, y, 2.7, 0, Math.PI * 2); c.stroke();
  return curX + 13;
}

function drawTownAgeChip(c: CanvasRenderingContext2D, curX: number, y: number, age: string, opts: { ageW: number; tok: Readonly<Record<string, string>> }) {
  const { ageW, tok } = opts;
  drawCanvasRoundedRect(c, { x: curX, y: y - 6.5, w: ageW, h: 13, r: 3 });
  c.fillStyle = tok.ageBg; c.fill();
  c.font = AGE; c.fillStyle = tok.ageInk;
  c.fillText(age, curX + 4, y + 0.5);
}

function measureTownPill(c: CanvasRenderingContext2D, r: LabelCaption) {
  c.font = TOWN;
  const titleW = c.measureText(r.title).width;
  c.font = SMALL;
  const subW = r.sub ? c.measureText(r.sub).width : 0;
  c.font = AGE;
  const ageW = r.age ? c.measureText(r.age).width + 8 : 0;
  const pw = 16 + (r.isFac ? 13 : 0) + titleW + (subW ? 5 + subW : 0) + (ageW ? 5 + ageW : 0);
  return { titleW, subW, ageW, pw };
}

/** Measure the canvas content, which can differ from the interactive pill
 * (for example a folder sign omits the line count). Use logical pixels so
 * a high-DPI recording does not apply its pixel ratio twice. */
export function videoLabelBox(c: CanvasRenderingContext2D, caption: LabelCaption, view: { w: number; h: number }, summaryUnit?: number) {
  const town = caption.kind === 'town';
  const building = caption.kind === 'building';
  c.font = caption.kind === 'dir' ? DIR : building ? BUILDING : BADGE;
  const width = town ? measureTownPill(c, caption).pw : c.measureText(caption.title).width + (building ? 4 : 12);
  const height = town ? 20 : building ? 14 : 17;
  // Measure and draw at the same size so the placement pass reserves the full pill.
  // A 1080px square summary uses 22px town names, 17px folders and 11.5px buildings.
  const desired = summaryUnit === undefined ? 1 : summaryUnit * (town ? 22 / 11.5 : building ? 11.5 / 10 : 17 / 10.5);
  const scale = Math.min(desired, Math.max(1, view.w - 34) / width);
  return {
    w: width * scale + (building ? 3 : 6),
    h: height * scale + (building ? 2 : 4),
    rec: { ...caption, videoScale: scale },
  };
}

function drawTownPillShell(c: CanvasRenderingContext2D, rect: Position & { w: number; h?: number }, r: LabelCaption, tok: Readonly<Record<string, string>>) {
  drawCanvasRoundedRect(c, { x: rect.x, y: rect.y - 10, w: rect.w, h: 20, r: 4 });
  c.fillStyle = r.isRuin ? tok.townRuinBg : r.isFac ? tok.townFacBg : tok.townBg;
  c.fill();
  c.strokeStyle = r.isRuin ? tok.townRuinBorder : r.isFac ? tok.townFacBorder : tok.townBorder;
  c.lineWidth = 1; c.stroke();
}

function drawRecordedTownPill(c: CanvasRenderingContext2D, p: PlacedLabel, r: LabelCaption, tok: Readonly<Record<string, string>>) {
  const { titleW, subW, ageW, pw } = measureTownPill(c, r);
  const px = p.x - pw * 0.5;
  drawTownPillShell(c, { x: px, y: p.y, w: pw }, r, tok);
  let curX = px + 8;
  if (r.isFac) curX = drawTownGearGlyph(c, curX, p.y, tok.cogInk);
  c.font = TOWN;
  c.fillStyle = r.isRuin ? tok.townRuinInk : tok.townInk;
  c.fillText(r.title, curX, p.y + 0.5);
  curX += titleW;
  if (r.sub) {
    curX += 5; c.font = SMALL; c.fillStyle = tok.subInk;
    c.fillText(r.sub, curX, p.y + 0.5); curX += subW;
  }
  if (r.age) drawTownAgeChip(c, curX + 5, p.y, r.age, { ageW, tok });
}

const RECORDED_LABEL_PAINTERS: Record<string, typeof drawRecordedTownPill> = {
  town: drawRecordedTownPill,
  building(c, p, r, tok) {
    c.save();
    c.font = BUILDING;
    c.textAlign = 'center';
    c.lineJoin = 'round';
    c.strokeStyle = tok.dirBg;
    c.lineWidth = 3;
    c.globalAlpha *= 0.88;
    c.strokeText(r.title, p.x, p.y);
    c.fillStyle = tok.dirInk;
    c.fillText(r.title, p.x, p.y);
    c.restore();
  },
  dir(c, p: PlacedLabel, r: LabelCaption, tok: Readonly<Record<string, string>>) {
    c.font = DIR;
    const tw = c.measureText(r.title).width + 12;
    drawCanvasRoundedRect(c, { x: p.x - tw * 0.5, y: p.y - 8.5, w: tw, h: 17, r: 3.5 });
    c.fillStyle = tok.dirBg; c.fill();
    c.strokeStyle = tok.dirBorder; c.lineWidth = 1; c.stroke();
    c.fillStyle = tok.dirInk; c.fillText(r.title, p.x - tw * 0.5 + 6, p.y + 0.5);
  },
  badge(c, p: PlacedLabel, r: LabelCaption, tok: Readonly<Record<string, string>>) {
    c.font = BADGE;
    const tw = c.measureText(r.title).width + 12;
    const bx0 = p.x - tw * 0.5;
    drawCanvasRoundedRect(c, { x: bx0, y: p.y - 8.5, w: tw, h: 17, r: 4 });
    c.fillStyle = tok.townBg; c.fill();
    c.strokeStyle = tok.townBorder; c.lineWidth = 1; c.stroke();
    c.fillStyle = tok.townInk; c.fillText(r.title, bx0 + 6, p.y + 0.5);
  },
};

/** Paint structured map labels in CSS-pixel coordinates, without reading DOM chrome. */
export function drawCaptureLabels(ctx: CanvasRenderingContext2D, labels: readonly PlacedLabel[], tokens: Readonly<Record<string, string>>) {
  ctx.save();
  ctx.textBaseline = 'middle';
  ctx.textAlign = 'left';
  for (const p of labels) {
    if (!p.rec) continue;
    const painter = RECORDED_LABEL_PAINTERS[p.rec.kind];
    if (!painter) continue;
    const scale = p.rec.videoScale;
    if (!scale || scale === 1) { painter(ctx, p, p.rec, tokens); continue; }
    ctx.save();
    ctx.translate(p.x, p.y);
    ctx.scale(scale, scale);
    painter(ctx, { ...p, x: 0, y: 0 }, p.rec, tokens);
    ctx.restore();
  }
  ctx.restore();
}
