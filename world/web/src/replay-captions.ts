import type { Camera } from './camera.js';
import type { ExclusionBox } from './label-dom.js';
import { recordingHudTokens } from './recording-hud.js';
import { replayUnit } from './reveal.js';
import { replayEpoch, timelineSpan } from './timeline-state.js';
import { versionCaption } from './version-caption.js';
import type { AppState } from './world-types.js';

const month = new Intl.DateTimeFormat('en-US', { month: 'short', year: 'numeric', timeZone: 'UTC' });
type Caption = ExclusionBox & { text: string; version?: ReturnType<typeof versionCaption>; align: 'left' | 'right'; alpha: number };

/** Browser exports and Git-only renders share a layout. Scripted shots keep their own HUD. */
export function usesReplayCaptions(state: AppState) {
  const hud = state.shot?.hud;
  return hud ? hud.summary === true : !state.recCounters;
}

/** Reserve exactly the same corners during label placement as we paint during capture. */
export function replayCaptions(state: AppState, cam: Camera): Caption[] {
  const span = timelineSpan(state);
  if (!span) return [];
  const unit = replayUnit(cam);
  const margin = 36 * unit, h = 44 * unit;
  const y = cam.h - margin - h / 2;
  const hud = state.shot?.hud;
  const version = span.scoped.length === 1 ? versionCaption(hud?.versions, state.tlClock) : undefined;
  const dateWidth = (168 + (version ? 48 + 21 * version.label.length : 0)) * unit;
  const captions: Caption[] = [];
  if (hud?.date !== false) {
    const text = month.format(replayEpoch(state, span) ?? span.fullMaxT);
    captions.push({ text, version, x: cam.w - margin - dateWidth / 2, y, w: dateWidth, h, align: 'right', alpha: 1 });
  }
  if (hud?.title) {
    const w = cam.w - 2 * margin;
    captions.push({ text: hud.title, x: cam.w / 2, y: margin + h / 2, w, h, align: 'left', alpha: 1 });
  }
  if (hud?.watermark && state.shot?.ending) {
    const w = cam.w - 3 * margin - dateWidth;
    captions.push({ text: hud.watermark, x: margin + w / 2, y, w, h, align: 'left', alpha: state.shot.ending });
  }
  return captions;
}

export function drawReplayCaptions(c: CanvasRenderingContext2D, state: AppState, cam: Camera) {
  const unit = replayUnit(cam);
  const { hudFont } = recordingHudTokens(state.activeSkin?.tokens?.recording);
  c.save();
  c.font = '600 ' + 34 * unit + 'px ' + hudFont;
  c.textBaseline = 'middle';
  c.fillStyle = '#fff';
  c.shadowColor = 'rgba(0, 8, 18, .85)';
  c.shadowBlur = 6 * unit;
  c.shadowOffsetY = 1.5 * unit;
  for (const { text, version, x, y, w, align, alpha } of replayCaptions(state, cam)) {
    c.globalAlpha = alpha;
    c.textAlign = align;
    const edge = x + (align === 'right' ? w / 2 : -w / 2);
    if (!version) {
      c.fillText(text, edge, y, w);
      continue;
    }
    const suffix = '  ·  ' + text;
    c.fillText(suffix, edge, y);
    c.save();
    c.fillStyle = version.color;
    c.fillText(version.label, edge - c.measureText(suffix).width, y);
    c.restore();
  }
  c.restore();
}
