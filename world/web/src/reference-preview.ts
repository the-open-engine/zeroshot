/** Static, isolated samples through the same hooks as the map. No animation loop. */
import { townIdOf } from './repository-bindings.js';
import { drawReferenceHarness, drawReferenceLandmark, drawReferenceSignal, type ReferenceLandmark, type ReferenceSignal } from './reference-actors';
import { referenceCompound, referenceDistrict, referenceRoad } from './reference-fixtures';
import { createHitRegistry } from './hit-testing';
import { buildSkinIsoKit, type SkinGeometry } from './skin-geometry';
import type { ResolvedSkin } from './skin-types';
import type { AppState } from './world-types';

export type ReferenceSample =
  | { name: string; loc?: number; ruin?: number }
  | { grade: number }
  | { settlementLoc: number }
  | { landmark: ReferenceLandmark }
  | { signal: ReferenceSignal }
  | { harness: string };

export function paintReferenceSample(canvas: HTMLCanvasElement, skin: ResolvedSkin, state: AppState, sample: ReferenceSample) {
  const ctx = canvas.getContext('2d');
  if (!ctx) return;
  const dpr = Math.min(2, window.devicePixelRatio || 1);
  canvas.width = 96 * dpr; canvas.height = 64 * dpr;
  const scale = sampleScale(sample);
  const cam = { ...state.cam, x: 48, y: 52, w: 96, h: 64, scale, dpr };
  ctx.scale(dpr, dpr);
  ctx.fillStyle = skin.tokens.css['--map-bg'];
  ctx.fillRect(0, 0, 96, 64);
  ctx.translate(cam.x, cam.y); ctx.scale(cam.scale, cam.scale);
  const g = buildSkinIsoKit({ ctx, canvas, cam, state, hits: createHitRegistry(), reducedMotion: true, nowMs: 0 });
  ctx.save();
  canvas.dataset.previewFallback = 'false';
  try {
    drawSample(g, skin, sample);
  } catch {
    canvas.dataset.previewFallback = 'true';
    // A custom hook may require live world data. Leave a token-matched swatch instead.
    ctx.restore(); ctx.save();
    ctx.fillStyle = skin.tokens.districtRoofs[0];
    ctx.fillRect(-16, -24, 32, 24);
  } finally { ctx.restore(); }
}

function drawSample(g: SkinGeometry, skin: ResolvedSkin, sample: ReferenceSample) {
  if ('grade' in sample) {
    skin.hooks.drawRegionalRoad(g, referenceRoad(sample.grade), { highlight: false, dimmed: false });
  } else if ('settlementLoc' in sample) {
    skin.hooks.drawTownCenter(g, referenceCompound(sample.settlementLoc), 0);
  } else if ('landmark' in sample) {
    drawReferenceLandmark(g, skin, sample.landmark);
  } else if ('signal' in sample) {
    drawReferenceSignal(g, skin, sample.signal);
  } else if ('harness' in sample) {
    drawReferenceHarness(g, skin, sample.harness);
  } else {
    const d = referenceDistrict(sample.name, sample.loc);
    skin.hooks.drawDistrictStructure(g, { d, sub: d.subs[0], townId: townIdOf({ factory: 'reference' }), isHot: false, ruin: sample.ruin || 0 }, 0);
  }
}

function sampleScale(sample: ReferenceSample) {
  if ('harness' in sample) return 2;
  if ('signal' in sample) return sample.signal === 'needsInput' ? 0.65 : 1.55;
  if ('settlementLoc' in sample) return 0.45;
  if ('landmark' in sample) {
    if (sample.landmark === 'courier') return 2;
    if (sample.landmark === 'meta') return 0.55;
  }
  return 0.8;
}
