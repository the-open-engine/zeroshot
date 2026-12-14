/** Operation station workshops (OCP kind registry), flags, pennants, and queued crates. */
import { type TownId } from './repository-bindings.js';
import { isFailedOperationState } from './activity-types.js';
import { withGroundShadow, radialGlow } from './lighting/index';
import type { Job, Workflow } from './activity-types.js';
import type { Position, Station } from './layout/types.js';
import type { RenderEnv } from './world-types.js';
import { stationKind } from './archetypes.js';
import { TONE } from './constants.js';
import { drawAwning, drawConicalRoof, drawDome, drawTimberFrame, withIsoWallPlane } from './iso-facades.js';
import { box, cylinder, P, poly } from './iso-primitives.js';
import { shade } from './math.js';
import { drawRoof } from './render-roofs.js';
import { drawSmoke } from './render-town-walls.js';

function stationWheel(ctx: CanvasRenderingContext2D, x: number, y: number, angle: number) {
  const [sx, sy] = P(x, y, 12);
  ctx.save(); ctx.translate(sx, sy); ctx.transform(0.90, 0.44, 0, 1, 0, 0);
  ctx.fillStyle = '#584c3c'; ctx.strokeStyle = '#caa46e'; ctx.lineWidth = 2.2;
  ctx.beginPath(); ctx.arc(0, 0, 9, 0, Math.PI * 2); ctx.fill(); ctx.stroke();
  ctx.rotate(angle);
  for (let i = 0; i < 6; i++) {
    ctx.rotate(Math.PI / 3); ctx.fillStyle = '#bc9767'; ctx.fillRect(1, -0.7, 7, 1.4);
    ctx.fillStyle = '#886948'; ctx.fillRect(7.4, -1.9, 2.5, 3.8);
  }
  ctx.fillStyle = '#ead9ac'; ctx.beginPath(); ctx.arc(0, 0, 2, 0, 7); ctx.fill(); ctx.restore();
}

function drawWindmillSails(ctx: CanvasRenderingContext2D, x: number, y: number, z: number, angle: number) {
  withIsoWallPlane(ctx, { x, y, z, angle }, () => {
    for (let i = 0; i < 4; i++) {
      ctx.rotate(Math.PI / 2);
      ctx.strokeStyle = '#6c4d2d'; ctx.lineWidth = 1.7;
      ctx.beginPath(); ctx.moveTo(0, 0); ctx.lineTo(20, 0); ctx.stroke();
      ctx.fillStyle = 'rgba(244,236,214,.92)'; ctx.strokeStyle = '#8b6840'; ctx.lineWidth = 0.85;
      ctx.fillRect(5, -4.2, 14.5, 3.8); ctx.strokeRect(5, -4.2, 14.5, 3.8);
    }
    ctx.fillStyle = '#5c4128'; ctx.beginPath(); ctx.arc(0, 0, 2.5, 0, 7); ctx.fill();
  });
}

function stationSignal(ctx: CanvasRenderingContext2D, x: number, y: number, state: string | undefined, time: number) {
  const base = P(x, y);
  const top = P(x, y, 46);
  const alert = isFailedOperationState(state);
  const color = alert ? TONE.bad : state === 'queued' ? TONE.warn : '#3c846e';
  ctx.strokeStyle = '#5c4f39'; ctx.lineWidth = 1.7;
  ctx.beginPath(); ctx.moveTo(...base); ctx.lineTo(...top); ctx.stroke();
  const sway = Math.sin(time * 3) * 2;
  poly(ctx, [top, [top[0] + 16, top[1] + 2 + sway], [top[0] + 10, top[1] + 6], [top[0] + 15, top[1] + 10 + sway], [top[0], top[1] + 9]], color);
  if (alert) {
    ctx.fillStyle = '#fff2d1'; ctx.fillRect(top[0] + 4, top[1] + 2, 1.8, 3.7); ctx.fillRect(top[0] + 4, top[1] + 6.8, 1.8, 1.4);
  }
}

