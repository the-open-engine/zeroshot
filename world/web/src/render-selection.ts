/** Selection is a navigation overlay, painted after atmosphere so dormant targets remain visible. */
import { P } from './iso-primitives';
import { townCoreR } from './math';
import { lightingPalette } from './lighting/mood';
import type { Compound, RenderEnv } from './world-types';

export function drawTownSelection(env: RenderEnv, shown: Compound[], strength: number) {
  const selected = env.state.inspect;
  if (selected?.kind !== 'factory') return;
  const comp = shown.find(c => c.townId === selected.townId);
  if (!comp?.snap.founded) return;
  const [x, y] = P(comp.cx, comp.cy);
  const radius = Math.max(36, 26 + townCoreR(comp.maturity) * 28);
  const { ctx } = env;
  ctx.save();
  ctx.setLineDash([7, 5]);
  ctx.globalAlpha = 0.55 + strength * 0.35;
  ctx.strokeStyle = lightingPalette(env.state.activeSkin?.tokens).glow;
  ctx.lineWidth = 1.5;
  ctx.beginPath();
  ctx.ellipse(x, y, radius, radius * 0.5, 0, 0, Math.PI * 2);
  ctx.stroke();
  ctx.restore();
}
