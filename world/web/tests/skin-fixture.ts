import { testState } from './state-fixture';
import { buildSkinIsoKit } from '../src/skin-geometry';
import { createHitRegistry } from '../src/hit-testing';
import type { Compound, World } from '../src/world-types';

export function makeStubCtx() {
  let calls = 0;
  const paints = new Set<string>();
  const noop = () => { calls++; };
  const target = {
    get calls() { return calls; },
    get paints() { return paints; },
    fillStyle: '',
    strokeStyle: '',
    createRadialGradient: () => ({ addColorStop: noop }),
    measureText: (s: string) => ({ width: s.length * 7 }),
    lineWidth: 1,
    globalAlpha: 1,
  };
  return new Proxy(target, {
    get(t, prop) {
      if (prop in t) return Reflect.get(t, prop);
      return noop;
    },
    set(t, prop, value) {
      if ((prop === 'fillStyle' || prop === 'strokeStyle') && typeof value === 'string' && value) paints.add(value.toLowerCase());
      return Reflect.set(t, prop, value);
    },
  }) as unknown as CanvasRenderingContext2D & { calls: number; paints: Set<string> };
}

export function testGeometry(ctx: CanvasRenderingContext2D) {
  const state = testState();
  const cam = Object.assign(state.cam, { x: 400, y: 300, w: 800, h: 600 });
  return buildSkinIsoKit({ ctx, cam, state, canvas: ctx.canvas, hits: createHitRegistry(), nowMs: 0, reducedMotion: false });
}