interface Workshop extends Position { running: boolean; time: number; accent: string }
export const STATION_WORKSHOP_RENDERERS: Record<string, (ctx: CanvasRenderingContext2D, spec: Workshop, scale: number, reducedMotion: boolean) => void> = {
  windmill(ctx, spec, lodScale: number) {
    const { x, y, running, time, accent } = spec;
    cylinder(ctx, { x, y, z: 0, rx: 0.56, ry: 0.56, tall: 4, colour: '#9e9584' }, lodScale);
    cylinder(ctx, { x, y, z: 4, rx: 0.45, ry: 0.45, tall: 16, colour: '#dfd2b3', bandHex: '#b8a98a' }, lodScale);
    cylinder(ctx, { x, y, z: 20, rx: 0.37, ry: 0.37, tall: 10, colour: '#e6dbc2' }, lodScale);
    poly(ctx, [P(x - 0.11, y + 0.45, 9), P(x + 0.11, y + 0.45, 9), P(x + 0.11, y + 0.45, 16), P(x - 0.11, y + 0.45, 16)], running ? '#ffe49e' : '#5e6560');
    drawConicalRoof(ctx, { x, y, rx: 0.43, ry: 0.43, baseZ: 30, height: 12, roofHex: accent });
    drawWindmillSails(ctx, x - 0.18, y + 0.45, 26, running ? time * 1.15 : 0.38);
  },
  smithy(ctx, spec, lodScale: number, reducedMotion: boolean) {
    const { x, y, running, time, accent } = spec;
    box(ctx, { x, y, z: 0, rx: 0.74, ry: 0.54, tall: 4, colour: '#9b9283' });
    box(ctx, { x: x - 0.05, y: y - 0.05, z: 4, rx: 0.60, ry: 0.44, tall: 17, colour: '#c2b298' });
    const glow = running ? (Math.sin(time * 9) > 0 ? '#ff9c3b' : '#ff7b24') : '#4a4541';
    poly(ctx, [P(x - 0.28, y + 0.40, 4), P(x + 0.16, y + 0.40, 4), P(x + 0.16, y + 0.40, 14), P(x - 0.28, y + 0.40, 14)], '#3c312a');
    poly(ctx, [P(x - 0.22, y + 0.40, 5), P(x + 0.10, y + 0.40, 5), P(x + 0.10, y + 0.40, 11), P(x - 0.22, y + 0.40, 11)], glow);
    if (running) {
      const [gx, gy] = P(x - 0.06, y + 0.4, 8);
      radialGlow(ctx, {x: gx, y: gy, rx: 15, ry: 10, color: '#ff9c3b', alpha: 0.45});
    }
    if (running) poly(ctx, [P(x - 0.14, y + 0.40, 6), P(x + 0.04, y + 0.40, 6), P(x - 0.05, y + 0.40, 11.5)], '#ffe385');
    drawRoof(ctx, { x: x - 0.05, y: y - 0.05, rx: 0.72, ry: 0.54, baseZ: 21, height: 13, roofHex: shade(accent, -14), style: 'gableX', wallHex: '#c2b298' }, lodScale);
    drawAwning(ctx, { a: [x - 0.55, y + 0.40], b: [x + 0.35, y + 0.40], z: 16, ox: 0, oy: 0.26, col: '#87603a', stripeCol: '#a87d4e' }, lodScale);
    box(ctx, { x: x + 0.25, y: y - 0.28, z: 24, rx: 0.13, ry: 0.13, tall: 21, colour: '#7a695f' });
    box(ctx, { x: x + 0.25, y: y - 0.28, z: 44, rx: 0.16, ry: 0.16, tall: 2.5, colour: '#96877c' });
    box(ctx, { x: x + 0.28, y: y + 0.42, z: 0, rx: 0.11, ry: 0.08, tall: 4.5, colour: '#595c63' });
    if (running) drawSmoke(ctx, P(x + 0.25, y - 0.28, 48), time, 2, reducedMotion);
  },
  signal(ctx, spec, lodScale: number) {
    const { x, y, running, time, accent } = spec;
    box(ctx, { x, y, z: 0, rx: 0.66, ry: 0.54, tall: 4, colour: '#a69d8b' });
    box(ctx, { x, y, z: 4, rx: 0.54, ry: 0.44, tall: 16, colour: '#dbd0b7' });
    drawTimberFrame(ctx, { a: [x - 0.54, y + 0.44], b: [x + 0.54, y + 0.44], z0: 4, z1: 20, posts: 3 }, lodScale);
    box(ctx, { x, y, z: 20, rx: 0.38, ry: 0.34, tall: 11, colour: '#e3d9c3' });
    poly(ctx, [P(x - 0.14, y + 0.35, 23), P(x + 0.14, y + 0.35, 23), P(x + 0.14, y + 0.35, 29), P(x - 0.14, y + 0.35, 29)], running ? '#ffe59c' : '#656c6a');
    const apex = drawRoof(ctx, { x, y, rx: 0.46, ry: 0.42, baseZ: 31, height: 9, roofHex: accent, style: 'hip' }, lodScale);
    const top = [apex[0], apex[1] - 11];
    ctx.save(); ctx.strokeStyle = '#5a4630'; ctx.lineWidth = 1.8;
    ctx.beginPath(); ctx.moveTo(apex[0], apex[1] + 2); ctx.lineTo(top[0], top[1]); ctx.stroke();
    const arm = (len: number, ang: number, col: string|CanvasGradient|CanvasPattern) => {
      const ex = top[0] + Math.cos(ang) * len;
      const ey = top[1] + 3 + Math.sin(ang) * len;
      ctx.strokeStyle = '#735334'; ctx.lineWidth = 2.2;
      ctx.beginPath(); ctx.moveTo(top[0], top[1] + 3); ctx.lineTo(ex, ey); ctx.stroke();
      ctx.fillStyle = col; ctx.beginPath(); ctx.arc(ex, ey, 2.4, 0, 7); ctx.fill();
    };
    arm(11, running ? Math.sin(time * 2.2) * 0.65 - 0.35 : -0.45, running ? '#e3b34c' : '#8b8a7c');
    arm(-10, running ? Math.cos(time * 1.7) * 0.65 + 0.35 : 0.45, running ? '#d6614a' : '#8b8a7c');
    ctx.restore();
  },
  observatory(ctx, spec, lodScale: number) {
    const { x, y, running, time, accent } = spec;
    cylinder(ctx, { x, y, z: 0, rx: 0.64, ry: 0.64, tall: 4, colour: '#a69e8e' }, lodScale);
    box(ctx, { x: x - 0.48, y: y - 0.12, z: 4, rx: 0.28, ry: 0.28, tall: 12, colour: '#d9d1be' });
    drawRoof(ctx, { x: x - 0.48, y: y - 0.12, rx: 0.33, ry: 0.33, baseZ: 16, height: 7, roofHex: shade(accent, -10), style: 'hip' }, lodScale);
    cylinder(ctx, { x, y, z: 4, rx: 0.48, ry: 0.48, tall: 16, colour: '#e2dccd', bandHex: '#b8b09f' }, lodScale);
    poly(ctx, [P(x - 0.12, y + 0.46, 9), P(x + 0.12, y + 0.46, 9), P(x + 0.12, y + 0.46, 16), P(x - 0.12, y + 0.46, 16)], running ? '#ffe6a3' : '#636c74');
    drawDome(ctx, { x, y, rx: 0.50, ry: 0.50, baseZ: 20, height: 17, roofHex: shade(accent, 6), finial: true });
    const shift = running ? Math.sin(time * 0.7) * 0.14 : 0;
    const s0 = P(x + 0.28 + shift, y + 0.16 - shift, 21);
    const s1 = P(x + 0.12 + shift * 0.6, y + 0.06 - shift * 0.6, 35);
    ctx.save(); ctx.strokeStyle = '#323a42'; ctx.lineWidth = 2.8; ctx.lineCap = 'round';
    ctx.beginPath(); ctx.moveTo(s0[0], s0[1]); ctx.lineTo(s1[0], s1[1]); ctx.stroke();
    if (running) {
      ctx.strokeStyle = '#d8b45c'; ctx.lineWidth = 1.6;
      ctx.beginPath(); ctx.moveTo(s1[0], s1[1] + 2); ctx.lineTo(s1[0] + 6, s1[1] - 4); ctx.stroke();
    }
    ctx.restore();
  },
  mill(ctx, spec, lodScale: number, reducedMotion: boolean) {
    const { x, y, running, time, accent } = spec;
    box(ctx, { x, y, z: 0, rx: 0.77, ry: 0.53, tall: 4, colour: '#b3a382' });
    box(ctx, { x, y, z: 4, rx: 0.66, ry: 0.44, tall: 20, colour: '#d5c59d' });
    for (const dx of [-0.59, -0.16, 0.52]) box(ctx, { x: x + dx, y: y + 0.45, z: 4, rx: 0.028, ry: 0.026, tall: 20, colour: '#846747' });
    poly(ctx, [P(x + 0.02, y + 0.45, 8), P(x + 0.32, y + 0.45, 8), P(x + 0.32, y + 0.45, 18), P(x + 0.02, y + 0.45, 18)], running ? '#ffe4a0' : '#686c61');
    drawRoof(ctx, { x, y, rx: 0.77, ry: 0.56, baseZ: 24, height: 15, roofHex: accent, style: 'gableX', wallHex: '#d5c59d' }, lodScale);
    box(ctx, { x: x + 0.23, y: y - 0.27, z: 29, rx: 0.11, ry: 0.12, tall: 16, colour: '#87766b' });
    box(ctx, { x: x + 0.23, y: y - 0.27, z: 43, rx: 0.14, ry: 0.15, tall: 3, colour: '#a39482' });
    stationWheel(ctx, x - 0.38, y + 0.57, running ? time * 1.4 : 0.4);
    if (running) drawSmoke(ctx, P(x + 0.23, y - 0.27, 47), time, 0, reducedMotion);
  },
};

