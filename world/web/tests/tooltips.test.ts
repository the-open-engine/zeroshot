import { townIdOf } from '../src/repository-bindings';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { badgeHtml } from '../src/agent-badges';
import { branchLabel } from '../src/branch-labels';
import { createHitRegistry, hitAt, hitId } from '../src/hit-testing';
import { toScreen } from '../src/iso-primitives';
import { buildCompoundVillageFrame } from '../src/village-model';
import { registerVillageHits } from '../src/village-render';
import { registerWorldHits } from '../src/world-hits';
import {
  createHoverTip,
  TIP_HANDOFF_GRACE_MS,
  TIP_INTENT_DELAY_MS,
  TIP_MIN_SETTLED_MS,
} from '../src/hover-tip';
import {
  createHudTooltip,
  HUD_TIP_DELAY_MS,
  HUD_TIP_HANDOFF_MS,
  HUD_TIP_MIN_SETTLED_MS,
} from '../src/hud-tooltip';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { isRedundantPillTooltip, resolvePillTooltip, resolveTooltip, tooltipSignature } from '../src/tooltip-content';
import { computeAnchoredTipPos, computePointerTipPos } from '../src/tooltip-position';
import type { SnapshotData } from '../src/types';
import type { QuarterNode } from '../src/village-model';
import type { Selection } from '../src/world-types';
import { testState } from './state-fixture';

const collisionFixture = JSON.parse(
  readFileSync(new URL('fixtures/agent-collisions.json', import.meta.url), 'utf8'),
) as SnapshotData;

function buildFixtureState() {
  const state = Object.assign(testState({ chat: true, localActions: false, recording: false }), structuredClone(collisionFixture));
  state.factories[0].folders = [{ name: 'src', files: 12, loc: 2400 }];
  state.factories[0].operations = { workflows: [{ name: 'review-map', state: 'running', jobs: [] }] };
  state.relations = [{ from: state.factories[0].factory, to: 'other-repo', grade: 2, forward: { count: 3, files: ['src/world.ts'] } }];
  state.factories.push({ factory: 'other-repo', kind: 'repo', folders: [{ name: 'lib', files: 4, loc: 300 }] });
  state.world = buildWorld(state, createLayoutCache(), Date.parse(collisionFixture.at));
  return state;
}

test('resolveTooltip gives identical canonical output for floating pills and canvas hits', () => {
  const state = buildFixtureState();
  const nowMs = Date.parse(collisionFixture.at);
  const comp = state.world!.compounds.find(c => c.townId === townIdOf(state.factories[0]))!;

  // Factory pill (bare selection) vs canvas hit (stale/different sub) produce identical copy without click hints.
  const facPill = resolveTooltip(state, { kind: 'factory', townId: townIdOf(state.factories[0]) }, { nowMs });
  const facCanvas = resolveTooltip(state, { kind: 'factory', townId: townIdOf(state.factories[0]), label: comp.f.factory, sub: '' }, { nowMs });
  assert.deepEqual(facPill, facCanvas);
  assert.equal(facPill?.title, comp.f.factory);
  assert.equal(facPill?.hint, undefined);

  // External agent pill (no label/sub) matches working agent details without repetitive click hint.
  const extPill = resolveTooltip(state, { kind: 'external', agentId: 'claude-builder', townId: townIdOf(state.factories[0]) }, { nowMs });
  assert.equal(extPill?.title, 'Claude builder');
  assert.match(extPill?.sub || '', /^claude · /i);
  assert.equal(extPill?.hint, undefined);

  // Site pill resolves lane details; hauling villager preserves hauling subtitle and distinct signature.
  const sitePill = resolveTooltip(state, { kind: 'site', townId: townIdOf(state.factories[0]), k: 0 }, { nowMs });
  assert.match(sitePill?.title || '', /Lane /);
  const hauler = resolveTooltip(state, { kind: 'site', townId: townIdOf(state.factories[0]), k: 0, label: 'Lane 1 · build', sub: 'hauling to src/' }, { nowMs });
  assert.equal(hauler?.sub, 'hauling to src/');
  assert.notEqual(tooltipSignature(sitePill), tooltipSignature(hauler));

  // Operation, expedition, collision, and road pills all resolve rich tooltips without hit.label.
  const opPill = resolveTooltip(state, { kind: 'operation', townId: townIdOf(state.factories[0]), name: 'review-map' }, { nowMs });
  assert.equal(opPill?.title, 'Review map');
  assert.equal(opPill?.sub, 'running');

  const exp = state.expeditions[0];
  const expPill = resolveTooltip(state, { kind: 'expedition', exp }, { nowMs });
  assert.equal(expPill?.title, exp.title);
  assert.match(expPill?.sub || '', /standalone run/);

  const colId = state.collisions![0].id;
  const colPill = resolveTooltip(state, { kind: 'collision', collisionId: colId, townId: townIdOf(state.factories[0]) }, { nowMs });
  assert.equal(colPill?.title, 'File collision');
  assert.match(colPill?.sub || '', /Claude builder.*Codex builder.*src\/world\.ts/);

  const road = state.world!.repoRoads[0];
  assert.equal(resolveTooltip(state, { kind: 'road', roadId: road.id }, { nowMs }), null);

  // Folder pill and canvas folder hit both include file count and line count.
  const d = comp.districts[0];
  const dirPill = resolveTooltip(state, { kind: 'folder', townId: townIdOf(state.factories[0]), folder: d }, { nowMs });
  const dirCanvas = resolveTooltip(state, { kind: 'folder', townId: townIdOf(state.factories[0]), folder: d, label: `${d.name}/`, sub: '12 files' }, { nowMs });
  assert.deepEqual(dirPill, dirCanvas);
  assert.match(dirPill?.sub || '', /12 files · 2\.4k lines/);

  // Active-file beacon pill without quarter looks up QuarterNode metadata from villageFrames.
  const qFile = {
    id: 'f1', townId: townIdOf(state.factories[0]), kind: 'file', path: 'src/world.ts', label: 'world.ts',
    wx: 0, wy: 0, worldR: 0.4, worldScale: 1, depth: 2, tier: 1, alpha: 1,
    files: 1, loc: 420, hot: true, activeFiles: ['src/world.ts'], agents: ['Claude'],
  } as QuarterNode;
  state.villageFrames = new Map([[townIdOf(state.factories[0]), { townId: townIdOf(state.factories[0]), repo: comp.f.factory, maxDepth: 2, nodes: [qFile], zones: [], roads: [], overflows: [], districtUnfold: new Map(), transitioning: false, prefetch: false, missing: [] }]]);
  const beaconTip = resolveTooltip(state, { kind: 'file', townId: townIdOf(state.factories[0]), filePath: 'src/world.ts' }, { nowMs });
  const crateTip = resolveTooltip(state, { kind: 'file', townId: townIdOf(state.factories[0]), filePath: 'src/world.ts', quarter: qFile }, { nowMs });
  assert.deepEqual(beaconTip, crateTip);
  assert.equal(beaconTip?.title, 'src/world.ts');
  assert.match(beaconTip?.sub || '', /420 lines · TypeScript · active: Claude/);
  assert.equal(beaconTip?.mono, true);

  // Queue and category strip trailing click-instruction boilerplate instead of emitting gesture hints.
  const qTip = resolveTooltip(state, { kind: 'queue', townId: townIdOf(state.factories[0]), label: 'Waiting queue (4)', sub: 'Click to view queued issues' }, { nowMs });
  assert.equal(qTip?.sub, undefined);
  assert.equal(qTip?.hint, undefined);
  const catTip = resolveTooltip(state, { kind: 'category', townId: townIdOf(state.factories[0]), category: 'feat', label: 'feat (3)', sub: '2 delivered · 1 bad · click to filter history' }, { nowMs });
  assert.equal(catTip?.sub, '2 delivered · 1 bad');
  assert.equal(catTip?.hint, undefined);
});