const styles = ['foundry', 'citadel', 'atelier', 'archive', 'guildhall'];
const distArchs = ['foundry', 'atelier', 'archive', 'watchtower', 'granary', 'powerhouse', 'belfry', 'civic_lhouse'];
const workerPaint = { hs: {name: 'Codex', glow: '#aac', cloak: '#678', color: '#38d9f5'} };
const idlePaint = { hs: {...workerPaint.hs, color: '#71879e'} };
const bounds = { x1: -5, x2: 5, y1: -5, y2: 5 };
const lane = { lane: 'A', state: 'running', crew: [] };
const compounds = styles.map((archStyle, idx) => ({
  pf: { factory: `repo-${idx}` }, ageDays: 0, vitality: 1, dormancy: 0, outerR: 3, liveOuterR: 3, bounds,
  approaches: [], districtMap: new Map(), hotDistricts: new Set<string>(), secondaryScaffolds: [], yardExtra: 0,
  liveMode: true, epochMs: null, isWorking: true, metaActive: false,
  peakZ: 0, townId: String(idx), appearanceSeed: idx, cx: idx * 8, cy: 0, maturity: idx === 1 ? 1.4 : 0.65, archStyle,
  ruin: idx === 4 ? 0.85 : 0,
  f: {factory: `repo-${idx}`, kind: idx === 0 ? 'factory' : 'repo', active: idx === 0, stalled: idx === 3 ? 'stalled' : null},
  snap: {totalCommits: 10, keptChanges: 0, folders: {}, founded: true, totalLoc: 50000},
  districts: distArchs.map((arch, di) => ({
    name: `d-${di}`, idx: di, x: idx * 8 + di, y: 2, radius: 1.1, locAtT: 12000, roadGrade: di % 3,
    weight: 1, masonry: 0.6, fresh: true, filesAtT: 10, commitsAtT: 2, arch, road: [[idx * 8, 0], [idx * 8 + di, 2]],
    subs: [{arch, tier: 1, roofH: 8, shape: 'box', roofStyle: 'gableX', townStyle: archStyle, seed: idx, chimney: false, stories: 1, fresh: true, roof: '#648', peakZ: 28, x: idx * 8 + di, y: 2, rx: 0.5, ry: 0.5, tall: 20, isMain: true, masonry: 0.6}],
  })),
  sites: [{
    x: idx * 8 + 1.5, y: -1.5, k: 0, progress: 0.6, isQuiet: false, stepLabel: 'build',
    district: null, activeStage: 0, totalStages: 1, isVerifier: false, loopIter: 0, jobTitle: 'build', l: lane, activeMembers: [{step: 'build'}], touchedDistricts: [],
    allRoads: [[[idx * 8, 0], [idx * 8 + 1.5, -1.5]]],
    camp: {compact: false, lit: true, x: idx * 8 + 2.2, y: -1.8, road: [[idx * 8 + 1.5, -1.5], [idx * 8 + 2.2, -1.8]], seats: [], benches: []},
  }],
  camp: {compact: false, lit: true, x: idx * 8 - 1.5, y: 1.5, road: [[idx * 8, 0], [idx * 8 - 1.5, 1.5]], seats: [{x: 0, y: 0, m: {step: "build"}, l: lane, townId: String(idx), k: 0, j: 0, ang: 0, multiLane: false, laneIdle: false, color: "#333", hair: "#654", seed: idx}], benches: [{pts: [[0, 0], [1, 0]], stone: false}]},
  epics: [{x: 1, y: 1, number: 1, title: 'Epic'}],
  carts: [{n: 0, x: 1, y: -1, number: 2, title: 'Wait'}],
  barn: {extra: 1, x: -1, y: 1, total: 5},
  yardStacks: [{idx: 0, x: 2, y: 2, name: 'feat', total: 4, delivered: 3, bad: 0, color: '#4c8452'}],
  yardCrates: [{x: 2.3, y: 2.1, n: 0, h: {delivered: true, status: 'done', title: 'Job'}}],
  stations: [{seed: idx, x: -2, y: -1, group: {name: 'ci', state: 'running', jobs: []}}],
  expeditionCamps: [{x: 3, y: -2, e: {run: 'run', title: 'Exp', step: 'run'}}],
  exps: [{x: 3, y: -2, e: {run: 'run', title: 'Exp', step: 'run'}}],
  extWorking: [{townId: String(idx), seed: idx, x: 0.5, y: 0.5, a: {id: 'e1', title: 'Agent'}, ...workerPaint}],
  extBench: {townId: String(idx), postX: -2, postY: 2, overflow: 0, allIdle: [], x: -2, y: 2, pts: [[-2, 2], [-1, 2]], seats: [{townId: String(idx), seed: idx, x: -1.5, y: 2, a: {id: 'e2', title: 'Idle'}, ...idlePaint}]},
  rubble: [{s: 0.1, h: 2, tone: '#777', x: 0.3, y: 0.3, scale: 1}],
  wildFlora: [{kind: 'bush', seed: idx, x: -0.3, y: 0.4, scale: 1}],
  pipeline: {
    mainCi: idx === 0 ? 'failing' : 'passing',
    backlogDepot: { x: idx * 8 - 3.2, y: 2.5, total: 12, readyCount: 3, tier: 2, items: [{ number: 101, title: 'Fix perf', priority: 'p0', priorityRank: 0 }] },
    prYard: { x: idx * 8 + 3.2, y: -2.5, total: 2, overflow: 0, hasFailing: idx === 0, hasReady: true, hasChecking: false, bays: [{ number: 42, title: 'Ship sockets', url: 'https://github.com/o/r/pull/42', branch: 'feat/sockets', ci: idx === 0 ? 'failing' : 'passing', slot: 0, bayState: idx === 0 ? 'failing' : 'ready', ribbonColor: '#38bdf8', stale: false }] },
    mergeGate: { x: idx * 8 + 1.4, y: -3.6, total: 1, cooling: false, activeCheck: true, recentMergePulse: 0.4, entries: [{ position: 1, state: 'AWAITING_CHECKS', prNumber: 41, branch: 'feat/gate', ribbonColor: '#f59e0b' }] },
    releaseBeacon: { x: idx * 8 - 1.2, y: -4.2, tag: 'v0.4.0', recent: true },
    scrapyard: { x: idx * 8 + 3.4, y: 1.2, intensity: 0.8, failures: [{ source: 'outcome', id: 'f1', title: 'Build fail', kind: 'run', atMs: 0, ageHours: 2 }] },
    districtHeat: new Map([['d-0', 0.8]]),
  },
  pipelineRoads: [[[idx * 8, 0], [idx * 8 + 3.2, -2.5]]],
}) satisfies Compound);
export const world = {
  compounds, bounds: { minX: -5, minY: -5, maxX: 45, maxY: 5, topZ: 80 }, epochMs: null, liveMode: true,
  freeNodes: [],
  trees: [[1, 1, 0], [2, 1, 1], [3, 1, 2]],
  repoRoads: [{r: {from: 'repo-0', to: 'repo-1'}, mid: [4, 0], dormancy: 0, inBackbone: true, id: 'r1', onGround: true, live: true, kind: 'submodule', grade: 2, ruin: 0, pts: [[0, 0], [8, 0]], fromTownId: '0', toTownId: '1', fromComp: compounds[0], toComp: compounds[1]}],
  metas: [{x: 4, y: -5, visible: true, townId: '9', depth: 1, f: {factory: 'meta', active: true}, pf: {factory: 'meta'}, activeCrew: [], targets: [], metaSeats: [], liveMode: true, epochMs: null, on: true, failed: false, bounds}],
} satisfies World;