function stationPennants(ctx: CanvasRenderingContext2D, x: number, y: number, jobs: Job[]) {
  const recent = jobs.filter(j => j.finished).slice(0, 5).reverse();
  if (!recent.length) return;
  const left = P(x - 0.57, y + 0.95, 13);
  const right = P(x + 0.59, y + 0.95, 13);
  ctx.strokeStyle = '#65553b'; ctx.lineWidth = 1.1;
  ctx.beginPath(); ctx.moveTo(left[0], left[1] + 13); ctx.lineTo(...left); ctx.lineTo(...right); ctx.lineTo(right[0], right[1] + 13); ctx.stroke();
  const colors: Record<string, string> = { succeeded: '#397e55', failed: '#b14836', abandoned: '#b86e33' };
  recent.forEach((job, i) => {
    const pt = P(x - 0.52 + i * 0.224, y + 0.95, 13);
    poly(ctx, [pt, [pt[0] + 5.5, pt[1] + 2.7], [pt[0] + 2.8, pt[1] + 8]], (job.state && colors[job.state]) || '#8b8a7c');
  });
}

function stationActivity(ctx: CanvasRenderingContext2D, x: number, y: number, group: Workflow) {
  const waiting = group.jobs.filter(job => job.state === 'queued').length;
  for (let i = 0; i < Math.min(waiting, 4); i++) {
    const dx = x + 0.64 + (i % 2) * 0.22;
    const dy = y - 0.32 + Math.floor(i / 2) * 0.22;
    box(ctx, { x: dx, y: dy, z: 0, rx: 0.10, ry: 0.10, tall: 6, colour: '#b18c52' });
    box(ctx, { x: dx, y: dy, z: 6, rx: 0.028, ry: 0.10, tall: 1, colour: '#ecd1a0' });
  }
}