test('resolveTooltip omits idle/filler copy and resolves individual PR bays, releases, merge queue, and failures', () => {
  const state = buildFixtureState();
  const nowMs = Date.parse(collisionFixture.at);
  const idleComp = state.world!.compounds[1];
  idleComp.snap.totalLoc = 12400;
  idleComp.ageDays = 2;

  const idleTip = resolveTooltip(state, { kind: 'factory', townId: idleComp.townId }, { nowMs });
  assert.equal(idleTip?.title, 'other-repo');
  assert.doesNotMatch(idleTip?.sub || '', /\b(idle|repo)\b/i);
  assert.match(idleTip?.sub || '', /12k lines/);
  assert.match(idleTip?.sub || '', /last commit 2d ago/);

  idleComp.f.error = 'permission denied on git status';
  assert.equal(resolveTooltip(state, { kind: 'factory', townId: idleComp.townId }, { nowMs })?.sub, 'permission denied on git status');
  idleComp.f.error = undefined;

  const comp = state.world!.compounds.find(c => c.townId === townIdOf(state.factories[0]))!;
  comp.pipeline = {
    mainCi: 'passing',
    districtHeat: new Map(),
    backlogDepot: { x: 0, y: 0, total: 3, readyCount: 0, tier: 1, items: [{ number: 77, title: 'Trim redundant tooltips' }] },
    prYard: {
      x: 0, y: 0, total: 2, overflow: 0, hasFailing: true, hasReady: true, hasChecking: false,
      bays: [
        { number: 42, title: 'Fix hover hitboxes', branch: 'fix/hover', url: 'https://example.com/pr/42', ci: 'passing', slot: 0, bayState: 'ready', ribbonColor: null, stale: false },
        { number: 43, title: 'Broken lint', branch: 'fix/lint', url: 'https://example.com/pr/43', ci: 'failing', slot: 1, bayState: 'failing', ribbonColor: null, stale: false },
      ],
    },
    mergeGate: { x: 0, y: 0, total: 1, cooling: false, activeCheck: true, recentMergePulse: 0, entries: [{ position: 1, state: 'checking', prNumber: 42, title: 'Fix hover hitboxes' }] },
    releaseBeacon: { x: 0, y: 0, tag: 'v0.9.0', name: 'v0.9.0', publishedAt: new Date(nowMs - 3 * 3600_000).toISOString(), recent: true },
    scrapyard: { x: 0, y: 0, intensity: 1, failures: [{ source: 'outcome', id: 'f1', title: 'e2e-actions timed out', kind: 'ci', atMs: nowMs - 600_000, ageHours: 0.17 }] },
  };

  // Individual PR bay resolves its own PR number, state, and title instead of generic Pull requests summary.
  assert.deepEqual(resolveTooltip(state, { kind: 'pr', townId: townIdOf(state.factories[0]), prNumber: 42 }, { nowMs }), {
    title: 'PR #42 · ready',
    sub: 'Fix hover hitboxes',
  });
  assert.deepEqual(resolveTooltip(state, { kind: 'pr', townId: townIdOf(state.factories[0]) }, { nowMs }), {
    title: 'Pull requests (2)',
    sub: 'CI failing',
  });

  // Release omits "Latest release" filler when name equals tag; shows published age instead.
  const relTip = resolveTooltip(state, { kind: 'release', townId: townIdOf(state.factories[0]) }, { nowMs });
  assert.equal(relTip?.title, 'Release v0.9.0');
  assert.doesNotMatch(relTip?.sub || '', /Latest release/i);
  assert.match(relTip?.sub || '', /3h ago/);

  // Scrapyard shows latest failure title; Merge Queue names front PR; Backlog names top queued item when 0 ready.
  assert.equal(resolveTooltip(state, { kind: 'scrapyard', townId: townIdOf(state.factories[0]) }, { nowMs })?.sub, 'e2e-actions timed out');
  assert.equal(resolveTooltip(state, { kind: 'mergequeue', townId: townIdOf(state.factories[0]) }, { nowMs })?.sub, 'Checking #42 · Fix hover hitboxes');
  assert.equal(resolveTooltip(state, { kind: 'backlog', townId: townIdOf(state.factories[0]) }, { nowMs })?.sub, '#77 Trim redundant tooltips');
});

