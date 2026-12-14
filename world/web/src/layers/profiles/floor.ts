/** World (Illuminated Atlas) factory assembly floor: timber/iron conveyors, gliding crates, craftspeople, and plaques. */
import { poly } from '../../iso-primitives';
import type { Canvas, PlaqueStyle } from './floor-common';
import { beltPacketPosition } from './paint-kit';
import type { ProfileFactory } from './model';

export const WORLD_PLAQUE: PlaqueStyle = {
  bg: 'rgba(255,252,246,.92)',
  border: 'rgba(136,108,72,.38)',
  activeBorder: 'rgba(42,125,63,.55)',
  warnBorder: 'rgba(184,115,20,.65)',
  ink: '#4d4438',
  activeInk: '#1d4f32',
  warnInk: '#9a4a1e',
  roleColors: { step: '#4a8684', verifier: '#2a7d3f', delivery: '#b87314' },
  radius: 4,
  font: '"Spline Sans", system-ui, sans-serif',
};

function drawBeltCrate(ctx: Canvas, x: number, y: number, size: number, loop: boolean) {
  const s = 3.2 * size;
  ctx.save();
  ctx.translate(x, y - 2.4);
  poly(ctx, [[-s, -s * .5], [0, 0], [0, s * .9], [-s, s * .4]], loop ? '#b85c2b' : '#b57138');
  poly(ctx, [[0, 0], [s, -s * .5], [s, s * .4], [0, s * .9]], loop ? '#dc7c3d' : '#d8934b');
  poly(ctx, [[-s, -s * .5], [0, -s], [s, -s * .5], [0, 0]], loop ? '#ffbe79' : '#f7c574');
  ctx.restore();
}

export function worldPackets(ctx: Canvas, item: ProfileFactory, t: number) {
  for (const belt of item.belts) {
    const pos = beltPacketPosition(belt, t, belt.loop ? .55 : .36);
    if (pos) drawBeltCrate(ctx, pos[0], pos[1], item.size, belt.loop);
  }
}
