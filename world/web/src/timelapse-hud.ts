/** What a planned timelapse clip shows over the map besides its date: commits landing, which town a close shot is on, and the closing totals. */
import type { Camera } from './camera.js';
import { clipTotals, rangeLength, settleFloaters, type ClipTotals } from './clip-feedback.js';
import type { Floater, RangeTotals } from './replay-types.js';
import { fmtLoc, fmtNum } from './format.js';
import { drawCanvasRoundedRect, toScreen } from './iso-primitives.js';
import { drawMinimap } from './minimap.js';
import type { ExclusionBox } from './label-dom';
import { datePanel, recordingHudTokens } from './recording-hud.js';
import { drawReplaySummary } from './replay-summary.js';
import { replayLayout } from './reveal.js';
import { fmtDate, fmtEpochLabel } from './time.js';
import { timelineSpan } from './timeline-state.js';
import type { AppState } from './world-types.js';
import { isOverviewShot } from './village-labels.js';
import { releaseLabel } from './release-replay.js';

type Ctx = CanvasRenderingContext2D;
type Tokens = ReturnType<typeof recordingHudTokens>;
interface Picture { w: number; h: number }
/** The overlay is laid out for a 1080p picture and scaled to the one being recorded. */
const LAYOUT = { w: 1920, h: 1080 };
const MARGIN = 24;
const MINIMAP = { w: 240, h: 150 };
/** A "+N" drifts this far above its folder's name before it fades out. */
const FLOAT_RISE = 6;
const MONO_FONT = 'ui-monospace, "SFMono-Regular", Menlo, monospace';

function panel(c: Ctx, box: { x: number; y: number; w: number; h: number }, tok: Tokens, r = 8) {
  drawCanvasRoundedRect(c, { ...box, r });
  c.fillStyle = tok.hudBg; c.fill();
  c.strokeStyle = tok.hudBorder; c.lineWidth = 1; c.stroke();
}

/** Which town a close shot is on: its name, top left. */
function placeBox(c: Ctx, name: string, tok: Tokens) {
  c.font = `600 18px ${tok.hudFont}`;
  return { x: MARGIN, y: MARGIN, w: c.measureText(name).width + 36, h: 40 };
}

function drawPlace(c: Ctx, name: string, tok: Tokens) {
  const box = placeBox(c, name, tok);
  panel(c, box, tok);
  c.fillStyle = tok.hudInk;
  c.fillText(name, box.x + 18, box.y + box.h / 2 + 0.5);
}

let minimapCanvas: HTMLCanvasElement | null = null;

/** The whole world with a marker where the camera is, so a close shot keeps its place on the map. */
function drawLocator(c: Ctx, state: AppState, cam: Camera, picture: Picture) {
  if (!state.world) return;
  const dpr = 2;
  minimapCanvas ||= document.createElement('canvas');
  minimapCanvas.width = MINIMAP.w * dpr; minimapCanvas.height = MINIMAP.h * dpr;
  const mctx = minimapCanvas.getContext('2d');
  if (!mctx) return;
  const proj = drawMinimap(mctx, { world: state.world, cam: { ...cam, dpr }, width: minimapCanvas.width, height: minimapCanvas.height, visible: true, tokens: state.activeSkin?.tokens?.minimap });
  if (!proj) return;
  const box = { x: MARGIN, y: picture.h - MARGIN - MINIMAP.h, w: MINIMAP.w, h: MINIMAP.h };
  c.save();
  drawCanvasRoundedRect(c, { ...box, r: 8 });
  c.clip();
  c.drawImage(minimapCanvas, box.x, box.y, box.w, box.h);
  c.restore();
  drawCanvasRoundedRect(c, { ...box, r: 8 });
  c.strokeStyle = 'rgba(252,250,245,.9)'; c.lineWidth = 2; c.stroke();
  const hereX = box.x + (((cam.w / 2 - cam.x) / cam.scale) * proj.s + proj.ox) / dpr;
  const hereY = box.y + (((cam.h / 2 - cam.y) / cam.scale) * proj.s + proj.oy) / dpr;
  c.beginPath(); c.arc(hereX, hereY, 6, 0, Math.PI * 2);
  c.fillStyle = '#fffdf6'; c.fill();
  c.beginPath(); c.arc(hereX, hereY, 3.5, 0, Math.PI * 2);
  c.fillStyle = '#d8452e'; c.fill();
}