test('resolvePillTooltip suppresses redundant floating pills while preserving tooltips that add hidden info', () => {
  const state = buildFixtureState();
  const nowMs = Date.parse(collisionFixture.at);
  const comp = state.world!.compounds.find(c => c.townId === townIdOf(state.factories[0]))!;
  const d = comp.districts[0];

  // Town and top-level directory pills already show name + LoC; suppress unless errored.
  assert.equal(resolvePillTooltip(state, { kind: 'factory', townId: townIdOf(state.factories[0]) }, `${comp.f.factory} 2.4k`, { nowMs }), null);
  comp.f.error = 'git index locked';
  assert.equal(resolvePillTooltip(state, { kind: 'factory', townId: townIdOf(state.factories[0]) }, `${comp.f.factory} error`, { nowMs })?.sub, 'git index locked');
  comp.f.error = undefined;
  assert.equal(resolvePillTooltip(state, { kind: 'folder', townId: townIdOf(state.factories[0]), folder: d }, 'src/ 2.4k', { nowMs }), null);

  // Ward pill suppresses flat top-level dir, but keeps nested sub-module (reveals parent), active ward, and +N more overflow.
  const flatWard = { id: 'w1', townId: townIdOf(state.factories[0]), kind: 'ward', path: 'docs', label: 'docs/', files: 4, loc: 400, activeFiles: [], agents: [], hot: false } as unknown as QuarterNode;
  const nestedWard = { id: 'w2', townId: townIdOf(state.factories[0]), kind: 'ward', path: 'web/src', label: 'src/', files: 40, loc: 18000, activeFiles: [], agents: [], hot: false } as unknown as QuarterNode;
  assert.equal(resolvePillTooltip(state, { kind: 'ward', townId: townIdOf(state.factories[0]), wardId: 1, wardPath: 'docs', quarter: flatWard }, 'docs/ 400', { nowMs }), null);
  assert.equal(resolvePillTooltip(state, { kind: 'ward', townId: townIdOf(state.factories[0]), wardId: 2, wardPath: 'web/src', quarter: nestedWard }, 'src/ 18k', { nowMs })?.title, 'web/src/');
  assert.equal(resolvePillTooltip(state, { kind: 'ward', townId: townIdOf(state.factories[0]), wardId: 1, wardPath: 'docs', quarter: flatWard }, '+4 more', { nowMs })?.title, 'docs/');

  // Cold file pill suppresses; hot file pill and active-file beacon keep tooltip.
  const coldFile = { id: 'f0', townId: townIdOf(state.factories[0]), kind: 'file', path: 'src/a.ts', label: 'a.ts', files: 1, loc: 90, hot: false, activeFiles: [], agents: [] } as unknown as QuarterNode;
  const hotFile = { id: 'f1', townId: townIdOf(state.factories[0]), kind: 'file', path: 'src/world.ts', label: 'world.ts', files: 1, loc: 420, hot: true, activeFiles: ['src/world.ts'], agents: ['Claude'] } as unknown as QuarterNode;
  assert.equal(resolvePillTooltip(state, { kind: 'file', townId: townIdOf(state.factories[0]), filePath: 'src/a.ts', quarter: coldFile }, 'a.ts 90', { nowMs }), null);
  assert.match(resolvePillTooltip(state, { kind: 'file', townId: townIdOf(state.factories[0]), filePath: 'src/world.ts', quarter: hotFile }, 'world.ts 420', { nowMs })?.sub || '', /active: Claude/);
  assert.equal(resolvePillTooltip(state, { kind: 'file', townId: townIdOf(state.factories[0]), filePath: 'src/world.ts' }, 'world.ts', { nowMs })?.title, 'src/world.ts');

  // Exact-match operation pill is suppressed; external agent pill adds hidden session title + action.
  assert.equal(isRedundantPillTooltip('Review map running', { title: 'Review map', sub: 'running' }), true);
  assert.equal(resolvePillTooltip(state, { kind: 'operation', townId: townIdOf(state.factories[0]), name: 'review-map' }, 'Review map running', { nowMs }), null);
  assert.equal(resolvePillTooltip(state, { kind: 'external', agentId: 'claude-builder', townId: townIdOf(state.factories[0]) }, 'Claude src/', { nowMs })?.title, 'Claude builder');
});

