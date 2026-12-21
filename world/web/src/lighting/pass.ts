/** One screen tint and a reusable emissive mask. No pixel reads, terrain invalidation, or second geometry pass. */
import { mixHex } from '../math';
import { conduitMask } from './conduits';
import { lightingPalette, lightingStrength } from './mood';
import type { LightSource } from './sources';
export { collectLightSources, type LightSource } from './sources';
export { setLightingTheme } from './index';
import { scratchCanvas, type ScratchCanvases } from '../scratch-canvas';
import type { RenderEnv } from '../world-types';

const replayFallbackMs = new Date(2000, 0, 1, 12).getTime();
const masks: ScratchCanvases = new WeakMap();
export function frameLighting(env: RenderEnv) {
  const { state, nowMs } = env;
  const end = Date.parse(state.lastAt ?? '');
  return lightingStrength(state.lightingMode ?? 'day', {
    live: state.tlLive && !state.tlRecording, nowMs, fraction: state.tlFrac,
    endMs: Number.isFinite(end) ? end : replayFallbackMs,
  });
}
function maskFor(canvas: HTMLCanvasElement) {
  const ctx = scratchCanvas(masks, canvas);
  ctx.clearRect(0, 0, canvas.width, canvas.height);
  return ctx;
}
function lightDisc(ctx: CanvasRenderingContext2D, light: LightSource, color: string, core: number) {
  const { x, y, radius } = light;
  const grad = ctx.createRadialGradient(x, y, 0, x, y, radius);
  grad.addColorStop(0, color);
  grad.addColorStop(core, color);
  grad.addColorStop(1, `${color}00`);
  ctx.fillStyle = grad;
  ctx.fillRect(x - radius, y - radius, radius * 2, radius * 2);
}
/** Restore only pixels already visible in the scene, preserving depth occlusion and custom skin artwork. */
function emissiveMask(env: RenderEnv, lights: LightSource[]) {
  const mask = maskFor(env.canvas);
  mask.save();
  for (const light of lights) {
    mask.globalAlpha = light.alpha;
    lightDisc(mask, light, '#ffffff', 0.55);
  }
  mask.globalAlpha = 1;
  conduitMask(env, mask);
  mask.globalCompositeOperation = 'source-in';
  mask.drawImage(env.canvas, 0, 0);
  mask.restore();
  return mask.canvas;
}
export function paintLighting(env: RenderEnv, lights: LightSource[], strength: number) {
  if (strength <= 0) return;
  const { ctx, canvas } = env;
  const palette = lightingPalette(env.state.activeSkin?.tokens);
  const mask = emissiveMask(env, lights);
  ctx.save();
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.globalAlpha = 1;
  const radius = Math.hypot(canvas.width, canvas.height) * 0.6;
  const tint = ctx.createRadialGradient(canvas.width / 2, canvas.height * 0.4, 0, canvas.width / 2, canvas.height * 0.4, radius);
  const blend = Math.max(0, (strength - 0.35) / 0.65);
  const color = mixHex(palette.dusk, palette.night, blend);
  // Continuous color blend across twilight avoids a color step in Auto.
  tint.addColorStop(0, color);
  tint.addColorStop(1, mixHex(color, palette.night, 0.45));
  ctx.globalAlpha = strength * 0.76;
  ctx.fillStyle = tint;
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  ctx.globalAlpha = 1;
  ctx.drawImage(mask, 0, 0);
  ctx.globalCompositeOperation = 'screen';
  for (const light of lights) {
    if (!light.beacon) continue;
    ctx.globalAlpha = strength * light.alpha * 0.35;
    lightDisc(ctx, light, palette.glow, 0);
  }
  ctx.restore();
}