/** Where a folder's name sits on screen: above its tallest building. */
function folderTop(state: AppState, cam: Camera, floater: Floater) {
  const d = state.world?.compounds.find(comp => comp.townId === floater.townId)?.districtMap.get(floater.folder);
  if (!d) return null;
  const first = d.subs[0];
  return toScreen(cam, d.x, d.y, (first ? first.peakZ || first.tall + first.roofH : 20) + 12);
}

/** Commits landing: a quiet "+N" chip drifts gently above each folder's name and fades, never over a map label. */
function drawFloaters(c: Ctx, state: AppState, cam: Camera, tok: Tokens) {
  const shot = state.shot;
  if (!shot?.floaters?.length || isOverviewShot(state, cam)) return;
  c.save();
  c.font = `500 10.5px ${MONO_FONT}`;
  c.textAlign = 'center';
  c.textBaseline = 'middle';
  // The largest landings claim room first.
  const rising = shot.floaters.flatMap(floater => {
    const at = shot.subjects.has(floater.townId) ? folderTop(state, cam, floater) : null;
    if (!at) return [];
    const text = `+${floater.amount}`;
    const w = Math.round(c.measureText(text).width + 10);
    const h = 18;
    const ease = 1 - (1 - floater.age) ** 2;
    return [{ floater, text, box: { x: at[0], y: at[1] - 18 - FLOAT_RISE * ease, w, h } }];
  }).sort((a, b) => b.floater.amount - a.floater.amount);
  const spots = settleFloaters(rising.map(r => r.box), state.lastPlacedLabels ?? []);
  rising.forEach(({ floater, text, box }, i) => {
    const spot = spots[i];
    if (!spot) return;
    c.globalAlpha = Math.min(1, floater.age / 0.14) * (1 - floater.age * floater.age);
    panel(c, { x: Math.round(spot.x - box.w / 2) + 0.5, y: Math.round(spot.y - box.h / 2) + 0.5, w: box.w, h: box.h }, tok, 3.5);
    c.fillStyle = tok.hudAdded;
    c.fillText(text, Math.round(spot.x), Math.round(spot.y) + 0.5);
  });
  c.restore();
}

function stats(totals: ClipTotals | RangeTotals) {
  if ('agents' in totals) {
    return [
      { value: fmtNum(totals.repositories), label: totals.repositories === 1 ? 'repo worked on' : 'repos worked on' },
      { value: fmtNum(totals.agents), label: totals.agents === 1 ? 'agent session' : 'agent sessions' },
      { value: fmtNum(Math.round(totals.agentHours)), label: 'hours of agent work' },
      { value: fmtNum(totals.commits), label: totals.commits === 1 ? 'commit' : 'commits' },
    ];
  }
  return [
    { value: fmtNum(totals.repositories), label: totals.repositories === 1 ? 'repo' : 'repos' },
    { value: fmtNum(totals.files), label: 'files' },
    { value: fmtLoc(totals.lines), label: 'lines' },
    { value: fmtNum(totals.commits), label: 'commits' },
  ];
}

function centeredCardBox(picture: Picture, maxW: number, h: number, shown: number, dateVisible: boolean) {
  const w = Math.min(maxW, picture.w - MARGIN * 2);
  const bottom = picture.w < 1300 && dateVisible ? MARGIN + 56 : MARGIN;
  return { w, h, x: (picture.w - w) / 2, y: picture.h - h - bottom + (1 - shown) * 16 };
}