test('hit-testing distinguishes PR bays, uses pixel distances and exact room rects, and ranks agents over files over wards', () => {
  assert.notEqual(
    hitId({ kind: 'pr' as Selection['kind'], townId: '0' } as Selection),
    hitId({ kind: 'pr' as Selection['kind'], townId: '0', prNumber: 42 } as Selection),
  );
  assert.notEqual(
    hitId({ kind: 'pr' as Selection['kind'], townId: '0', prNumber: 42 } as Selection),
    hitId({ kind: 'pr' as Selection['kind'], townId: '0', prNumber: 43 } as Selection),
  );

  // A worldRect folder at prio 0 must NOT beat a closer pixel-space factory/site hit.
  const cam = { x: 400, y: 300, scale: 2 };
  const toScr = (wx: number, wy: number) => [(wx - wy) * 32 * cam.scale + cam.x, (wx + wy) * 16 * cam.scale + cam.y];
  const [bldgX, bldgY] = toScr(0.5, 0.5);
  const [cursorX, cursorY] = toScr(0.95, 0.95);
  const reg = createHitRegistry();
  reg.addPoint({ x: bldgX, y: bldgY, r: 80, worldRect: { x0: 0, y0: 0, x1: 1, y1: 1, z: 0 }, kind: 'folder', townId: '0', folder: { name: 'src' } });
  reg.addPoint({ x: cursorX, y: cursorY, r: 24, kind: 'site', townId: '0', k: 0 });
  assert.equal(hitAt(reg, cursorX, cursorY, cam)?.kind, 'site', 'closer site must beat farther worldRect folder');

  // A file building beats its enclosing ward, and an active agent beats the file.
  const fReg = createHitRegistry();
  fReg.addPoint({ x: 100, y: 100, r: 30, kind: 'ward', townId: '0', wardId: 2, wardPath: 'crates' });
  fReg.addPoint({ x: 102, y: 100, r: 20, kind: 'file', townId: '0', filePath: 'crates/core.rs' });
  assert.equal(hitAt(fReg, 100, 100, 2)?.kind, 'file');
  fReg.addPoint({ x: 104, y: 100, r: 16, kind: 'external', agentId: 'a1' });
  assert.equal(hitAt(fReg, 100, 100, 2)?.kind, 'external');

  // Exact isometric room rects switch strictly at the partition wall without circular bleed.
  const roomCam = { x: 400, y: 300, scale: 10 };
  const roomScr = (wx: number, wy: number) => [(wx - wy) * 32 * roomCam.scale + roomCam.x, (wx + wy) * 16 * roomCam.scale + roomCam.y];
  const isoReg = createHitRegistry();
  const [ax, ay] = roomScr(0.5, 0.5);
  const [bx, by] = roomScr(1.5, 0.5);
  isoReg.addPoint({ x: ax, y: ay, r: 200, worldRect: { x0: 0, y0: 0, x1: 1, y1: 1, z: 0 }, kind: 'ward', townId: '0', wardId: 1, wardPath: 'roomA' });
  isoReg.addPoint({ x: bx, y: by, r: 200, worldRect: { x0: 1, y0: 0, x1: 2, y1: 1, z: 0 }, kind: 'ward', townId: '0', wardId: 2, wardPath: 'roomB' });
  assert.equal(hitAt(isoReg, ...roomScr(0.95, 0.5) as [number, number], roomCam)?.wardPath, 'roomA');
  assert.equal(hitAt(isoReg, ...roomScr(1.05, 0.5) as [number, number], roomCam)?.wardPath, 'roomB');

  const cReg = createHitRegistry();
  cReg.addPoint({ x: 100, y: 100, r: 40, kind: 'ward', townId: '0', wardId: 1, wardPath: 'src' });
  cReg.addPoint({ x: 100, y: 100, r: 24, kind: 'file', townId: '0', filePath: 'src/a.ts' });
  cReg.addPoint({ x: 100, y: 100, r: 16, kind: 'worker', townId: '0', k: 0, j: 0 });
  assert.equal(hitAt(cReg, 100, 100, 1)?.kind, 'worker');

  // Deeper nested ward wins over enclosing parent ward.
  const wReg = createHitRegistry();
  wReg.addPoint({ x: 100, y: 100, r: 50, kind: 'ward', townId: '0', wardId: 1, wardPath: 'src', quarter: { depth: 1 } as QuarterNode });
  wReg.addPoint({ x: 112, y: 100, r: 30, kind: 'ward', townId: '0', wardId: 2, wardPath: 'src/hud', quarter: { depth: 2 } as QuarterNode });
  assert.equal(hitAt(wReg, 100, 100, 1)?.wardPath, 'src/hud');

  // 3D building prism worldRect covers walls and roof without bleeding outside front walls.
  const bCam = { x: 400, y: 300, scale: 1.4 };
  const bReg = createHitRegistry();
  const [midX, midY] = toScreen(bCam, 2, 2, 18);
  bReg.addPoint({
    x: midX, y: midY, r: 28,
    worldRect: { x0: 1.5, y0: 1.5, x1: 2.5, y1: 2.5, z: 0, topZ: 44 },
    kind: 'ward', townId: '0', wardId: 7, wardPath: 'web/src',
  });
  for (const z of [0, 16, 30, 42]) {
    const [px, py] = toScreen(bCam, 2, 2, z);
    assert.equal(hitAt(bReg, px, py, bCam)?.wardPath, 'web/src', `building prism must hit at z=${z}`);
  }
  const [outX, outY] = toScreen(bCam, 2.75, 2.0, 0);
  assert.equal(hitAt(bReg, outX, outY, bCam), null, 'point outside front SE wall must not hit building prism');

  // When a tall front building's roof visually overlaps a shorter building behind it, front painter depth wins.
  const occReg = createHitRegistry();
  const [backMidX, backMidY] = toScreen(bCam, 1, 1, 6);
  const [frontMidX, frontMidY] = toScreen(bCam, 2, 2, 24);
  occReg.addPoint({ x: backMidX, y: backMidY, r: 20, worldRect: { x0: 0.5, y0: 0.5, x1: 1.5, y1: 1.5, z: 0, topZ: 14 }, kind: 'folder', townId: '0', folder: { name: 'crates' }, wardPath: 'crates/desktop' });
  occReg.addPoint({ x: frontMidX, y: frontMidY, r: 28, worldRect: { x0: 1.5, y0: 1.5, x1: 2.5, y1: 2.5, z: 0, topZ: 52 }, kind: 'folder', townId: '0', folder: { name: 'crates' }, wardPath: 'crates/core' });
  const [roofOverlapX, roofOverlapY] = toScreen(bCam, 2, 2, 34);
  assert.equal(hitAt(occReg, roofOverlapX, roofOverlapY, bCam)?.wardPath, 'crates/core', 'front building roof must beat occluded back building');
});

