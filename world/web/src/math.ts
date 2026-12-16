/** Pure seeded PRNG, noise, color blending, geometry, and town sizing helpers. */
import type { CrewMember, Lane } from './activity-types.js';

export function strSeed(s: string) {
  let h = 2166136261 >>> 0;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return h >>> 0;
}

export function prng(seed: number) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6D2B79F5) >>> 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t ^= t + Math.imul(t ^ (t >>> 7), 61 | t);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

export function hash2(x: number, y: number) {
  const n = Math.sin(x * 127.1 + y * 311.7) * 43758.5453;
  return n - Math.floor(n);
}

export function vnoise(x: number, y: number) {
  const ix = Math.floor(x);
  const iy = Math.floor(y);
  const fx = x - ix;
  const fy = y - iy;
  const u = fx * fx * (3 - 2 * fx);
  const v = fy * fy * (3 - 2 * fy);
  const a = hash2(ix, iy);
  const b = hash2(ix + 1, iy);
  const c = hash2(ix, iy + 1);
  const d = hash2(ix + 1, iy + 1);
  return (a * (1 - u) + b * u) * (1 - v) + (c * (1 - u) + d * u) * v;
}

export function locWeight(loc: number) {
  const n = Math.max(0, Number(loc || 0));
  const raw = Math.pow(n / 500000, 0.48);
  return raw <= 1.15 ? raw : 1.15 + Math.log1p((raw - 1.15) * 1.3) * 0.52;
}

export function townMaturity(loc: number) {
  const n = Math.max(0, Number(loc || 0));
  const base = Math.pow(n / 1500000, 0.48);
  // Keep small and medium repos (<60k LOC) compact while letting >100k LOC codebases
  // reach towers, keeps, and walled-city stature without needing a million lines.
  const boost = n > 60000 ? Math.pow((n - 60000) / 340000, 0.55) * 0.52 : 0;
  const raw = base + boost;
  return raw <= 1.15 ? raw : 1.15 + Math.log1p((raw - 1.15) * 1.4) * 0.58;
}

export function townRx(m: number) { return 0.44 + m * 2.15; }
export function townTall(m: number) { return Math.round(8 + m * 86); }
export function townWallR(m: number) { return m >= 0.78 ? townRx(m) + 1.25 + Math.min(0.85, (m - 0.78) * 0.55) : 0; }
export function townCoreR(m: number) { return m >= 0.78 ? townWallR(m) + 0.95 : townRx(m) + 1.05 + m * 0.85; }
/** The ground occupied by the hall, its wings or its outer wall, as it grows. */
export function townFootprintR(m: number) {
  if (m < 0.28) return (townRx(m) * 1.08 + 0.18) * Math.SQRT2;
  return Math.max(townCoreR(m), townWallR(m) * Math.SQRT2 + 0.75);
}
export function townMetrics(m: number) { return { rx: townRx(m), tall: townTall(m), wallR: townWallR(m), coreR: townCoreR(m), apexZ: townApexZ(m) }; }

export function wallCornerOffsets(wr: number) {
  return [[-wr, -wr, -0.4], [wr, -wr, 0], [-wr, wr, 0], [wr, wr, 0.4]];
}

export function townApexZ(m: number) {
  const plinth = m >= 0.24 ? Math.round(3 + m * 10) : 0;
  const tall = townTall(m);
  const roofH = Math.round(10 + m * 30);
  if (m >= 1.35) {
    const k1 = Math.round(28 + (m - 0.78) * 34);
    const k2 = Math.round(24 + (m - 1.35) * 28);
    return plinth + tall + Math.round(roofH * 0.42) + k1 + k2 + Math.round(28 + m * 14);
  }
  if (m >= 0.78) {
    const k1 = Math.round(26 + (m - 0.78) * 36);
    return plinth + tall + Math.round(roofH * 0.42) + k1 + Math.round(24 + m * 14);
  }
  if (m >= 0.42) {
    return Math.max(plinth + tall + roofH, plinth + tall + 20 + Math.round(m * 22) + Math.round(15 + m * 9));
  }
  return plinth + tall + roofH;
}

export function shade(col: string, by: number) {
  let r;
  let g;
  let b;
  if (col && col[0] === '#') {
    const n = parseInt(col.slice(1), 16);
    r = (n >> 16) & 255;
    g = (n >> 8) & 255;
    b = n & 255;
  } else {
    const m = String(col || '').match(/\d+/g) || [128, 128, 128];
    r = +m[0];
    g = +m[1];
    b = +m[2];
  }
  const cl = (v: number) => Math.max(0, Math.min(255, Math.round(v + by))).toString(16).padStart(2, '0');
  return '#' + cl(r) + cl(g) + cl(b);
}

export function mixHex(a: string, b: string, t: number) {
  const k = Math.max(0, Math.min(1, t));
  if (k <= 0.001) return a;
  const na = parseInt(String(a || '#888888').slice(1), 16);
  const nb = parseInt(String(b || '#888888').slice(1), 16);
  const ch = (s: number) => Math.round(((na >> s) & 255) * (1 - k) + ((nb >> s) & 255) * k).toString(16).padStart(2, '0');
  return '#' + ch(16) + ch(8) + ch(0);
}

export function weatherHex(col: string, dormancy: number, target = '#6d756b', strength = 0.86) {
  if (!dormancy || dormancy <= 0.01) return col;
  const d = Math.max(0, Math.min(1, dormancy));
  const w = (d * 0.72 + d * d * 0.28) * strength;
  return mixHex(col, target, w);
}

/** Distance from point (px, py) to line segment [ax, ay, bx, by]. */
export function distPtSeg(px: number, py: number, seg: number[]) {
  const [ax, ay, bx, by] = seg;
  const dx = bx - ax;
  const dy = by - ay;
  const l2 = dx * dx + dy * dy;
  if (!l2) return Math.hypot(px - ax, py - ay);
  const u = Math.max(0, Math.min(1, ((px - ax) * dx + (py - ay) * dy) / l2));
  return Math.hypot(px - (ax + u * dx), py - (ay + u * dy));
}

export function crewOf(l: Lane): CrewMember[] {
  if (l.crew && l.crew.length) return l.crew;
  return [{
    step: l.step || 'step',
    kind: 'agent',
    graphKind: 'step',
    active: l.state === 'running',
    stage: 0,
    parallel: null,
    recent: l.recent || [],
  }];
}

export function stageGroups(members: CrewMember[]) {
  const groups: { stage: number; parallel: CrewMember['parallel']; items: { m: CrewMember; j: number }[] }[] = [];
  for (let j = 0; j < members.length; j++) {
    const m = members[j];
    const st = m.stage != null ? m.stage : j;
    let g = groups.find(item => item.stage === st);
    if (!g) {
      g = { stage: st, parallel: m.parallel, items: [] };
      groups.push(g);
    }
    g.items.push({ m, j });
  }
  return groups;
}