/** The closing totals: the range the clip covered, and what happened in it or what exists at its end. */
function drawEndCard(
  c: Ctx,
  card: { range: string; shown: number; picture: Picture; tok: Tokens; watermark?: string; dateVisible?: boolean },
  totals: ClipTotals | RangeTotals,
) {
  const { range, shown, picture, tok } = card;
  const watermark = card.watermark ?? 'zeroshot.sh';
  const cells = stats(totals);
  const box = centeredCardBox(picture, 820, watermark ? 184 : 158, shown, card.dateVisible !== false);
  c.save();
  c.globalAlpha = shown;
  panel(c, box, tok, 12);
  c.textAlign = 'center';
  c.font = `500 17px ${tok.hudFont}`; c.fillStyle = tok.hudMuted;
  c.fillText(range, box.x + box.w / 2, box.y + 36, box.w - 32);
  cells.forEach((cell, i) => {
    const x = box.x + (box.w * (i + 0.5)) / cells.length;
    c.font = `700 40px ${tok.hudFont}`; c.fillStyle = tok.hudInk;
    c.fillText(cell.value, x, box.y + 90);
    c.font = `500 14px ${tok.hudFont}`; c.fillStyle = tok.hudMuted;
    c.fillText(cell.label, x, box.y + 126);
  });
  if (watermark) {
    c.globalAlpha = shown * 0.68;
    c.font = `500 12.5px ${tok.hudFont}`; c.fillStyle = tok.hudMuted;
    c.fillText(watermark, box.x + box.w / 2, box.y + 162);
  }
  c.restore();
}

/** The opening title: how long the clip's range is, and its dates. */
function drawTitle(
  c: Ctx,
  title: { length: string; range: string; shown: number; picture: Picture; tok: Tokens; logo?: HTMLImageElement; dateVisible?: boolean },
) {
  const { length, range, shown, picture, tok, logo } = title;
  const hasLogo = Boolean(logo && logo.naturalWidth > 0 && logo.naturalHeight > 0);
  const box = centeredCardBox(picture, 620, hasLogo ? 176 : 132, shown, title.dateVisible !== false);
  c.save();
  c.globalAlpha = shown;
  panel(c, box, tok, 12);
  let top = box.y;
  if (hasLogo && logo) {
    const lh = 34;
    const lw = Math.min(180, (logo.naturalWidth / logo.naturalHeight) * lh);
    c.drawImage(logo, box.x + (box.w - lw) / 2, box.y + 16, lw, lh);
    top += 44;
  }
  c.textAlign = 'center';
  c.font = `700 40px ${tok.hudFont}`; c.fillStyle = tok.hudInk;
  c.fillText(length, box.x + box.w / 2, top + 52, box.w - 32);
  c.font = `500 17px ${tok.hudFont}`; c.fillStyle = tok.hudMuted;
  c.fillText(range, box.x + box.w / 2, top + 96, box.w - 32);
  c.restore();
}

function rangeLabel(state: AppState, span: { minT: number; maxT: number }) {
  if (state.releaseReplay?.release) return releaseLabel(state.releaseReplay);
  const short = span.maxT - span.minT <= 2 * 86400000;
  const label = (frac: number) => { const ms = span.minT + (span.maxT - span.minT) * frac; return short ? fmtEpochLabel(ms, span) : fmtDate(ms); };
  return `${label(state.tlIn)}  →  ${label(state.tlOut)}`;
}

function openingLength(state: AppState, span: { minT: number; maxT: number }) {
  if (state.releaseReplay?.release) return `Release ${state.releaseReplay.release.latestTag}`;
  return rangeLength((span.maxT - span.minT) * (state.tlOut - state.tlIn));
}

function closeFraming(state: AppState) {
  const shot = state.shot;
  const hud = shot?.hud;
  const place = shot?.place && state.world?.compounds.find(comp => comp.townId === shot.place!.townId);
  const label = shot?.placeLabel || place?.f.factory;
  const shown = shot?.place?.shown ?? (shot?.placeLabel ? 1 : 0);
  if (!label || shown <= 0) return;
  return { label: hud?.place !== false ? label : undefined, locator: !!place && hud?.locator !== false, shown };
}

function clipScale(cam: Camera) {
  return Math.max(0.5, Math.min(cam.w / LAYOUT.w, cam.h / LAYOUT.h));
}

/** The exported frame has its own overlays. Browser controls may be in a
 * completely different viewport and are never part of the encoded picture. */