test('multi-building districts hit cleanly across overview, town, and detail zoom without agent/town swallowing', () => {
  const state = buildFixtureState();
  state.factories[0].settlement = { head: 'abc123', totalLoc: 40000 };
  state.factories[0].folders = [
    {
      name: 'web', files: 60, loc: 24000, stack: 'web',
      children: [
        { name: 'src', path: 'web/src', files: 40, loc: 18000, stack: 'web' },
        { name: 'tests', path: 'web/tests', files: 20, loc: 6000, stack: 'web' },
      ],
    },
    { name: 'docs', files: 4, loc: 400, stack: 'docs' },
  ];
  state.world = buildWorld(state, createLayoutCache(), Date.parse(collisionFixture.at));
  const comp = state.world.compounds[0];
  const web = comp.districts.find(d => d.name === 'web')!;
  const srcSub = web.subs.find(s => s.module?.path === 'web/src')!;
  const testsSub = web.subs.find(s => s.module?.path === 'web/tests')!;

  // 1. Detail zoom (>= 1.25) WITH village frame: building markers hit on roofs and walls.
  const detailCam = { ...state.cam, w: 1440, h: 900, scale: 1.4, x: 720, y: 450 };
  state.cam = detailCam;
  const view = { x0: -1000, y0: -1000, x1: 1000, y1: 1000 };
  const frame = buildCompoundVillageFrame(comp, undefined, view, detailCam, { focused: true });
  state.villageFrames = new Map([[comp.townId, frame]]);
  const dHits = createHitRegistry();
  const dEnv = { cam: detailCam, hits: dHits, state, nowMs: Date.parse(collisionFixture.at) } as never;
  registerWorldHits(dEnv, state.world, 0);
  registerVillageHits(dEnv, state.villageFrames);
  for (const sub of [srcSub, testsSub]) {
    const [rx, ry] = toScreen(detailCam, sub.x, sub.y, (sub.masonry >= 0.45 ? 3 : 0) + sub.tall + sub.roofH * 0.5);
    const hit = hitAt(dHits, rx, ry, detailCam);
    assert.equal(resolveTooltip(state, hit!)?.title, `${sub.module!.path}/`, `roof hover must hit ${sub.module!.path}`);
  }

  // 2. Detail zoom (>= 1.25) WITHOUT village frame (e.g. embed/no HEAD): macro fallback still hits!
  state.villageFrames = new Map();
  const fallbackHits = createHitRegistry();
  registerWorldHits({ cam: detailCam, hits: fallbackHits, state, nowMs: Date.parse(collisionFixture.at) } as never, state.world, 0);
  const [fRx, fRy] = toScreen(detailCam, srcSub.x, srcSub.y, srcSub.tall + srcSub.roofH * 0.5);
  assert.equal(resolveTooltip(state, hitAt(fallbackHits, fRx, fRy, detailCam)!)?.title, 'web/src/');

  // 3. Town zoom (0.72 <= scale < 1.25): sub-buildings resolve distinct child module tooltips.
  const townCam = { ...state.cam, w: 1440, h: 900, scale: 0.95, x: 720, y: 450 };
  state.cam = townCam;
  const tHits = createHitRegistry();
  registerWorldHits({ cam: townCam, hits: tHits, state, nowMs: Date.parse(collisionFixture.at) } as never, state.world, 0);
  const [s1x, s1y] = toScreen(townCam, srcSub.x, srcSub.y, srcSub.tall * 0.6);
  const [s2x, s2y] = toScreen(townCam, testsSub.x, testsSub.y, testsSub.tall * 0.6);
  const h1 = hitAt(tHits, s1x, s1y, townCam)!;
  const h2 = hitAt(tHits, s2x, s2y, townCam)!;
  assert.notEqual(hitId(h1), hitId(h2));
  assert.equal(resolveTooltip(state, h1)?.title, 'web/src/');
  assert.equal(resolveTooltip(state, h2)?.title, 'web/tests/');

  // 4. Overview zoom (< 0.72): resolves top-level dir and low-zoom agent/town floors don't swallow neighbors.
  const ovCam = { ...state.cam, w: 1440, h: 900, scale: 0.14, x: 720, y: 450 };
  state.cam = ovCam;
  const oHits = createHitRegistry();
  registerWorldHits({ cam: ovCam, hits: oHits, state, nowMs: Date.parse(collisionFixture.at) } as never, state.world, 0);
  const [ox, oy] = toScreen(ovCam, srcSub.x, srcSub.y, srcSub.tall * 0.5);
  assert.equal(resolveTooltip(state, hitAt(oHits, ox, oy, ovCam)!)?.title, 'web/');

  const crowdReg = createHitRegistry();
  crowdReg.addPoint({ x: 100, y: 100, r: 2.5, kind: 'external', agentId: 'a1' });
  crowdReg.addPoint({ x: 109, y: 100, r: 5, kind: 'folder', townId: townIdOf(state.factories[0]), folder: { name: 'docs' } });
  assert.equal(hitAt(crowdReg, 109, 100, ovCam)?.folder?.name, 'docs', 'overview external agent halo must not swallow adjacent directory');
});