const STATION_ACCENTS = ['#698988', '#6c8294', '#71895f', '#987955'];

export function drawStation(env: RenderEnv, station: Station, townId: TownId, t: number) {
  const { ctx, cam, hits, state, reducedMotion } = env;
  const { group, x, y } = station;
  const running = group.state === 'running';
  const time = reducedMotion ? 0 : t + (station.seed % 97);
  const selected = state.inspect?.kind === 'operation' && state.inspect.townId === townId && state.inspect.name === group.name;
  const [px, py] = P(x, y);
  ctx.fillStyle = 'rgba(187,167,124,.40)'; ctx.beginPath(); ctx.ellipse(px, py, 36, 18, 0, 0, 7); ctx.fill();
  if (selected) {
    ctx.strokeStyle = '#ffe49a'; ctx.lineWidth = 2.5;
    ctx.beginPath(); ctx.ellipse(px, py, 40, 20, 0, 0, 7); ctx.stroke();
  }
  const kind = stationKind(group.name, station.seed);
  const renderer = STATION_WORKSHOP_RENDERERS[kind] || STATION_WORKSHOP_RENDERERS.mill;
  withGroundShadow(ctx, {x, y, rx: 0.7, ry: 0.6, height: kind === 'windmill' ? 42 : 36}, () =>
    renderer(ctx, { x, y, running, time, accent: STATION_ACCENTS[station.seed % STATION_ACCENTS.length] }, cam.scale, reducedMotion));
  if (group.state !== 'idle') stationSignal(ctx, x - 0.59, y + 0.49, group.state, time);
  stationActivity(ctx, x, y, group);
  stationPennants(ctx, x, y, group.jobs);
}