export function videoExclusionBoxes(c: Ctx, state: AppState, cam: Camera) {
  const boxes: ExclusionBox[] = [];
  if (state.shot?.hud?.summary) {
    const { header, footer } = replayLayout(cam, Boolean(state.shot.hud.watermark));
    boxes.push({ x: cam.w / 2, y: header / 2, w: cam.w, h: header });
    if (state.shot.ending) boxes.push({ x: cam.w / 2, y: cam.h - footer / 2, w: cam.w, h: footer });
    return boxes;
  }
  const date = datePanel(c, state, cam);
  if (date) {
    const { hx, hy, hw, height } = date;
    boxes.push({ x: hx + hw / 2, y: hy + height / 2, w: hw, h: height });
  }
  const close = closeFraming(state);
  if (!close) return boxes;
  const k = clipScale(cam);
  if (close.label) {
    const box = placeBox(c, close.label, recordingHudTokens(state.activeSkin?.tokens?.recording));
    boxes.push({ x: (box.x + box.w / 2) * k, y: (box.y + box.h / 2) * k, w: box.w * k, h: box.h * k });
  }
  if (close.locator) boxes.push({ x: (MARGIN + MINIMAP.w / 2) * k, y: cam.h - (MARGIN + MINIMAP.h / 2) * k, w: MINIMAP.w * k, h: MINIMAP.h * k });
  return boxes;
}

function drawCloseFraming(c: Ctx, state: AppState, cam: Camera, picture: Picture, tok: Tokens) {
  const close = closeFraming(state);
  if (!close) return;
  c.globalAlpha = close.shown;
  if (close.label) drawPlace(c, close.label, tok);
  if (close.locator) drawLocator(c, state, cam, picture);
  c.globalAlpha = 1;
}

function drawOpeningCard(c: Ctx, state: AppState, span: { minT: number; maxT: number }, picture: Picture, tok: Tokens) {
  const shot = state.shot!;
  if (!shot.opening || shot.hud?.openingCard === false) return;
  const length = shot.hud?.title || openingLength(state, span);
  const range = shot.hud?.subtitle || rangeLabel(state, span);
  drawTitle(c, { length, range, shown: shot.opening, picture, tok, logo: shot.logoImage, dateVisible: shot.hud?.date !== false });
}

/** A range no agent worked in closes on what was built, not a row of zeros: its files and lines at the end, and its commits. */
function closingTotals(card: RangeTotals | undefined, built: ClipTotals): ClipTotals | RangeTotals {
  if (!card) return built;
  if (card.agents > 0) return card;
  return { ...built, repositories: card.repositories, commits: card.commits };
}

function drawClosingCard(c: Ctx, state: AppState, span: { minT: number; maxT: number }, picture: Picture, tok: Tokens) {
  const shot = state.shot!;
  if (!shot.ending || shot.hud?.closingCard === false) return;
  const range = shot.hud?.endTitle || shot.hud?.subtitle || rangeLabel(state, span);
  const totals = closingTotals(shot.card, clipTotals(state.world?.compounds || []));
  drawEndCard(c, { range, shown: shot.ending, picture, tok, watermark: shot.hud?.watermark, dateVisible: shot.hud?.date !== false }, totals);
}

/** Everything a planned clip adds over the map and its date. Draws nothing outside a frame-by-frame export. */
export function drawClipOverlay(c: Ctx, state: AppState, cam: Camera) {
  const shot = state.shot;
  const span = timelineSpan(state);
  if (!shot || !span) return;
  const tok = recordingHudTokens(state.activeSkin?.tokens?.recording);
  if (shot.hud?.floaters !== false) drawFloaters(c, state, cam, tok);
  if (shot.hud?.summary) return drawReplaySummary(c, state, span, tok);
  const k = clipScale(cam);
  const picture = { w: cam.w / k, h: cam.h / k };
  c.save();
  c.scale(k, k);
  drawCloseFraming(c, state, cam, picture, tok);
  drawOpeningCard(c, state, span, picture, tok);
  drawClosingCard(c, state, span, picture, tok);
  c.restore();
}