test('tooltip positioning clamps cleanly, preserves side hysteresis, avoids obstacles, and anchors pills', () => {
  const bounds = { left: 10, top: 58, right: 800, bottom: 600 };
  const size = { w: 200, h: 60 };

  // Right edge flips left without overflowing right bound (e.g. open drawer).
  const rightEdge = computePointerTipPos(size, bounds, { x: 750, y: 200 });
  assert.equal(rightEdge.side.h, 'left');
  assert.ok(rightEdge.left + size.w <= bounds.right);

  // Hysteresis keeps left side when pointer moves slightly back inward, avoiding boundary flip jitter.
  const sticky = computePointerTipPos(size, bounds, { x: 580, y: 200 }, { prevSide: rightEdge.side });
  assert.equal(sticky.side.h, 'left');

  // Obstacle avoidance (e.g. minimap in bottom-left) flips tip above obstacle.
  const minimap = { left: 14, top: 470, right: 206, bottom: 594 };
  const avoidMini = computePointerTipPos(size, bounds, { x: 40, y: 460 }, { obstacles: [minimap] });
  assert.equal(avoidMini.side.v, 'above');
  assert.ok(avoidMini.top + size.h <= minimap.top);

  // Pill anchoring centers above pill by default, and flips below near top chrome.
  const midPill = { left: 300, top: 240, right: 420, bottom: 266 };
  const above = computeAnchoredTipPos(size, bounds, midPill, { preferredSide: 'top', gap: 8 });
  assert.equal(above.placement, 'top');
  assert.equal(above.top, 240 - 60 - 8);

  const topPill = { left: 300, top: 64, right: 420, bottom: 90 };
  const flipped = computeAnchoredTipPos(size, bounds, topPill, { preferredSide: 'top', gap: 8 });
  assert.equal(flipped.placement, 'bottom');
  assert.equal(flipped.top, 90 + 8);
});

function createFakeTipDom() {
  const classes = new Set<string>();
  const children: { tagName: string; className: string; textContent: string }[] = [];
  const attrs = new Map<string, string>();
  const el = {
    style: { display: '', left: '', top: '' },
    offsetWidth: 180,
    offsetHeight: 48,
    classList: {
      add(c: string) { classes.add(c); },
      remove(c: string) { classes.delete(c); },
      contains(c: string) { return classes.has(c); },
    },
    setAttribute(k: string, v: string) { attrs.set(k, v); },
    replaceChildren(...nodes: { tagName: string; className: string; textContent: string }[]) {
      children.length = 0;
      children.push(...nodes);
    },
    children,
    attrs,
  };
  const origDoc = globalThis.document;
  (globalThis as unknown as { document: unknown }).document = {
    createElement(tagName: string) {
      return { tagName, className: '', textContent: '', append(...parts: (string | { textContent: string })[]) {
        this.textContent += parts.map(p => (typeof p === 'string' ? p : p.textContent)).join('');
      } };
    },
  };
  return {
    el: el as unknown as HTMLElement & { children: typeof children },
    restore() { (globalThis as unknown as { document: unknown }).document = origDoc; },
  };
}

test('createHoverTip settles on pointer stop, prevents fast-sweep strobing, and supports warm handoff after settled tips', () => {
  const state = buildFixtureState();
  const fake = createFakeTipDom();
  let clock = 1000;
  let nextTimerId = 1;
  const timers = new Map<number, { at: number; fn: () => void }>();
  let onShowCount = 0;
  const vp = { bounds: { left: 10, top: 58, right: 1000, bottom: 700 }, obstacles: [] };
  const hitA: Selection = { kind: 'factory', townId: townIdOf(state.factories[0]) };
  const hitB: Selection = { kind: 'factory', townId: townIdOf(state.factories[1]) };

  const advance = (ms: number) => {
    clock += ms;
    for (const [id, t] of [...timers]) {
      if (t.at <= clock) { timers.delete(id); t.fn(); }
    }
  };

  try {
    const tip = createHoverTip(fake.el, {
      now: () => clock,
      setTimer: (fn, ms) => {
        const id = nextTimerId++;
        timers.set(id, { at: clock + ms, fn });
        return id as unknown as ReturnType<typeof setTimeout>;
      },
      clearTimer: (id) => { timers.delete(id as unknown as number); },
      onShow: () => { onShowCount++; },
    });

    // Fast sweep across a large target resets the timer and never flashes .show.
    tip.show(state, hitA, vp, { sx: 200, sy: 200 });
    assert.equal(fake.el.style.display, '');
    assert.equal(fake.el.classList.contains('show'), false);
    advance(90);
    tip.show(state, hitA, vp, { sx: 230, sy: 200 }); // moved 30px -> resets timer
    advance(90);
    assert.equal(fake.el.classList.contains('show'), false, 'moving fast must reset intent delay');

    // Pausing completes the intent delay and reveals.
    advance(TIP_INTENT_DELAY_MS);
    assert.equal(fake.el.classList.contains('show'), true);
    assert.equal(onShowCount, 1);

    // Leaving after settling arms warm handoff for the next target.
    advance(TIP_MIN_SETTLED_MS + 10);
    tip.hide();
    assert.equal(fake.el.style.display, 'none');
    advance(TIP_HANDOFF_GRACE_MS - 40);
    tip.show(state, hitB, vp, { sx: 400, sy: 200 });
    assert.equal(fake.el.classList.contains('show'), true, 'settled tip hands off immediately');

    // Leaving a fleeting (< TIP_MIN_SETTLED_MS) tip must NOT chain-strobe the next entity.
    advance(30);
    tip.hide();
    advance(30);
    tip.show(state, hitA, vp, { sx: 200, sy: 200 });
    assert.equal(fake.el.classList.contains('show'), false, 'fleeting tip must not arm strobe handoff');

    // Explicit dismiss (resetWarm: true) cancels warm handoff even after a settled tip.
    advance(TIP_INTENT_DELAY_MS + TIP_MIN_SETTLED_MS + 10);
    assert.equal(fake.el.classList.contains('show'), true);
    tip.hide({ resetWarm: true });
    advance(20);
    tip.show(state, hitB, vp, { sx: 400, sy: 200 });
    assert.equal(fake.el.classList.contains('show'), false, 'explicit dismiss resets warm grace');

    // Same hitId with updated content refreshes DOM immediately.
    tip.show(state, { kind: 'site', townId: townIdOf(state.factories[0]), k: 0 }, vp, { sx: 250, sy: 250 });
    const beforeSub = fake.el.children[1]?.textContent;
    tip.show(state, { kind: 'site', townId: townIdOf(state.factories[0]), k: 0, label: 'Lane 1 · build', sub: 'hauling to src/' }, vp, { sx: 252, sy: 250 });
    assert.equal(fake.el.children[1]?.textContent, 'hauling to src/');
    assert.notEqual(beforeSub, 'hauling to src/');

    // Redundant floating pill anchor hides the tooltip instead of repeating the pill.
    tip.show(state, hitA, vp, {
      sx: 200, sy: 200, fromPill: true, pillText: `${state.factories[0].factory} 2.4k`,
      anchorRect: { left: 160, top: 188, right: 240, bottom: 212 },
    });
    assert.equal(fake.el.style.display, 'none');
    assert.equal(fake.el.classList.contains('show'), false);

    // Disabling showTooltips suppresses all map tips.
    state.showTooltips = false;
    tip.show(state, hitA, vp, { sx: 200, sy: 200 });
    advance(TIP_INTENT_DELAY_MS + 20);
    assert.equal(fake.el.style.display, 'none');
    assert.equal(fake.el.classList.contains('show'), false);
  } finally {
    fake.restore();
  }
});

test('map pill HTML omits duplicate native title attributes and verbose checkout flags', () => {
  const branchHtml = branchLabel({ branch: 'feat/tooltips', checkoutRoot: '/tmp/repo' });
  assert.doesNotMatch(branchHtml, /\btitle=/);
  assert.equal(branchLabel({ branch: 'main' }), '', 'default main branch stays off map pills');
  const wtHtml = branchLabel({ branch: 'feat/clean', worktree: true, dirty: true, upstreamKnown: false });
  assert.match(wtHtml, /feat\/clean/);
  assert.doesNotMatch(wtHtml, /worktree|modified|no upstream/, 'map pills omit verbose checkout flags');
  const healthHtml = badgeHtml({ health: [{ kind: 'retry-looping', severity: 'warning', label: 'Retry loop', detail: '3 consecutive retries' }] });
  assert.doesNotMatch(healthHtml, /\btitle=/);
});

test('createHudTooltip renders styled tooltips with kbd badges, aria-describedby, popup suppression, and dismiss', () => {
  class FakeEl {
    id = '';
    className = '';
    textContent = '';
    isConnected = true;
    dataset: Record<string, string> = {};
    style: Record<string, string> = { display: '', left: '', top: '' };
    offsetWidth = 140;
    offsetHeight = 28;
    scrollWidth = 140;
    clientWidth = 140;
    attrs = new Map<string, string>();
    children: FakeEl[] = [];
    classes = new Set<string>();
    ownerDocument: FakeDoc;
    rect = { left: 100, top: 14, right: 140, bottom: 44, width: 40, height: 30 };
    closestSelector = '';
    classList = {
      add: (c: string) => this.classes.add(c),
      remove: (c: string) => this.classes.delete(c),
      contains: (c: string) => this.classes.has(c),
    };
    constructor(readonly tagName: string, doc: FakeDoc) { this.ownerDocument = doc; }
    setAttribute(k: string, v: string) { this.attrs.set(k, v); }
    getAttribute(k: string) { return this.attrs.get(k) ?? null; }
    hasAttribute(k: string) { return this.attrs.has(k); }
    removeAttribute(k: string) { this.attrs.delete(k); }
    replaceChildren(...nodes: FakeEl[]) { this.children = nodes; }
    append(...nodes: FakeEl[]) { this.children.push(...nodes); }
    remove() { this.isConnected = false; }
    getBoundingClientRect() { return this.rect; }
    closest(sel: string) {
      if (sel === '[data-tip]') return this.dataset.tip ? this : null;
      return this.closestSelector && sel.includes(this.closestSelector) ? this : null;
    }
    matches() { return false; }
  }
  class FakeDoc {
    listeners = new Map<string, ((ev: unknown) => void)[]>();
    body: FakeEl;
    defaultView: { innerWidth: number; innerHeight: number; addEventListener: (t: string, fn: (ev: unknown) => void) => void; removeEventListener: () => void };
    constructor() {
      this.body = new FakeEl('body', this);
      this.defaultView = {
        innerWidth: 1200,
        innerHeight: 800,
        addEventListener: (t, fn) => this.addEventListener(t, fn),
        removeEventListener: () => {},
      };
    }
    createElement(tag: string) { return new FakeEl(tag, this); }
    addEventListener(t: string, fn: (ev: unknown) => void) {
      const list = this.listeners.get(t) || [];
      list.push(fn);
      this.listeners.set(t, list);
    }
    removeEventListener() {}
    emit(t: string, ev: unknown) { (this.listeners.get(t) || []).forEach(fn => fn(ev)); }
  }

  const origElement = globalThis.Element;
  (globalThis as unknown as { Element: unknown }).Element = FakeEl;
  let clock = 500;
  let nextId = 1;
  const timers = new Map<number, { at: number; fn: () => void }>();
  let showed = 0;
  const advance = (ms: number) => {
    clock += ms;
    for (const [id, t] of [...timers]) { if (t.at <= clock) { timers.delete(id); t.fn(); } }
  };

  let tipsEnabled = true;
  try {
    const doc = new FakeDoc();
    const hud = createHudTooltip(doc as unknown as Document, {
      now: () => clock,
      setTimer: (fn, ms) => { const id = nextId++; timers.set(id, { at: clock + ms, fn }); return id as unknown as ReturnType<typeof setTimeout>; },
      clearTimer: (id) => { timers.delete(id as unknown as number); },
      onShow: () => { showed++; },
      isEnabled: () => tipsEnabled,
    });

    const skinBtn = new FakeEl('button', doc);
    skinBtn.dataset.tip = 'Switch visual theme';
    skinBtn.dataset.tipKbd = 'S';
    skinBtn.closestSelector = '#bar';
    skinBtn.setAttribute('aria-haspopup', 'menu');
    skinBtn.setAttribute('aria-expanded', 'false');

    // Hover shows styled tooltip + kbd badge below topbar and binds aria-describedby.
    doc.emit('pointerover', { target: skinBtn });
    assert.equal(hud.isVisible(), false);
    advance(HUD_TIP_DELAY_MS);
    assert.equal(hud.isVisible(), true);
    assert.equal(showed, 1);
    assert.equal(skinBtn.getAttribute('aria-describedby'), 'hud-tip');
    const tipEl = hud.element as unknown as FakeEl;
    assert.equal(tipEl.dataset.side, 'bottom');
    assert.deepEqual(tipEl.children.map(c => [c.tagName, c.textContent]), [['span', 'Switch visual theme'], ['kbd', 'S']]);

    // Warm handoff to an inline expanded toggle (#tl-status has aria-expanded="true" WITHOUT aria-haspopup).
    const statusBtn = new FakeEl('button', doc);
    statusBtn.dataset.tip = 'Collapse timeline';
    statusBtn.closestSelector = '#timeline-bar';
    statusBtn.rect = { left: 500, top: 740, right: 580, bottom: 770, width: 80, height: 30 };
    statusBtn.setAttribute('aria-expanded', 'true');
    advance(HUD_TIP_MIN_SETTLED_MS + 10);
    doc.emit('pointerout', { relatedTarget: null });
    assert.equal(skinBtn.getAttribute('aria-describedby'), null);
    advance(HUD_TIP_HANDOFF_MS - 50);
    doc.emit('pointerover', { target: statusBtn });
    assert.equal(hud.isVisible(), true, 'inline expanded toggle still shows tooltip with warm handoff');
    assert.equal(tipEl.dataset.side, 'top');

    // Open menu trigger (aria-haspopup + aria-expanded="true") is suppressed so it never covers the open popover.
    skinBtn.setAttribute('aria-expanded', 'true');
    doc.emit('pointerover', { target: skinBtn });
    assert.equal(hud.isVisible(), false);

    // pointerdown immediately dismisses and resets warm handoff.
    skinBtn.setAttribute('aria-expanded', 'false');
    doc.emit('pointerover', { target: skinBtn });
    advance(HUD_TIP_DELAY_MS + HUD_TIP_MIN_SETTLED_MS);
    assert.equal(hud.isVisible(), true);
    doc.emit('pointerdown', {});
    assert.equal(hud.isVisible(), false);
    doc.emit('pointerover', { target: statusBtn });
    assert.equal(hud.isVisible(), false, 'pointerdown resets warm handoff');

    // Touch pointerover never triggers hover tooltips (prevents sticky tips on tap).
    advance(HUD_TIP_DELAY_MS + 50);
    doc.emit('pointerdown', {});
    doc.emit('pointerover', { target: skinBtn, pointerType: 'touch' });
    advance(HUD_TIP_DELAY_MS + 50);
    assert.equal(hud.isVisible(), false, 'touch pointerover never activates hover tooltip');

    // Overflow-only tooltips stay silent unless text is actually truncated.
    const rowEl = new FakeEl('div', doc);
    rowEl.dataset.tip = 'short-path.ts';
    rowEl.dataset.tipOverflow = 'true';
    rowEl.clientWidth = 120;
    rowEl.scrollWidth = 120;
    doc.emit('pointerover', { target: rowEl });
    advance(HUD_TIP_DELAY_MS + 50);
    assert.equal(hud.isVisible(), false, 'non-truncated overflow tip stays silent');
    rowEl.scrollWidth = 220;
    doc.emit('pointerover', { target: rowEl });
    advance(HUD_TIP_DELAY_MS + 50);
    assert.equal(hud.isVisible(), true, 'clipped overflow tip reveals full text');
    doc.emit('pointerout', { relatedTarget: null });

    // Disabling global tooltips suppresses HUD chrome tooltips consistently with map tooltips.
    tipsEnabled = false;
    doc.emit('pointerover', { target: skinBtn });
    advance(HUD_TIP_DELAY_MS + 50);
    assert.equal(hud.isVisible(), false, 'isEnabled=false suppresses HUD tooltips');

    hud.destroy();
  } finally {
    (globalThis as unknown as { Element: unknown }).Element = origElement;
  }
});
