import assert from 'node:assert/strict';
import test from 'node:test';
import { centerVillageTownId, collectActiveDirLabels, collectVillageLabels, labelTier, resolveSpotlightTownId } from '../src/village-labels';
import { collectPipelineLabels } from '../src/layers/pipeline/labels';
import type { Camera } from '../src/camera.js';
import type { District } from '../src/layout/types.js';
import type { AppState, Compound } from '../src/world-types.js';

const cam: Camera = { x: 400, y: 300, scale: 1, targetX: 400, targetY: 300, targetScale: 1, userMoved: false, w: 1200, h: 800, dpr: 1 };

function sampleDistrict(name: string, x: number, y: number, weight: number, children?: string[]): District {
  const subs = (children || [name]).map((path, i) => ({
    x: x + i * 0.6, y, rx: 0.45, ry: 0.45, tall: 20, roofH: 10, roofStyle: 'gableX', shape: 'box',
    arch: 'foundry', tier: 1, townStyle: 'citadel', seed: i + 1, chimney: false,
    stories: 1, masonry: 0.6, fresh: false, roof: '#8e5242', isMain: i === 0, peakZ: 33,
    module: { path, label: path.split('/').pop() || path, loc: 2000, files: 10 },
  }));
  return {
    name, idx: 0, x, y, radius: 1.4, locAtT: Math.round(weight * 50000), commitsAtT: 5, filesAtT: 12,
    fresh: false, subs, weight, masonry: 0.6, arch: 'foundry', road: [], roadGrade: 1,
  };
}

function sampleCompound(): Compound {
  const web = sampleDistrict('web', 2, 0, 0.8, ['web/src', 'web/tests']);
  const docs = sampleDistrict('docs', -2, 0, 0.15);
  return {
    townId: '0',
    f: { factory: 'demo', kind: 'repo' },
    snap: { founded: true },
    liveMode: true,
    districts: [docs, web],
    districtMap: new Map([['docs', docs], ['web', web]]),
    hotDistricts: new Set<string>(),
    sites: [],
    extWorking: [],
    pipeline: {
      backlogDepot: { x: 1, y: 1, total: 18, readyCount: 4, issues: [] },
      prYard: { x: 2, y: 1, total: 5, hasFailing: true, hasReady: false, prs: [] },
      mergeGate: { x: 3, y: 1, total: 2, activeCheck: false, entries: [] },
      releaseBeacon: { x: 4, y: 1, tag: 'v0.3.4', aheadCommits: 0 },
      scrapyard: { x: 5, y: 1, failures: [{ id: '1' }] },
    },
  } as unknown as Compound;
}

function collectIds(state: Partial<AppState>, tier: number) {
  const ids: string[] = [];
  collectPipelineLabels({
    state: state as AppState,
    cam,
    add: spec => ids.push(spec.id),
    openInspect: () => {},
  }, sampleCompound(), tier);
  return ids;
}

function collectDirSpecs(state: Partial<AppState>, scale: number, comp = sampleCompound(), spotlightTownId = '') {
  const fullState = { labelMode: 'minimal', focusTownId: '', inspect: null, hovered: null, ...state } as AppState;
  const fullCam = { ...cam, scale };
  const tier = labelTier(fullState, fullCam, comp.townId, spotlightTownId);
  const specs: { id: string; prio: number; html: string }[] = [];
  collectActiveDirLabels({
    state: fullState,
    cam: fullCam,
    actions: { focusOn: () => {}, openInspect: () => {} },
    add: spec => specs.push({ id: spec.id, prio: spec.prio, html: spec.html }),
  }, comp, false, tier);
  return specs;
}

test('pipeline landmarks respect off, minimal, and all label modes', () => {
  assert.deepEqual(collectIds({ labelMode: 'off', inspect: { kind: 'pr', townId: '0' } }, 2), [], 'off mode hides pipeline labels even when inspected');
  assert.deepEqual(collectIds({ labelMode: 'minimal', inspect: null }, 0), [], 'overview stays free of PR Yard / Merge Queue stickers');
  assert.deepEqual(collectIds({ labelMode: 'minimal', inspect: null }, 1), [], 'focused town hides pipeline landmark labels by default');
  assert.deepEqual(collectIds({ labelMode: 'minimal', inspect: null }, 2), [], 'detail zoom still keeps pipeline landmarks quiet until inspected or toggled');
  assert.deepEqual(collectIds({ labelMode: 'minimal', inspect: { kind: 'pr', townId: '0' } }, 1), ['pr-0'], 'inspecting a landmark pins its label');

  assert.deepEqual(collectIds({ labelMode: 'all', inspect: null }, 0), [], 'even with all labels on, overview remains settlement-only');
  assert.deepEqual(collectIds({ labelMode: 'all', inspect: null }, 1), ['bl-0', 'pr-0'], 'all-labels mode restores surviving pipeline labels at town zoom');
  assert.deepEqual(collectIds({ labelMode: 'all', inspect: null }, 2), ['bl-0', 'pr-0'], 'removed landmarks stay absent at detail zoom');
});

test('unified spatial spotlight and label tiers keep one focal city active in minimal mode and transfer on pan', () => {
  const two = [
    { townId: '0', cx: 0, cy: 0, outerR: 12, snap: { founded: true } as Compound['snap'] },
    { townId: '1', cx: 20, cy: 0, outerR: 12, snap: { founded: true } as Compound['snap'] },
  ];
  const centerCam: Camera = { ...cam, x: 600, y: 400, scale: 0.5, w: 1200, h: 800, userMoved: false };
  assert.equal(centerVillageTownId(two, centerCam, 1200), '0');

  // Overview (< 0.40) stays calm when unfocused; single-repo map stays spotlighted.
  assert.equal(resolveSpotlightTownId({ labelMode: 'minimal', focusTownId: '' }, { ...centerCam, scale: 0.35 }, two, 1200), '');
  assert.equal(resolveSpotlightTownId({ labelMode: 'minimal', focusTownId: '' }, { ...centerCam, scale: 0.11 }, [two[0]], 1200), '0');

  // Locked focus spotlights that city; panning away transfers spotlight to the city closest to screen center.
  assert.equal(resolveSpotlightTownId({ labelMode: 'minimal', focusTownId: '1' }, { ...centerCam, scale: 0.25, userMoved: false }, two, 1200), '1');
  assert.equal(resolveSpotlightTownId({ labelMode: 'minimal', focusTownId: '1' }, { ...centerCam, scale: 0.5, userMoved: true }, two, 1200), '0');
  assert.equal(resolveSpotlightTownId({ labelMode: 'off', focusTownId: '0' }, { ...centerCam, scale: 1.5 }, two, 1200), '');

  // Label tiers: Min mode isolates detail to spotlightTownId; All mode spans all readable cities while keeping overview clean.
  const minState = { labelMode: 'minimal' } as AppState;
  const allState = { labelMode: 'all' } as AppState;
  assert.equal(labelTier(minState, { ...centerCam, scale: 0.5 }, '0', '0'), 1);
  assert.equal(labelTier(minState, { ...centerCam, scale: 1.4 }, '0', '0'), 2);
  assert.equal(labelTier(minState, { ...centerCam, scale: 1.4 }, '1', '0'), 0, 'off-center neighbor stays tier 0 in minimal mode');
  assert.equal(labelTier(allState, { ...centerCam, scale: 0.35 }, '1', ''), 0, 'all-labels overview stays settlement-only');
  assert.equal(labelTier(allState, { ...centerCam, scale: 0.45 }, '1', '0'), 1, 'all-labels mid-zoom illuminates neighbors');
  assert.equal(labelTier(allState, { ...centerCam, scale: 1.2 }, '1', '0'), 2, 'all-labels detail zoom unlocks tier 2');
});

test('quiet directories stay eligible for placement even after three larger folders', () => {
  const districts = Array.from({ length: 16 }, (_, idx) => ({
    name: idx === 15 ? 'zz-hot' : `dir-${String(idx).padStart(2, '0')}`,
    x: idx, y: 0, locAtT: idx === 15 ? 50 : (idx + 1) * 500, filesAtT: 5,
    subs: [{ peakZ: 20, tall: 12, roofH: 8 }],
  }));
  const comp = {
    townId: '0', snap: { founded: true }, liveMode: true,
    f: { factory: 'repo', kind: 'repo', diff: { folderStats: [] } },
    districts, districtMap: new Map(districts.map(d => [d.name, d])),
    hotDistricts: new Set(['zz-hot']), sites: [], extWorking: [],
  } as unknown as Compound;

  const collectDirs = (state: Partial<AppState>, tier: number) => {
    const out: { id: string; prio: number }[] = [];
    collectActiveDirLabels({
      state: state as AppState, cam: { ...cam, scale: tier ? 0.7 : 0.3 }, actions: { focusOn: () => {}, openInspect: () => {} },
      add: spec => out.push({ id: spec.id, prio: spec.prio }),
    }, comp, false, tier);
    return out;
  };

  // Tier 0 + hovering main building emits zero directory storm (calm canvas); hovering one folder labels only that folder.
  assert.deepEqual(collectDirs({ labelMode: 'minimal', hovered: { kind: 'factory', townId: '0' }, inspect: null }, 0), []);
  assert.deepEqual(
    collectDirs({ labelMode: 'minimal', hovered: { kind: 'folder', townId: '0', folder: districts[3] as never }, inspect: null }, 0).map(x => x.id),
    ['dl-0-dir-03'],
  );

  const minDirs = collectDirs({ labelMode: 'minimal', hovered: null, inspect: null }, 1);
  assert.equal(minDirs[0].id, 'dl-0-zz-hot', 'hot active directory outranks quiet directories regardless of alphabet');
  assert.equal(minDirs.length, districts.length, 'the collision pass can use every available plot');
  assert.equal(collectDirs({ labelMode: 'all' }, 1).length, districts.length);

  const villageIds: string[] = [];
  const vState = {
    villageFrames: new Map([['0', {
      nodes: [{ id: 'w1', kind: 'ward', path: 'src/hud', label: 'hud', wx: 0, wy: 0, worldR: 1, worldScale: 1, depth: 1, tier: 1, alpha: 1, hot: false, loc: 500, activeFiles: [] }],
      overflows: [], maxDepth: 1, districtUnfold: new Map(),
    }]]),
  } as unknown as AppState;
  const vCtx = {
    state: vState, cam: { ...cam, scale: 1.5 }, rightBound: 1200,
    actions: { focusOn: () => {}, openInspect: () => {} },
    add: (spec: { id: string }) => villageIds.push(spec.id),
    isPinned: () => false,
  };
  collectVillageLabels(vCtx, comp, 0);
  assert.deepEqual(villageIds, ['vq-0-w1'], 'zoomed-in neighbors also get the module that replaces the folder sign');
});

test('top-level directory labels include compact LoC and hand off cleanly to sub-modules', () => {
  const multiWorld = { compounds: [{}, {}] } as unknown as AppState['world'];
  assert.deepEqual(
    collectDirSpecs({ world: multiWorld }, 0.35, sampleCompound(), '').map(s => s.id),
    [],
    'multi-repo overview stays free of directory pills by default',
  );

  const shot = { subjects: new Set(['other']), gliding: false };
  const neighbor = collectDirSpecs({ world: multiWorld, shot }, 0.85, sampleCompound(), 'other');
  assert.deepEqual(neighbor.map(s => s.id), ['dl-0-web', 'dl-0-docs'], 'a visible neighboring town keeps its folder signs');
  assert.equal(collectDirSpecs({ labelMode: 'off', shot }, 0.85).length, 0);
  shot.subjects.add('0');
  assert.equal(collectDirSpecs({ world: multiWorld, shot }, 0.35).length, 0,
    'the last camera subject drops its signs with its neighbors during the final pullback');

  const townSpecs = collectDirSpecs({ world: multiWorld }, 0.85, sampleCompound(), '0');
  assert.deepEqual(townSpecs.map(s => s.id), ['dl-0-web', 'dl-0-docs'], 'spotlighted city shows top-level dirs ranked by LOC');
  const webSpec = townSpecs.find(s => s.id === 'dl-0-web')!;
  const docsSpec = townSpecs.find(s => s.id === 'dl-0-docs')!;
  assert.ok(webSpec.prio > docsSpec.prio, 'larger top-level directories outrank smaller ones during label placement');
  assert.match(webSpec.html, /web\/<span class="loc">40k<\/span>/, 'top-level dir label includes compact LoC');

  const zeroLocComp = sampleCompound();
  zeroLocComp.districts[0].locAtT = 0;
  const zeroDocs = collectDirSpecs({ world: multiWorld }, 0.85, zeroLocComp, '0').find(s => s.id === 'dl-0-docs')!;
  assert.doesNotMatch(zeroDocs.html, /class="loc"/, 'zero-LoC directories omit empty LoC tag');

  // Zoomed-out exports need real names even when the village atlas isn't loaded.
  const captions: string[] = [];
  const overview = {
    state: { labelMode: 'minimal', shot: { subjects: new Set(['0']), gliding: false } } as AppState, cam: { ...cam, scale: 0.55 }, rightBound: 1180,
    actions: { focusOn: () => {}, openInspect: () => {} }, isPinned: () => false,
    add: (spec: { rec?: { title: string } | null }) => captions.push(spec.rec!.title),
  };
  collectVillageLabels(overview, sampleCompound(), 1);
  assert.ok(captions.includes('tests'), 'the foreground web/tests building has a recording caption');
  assert.ok(!captions.includes('docs'), 'the lone docs building already has a folder sign');

  // At >= 1.25 scale, multi-building web/ hands off to module markers while single-building docs/ stays labeled.
  const villageFrames = new Map([['0', {
    townId: '0', repo: 'demo', districtUnfold: new Map(), buildingCutaways: new Map(), shells: [], zones: [], roads: [], overflows: [], missing: [],
    maxDepth: 0, prefetch: false, transitioning: false,
    nodes: [{
      townId: '0', kind: 'ward' as const, id: 'b:web/src', path: 'web/src', label: 'src/',
      wx: 2, wy: 0, worldR: 0.45, worldScale: 0.5, loc: 2000, files: 10, tier: 1, alpha: 1, depth: 0,
      hot: false, agents: [], activeFiles: [], interior: { style: 'building' as const, rx: 0.45, ry: 0.45, floorZ: 0, topZ: 33 },
    }],
  }]]);
  assert.deepEqual(
    collectDirSpecs({ world: multiWorld, villageFrames }, 1.35, sampleCompound(), '0').map(s => s.id),
    ['dl-0-docs'],
    'multi-building district yields to child module labels while single-building dir stays visible until unfold',
  );

  // Village sub-module and file labels carry compact LoC counts too.
  const villageSpecs: { id: string; html: string }[] = [];
  collectVillageLabels({
    state: { labelMode: 'minimal', focusTownId: '0', inspect: null, hovered: null, villageFrames } as unknown as AppState,
    cam: { ...cam, scale: 1.35 },
    rightBound: 1180,
    actions: { focusOn: () => {}, openInspect: () => {} },
    add: spec => villageSpecs.push({ id: spec.id, html: spec.html }),
    isPinned: () => false,
  }, sampleCompound(), 2);
  assert.match(villageSpecs[0]?.html || '', /src\/<span class="loc">2k<\/span>/, 'sub-module ward label includes compact LoC');
});

test('a wide town label over a collision icon moves clear instead of vanishing, while detail labels still cull', async () => {
  const { placeLabelBoxes } = await import('../src/labels');
  const { LABEL_CONFIG } = await import('../src/constants');
  const node = () => ({ style: { display: '', left: '', top: '' } }) as unknown as HTMLElement;
  // The worktree fixture's town label with two PR badges sits just above a collision marker on its src/ building.
  const icon = { x: 587, y: 321, w: 50, h: 46 };
  const clash = { s: { id: 'clash', prio: LABEL_CONFIG.prio.pinned, selection: { kind: 'collision' } }, node: node(), x: 587, y: 355, w: 105, h: 27 };
  const place = (prio: number) => {
    const label = { s: { id: 'town', prio }, node: node(), x: 721, y: 321, w: 310, h: 29 };
    const placed = placeLabelBoxes([clash, label] as never, { right: 1426, bottom: 799, hud: [], icons: [icon] });
    return { label, placed };
  };
  const town = place(LABEL_CONFIG.prio.town);
  assert.equal(town.label.node.style.display, '', 'the town label and its PR links stay on screen');
  const at = town.placed[1];
  assert.ok(Math.abs(at.x - icon.x) >= (at.w + icon.w) / 2 || Math.abs(at.y - icon.y) >= (at.h + icon.h) / 2, 'without covering the collision icon');
  assert.ok(Math.abs(at.y - 321) <= 40, 'and stays near its town');
  assert.equal(place(LABEL_CONFIG.prio.detail).label.node.style.display, 'none', 'a detail label in the same spot is still culled');
});

test('a folder fits in the gap between two signs even when every preset offset misses', async () => {
  const { placeLabelBoxes } = await import('../src/labels');
  const sign = (id: string, y: number, prio: number) => ({
    s: { id, prio, rec: { kind: 'dir', title: id } },
    node: { style: {} }, x: 150, y, w: 90, h: 20,
  });
  const upper = sign('upper', 100, 32);
  const lower = sign('lower', 142, 31);
  const folder = sign('folder', 113, 30);
  const place = () => placeLabelBoxes([upper, lower, folder] as never, { right: 300, bottom: 300, hud: [], icons: [] });
  const gap = place()[2];
  assert.ok(gap && gap.x === folder.x && gap.y >= 120 && gap.y <= 122, 'keep the sign centered in the available gap');
  lower.y = 138;
  assert.equal(place().length, 2, 'a gap narrower than the sign stays empty');
});

test('a keyboard-focused marker keeps room through density updates and yields it after blur', async () => {
  const { placeLabelBoxes } = await import('../src/labels');
  const { LABEL_CONFIG } = await import('../src/constants');
  const box = (id: string, focused = false) => ({
    s: { id, prio: LABEL_CONFIG.prio.active }, focused,
    node: { style: { display: '', left: '', top: '' } }, x: 300, y: 200, w: 200, h: 70,
  });
  const target = box('z-focused-marker', true);
  const bounds = { right: 600, bottom: 400, hud: [], icons: [] };
  placeLabelBoxes([target] as never, bounds);
  assert.equal(target.node.style.display, '');
  const additions = Array.from({ length: 12 }, (_, i) => box('addition-' + i));
  placeLabelBoxes([...additions, target] as never, bounds);
  assert.equal(target.node.style.display, '', 'unrelated markers cannot cull the keyboard target');
  assert.equal(target.node.style.left, '300.0px', 'the target keeps its place');
  assert.ok(additions.every(b => b.node.style.display === 'none'), 'ordinary labels still cull');
  target.focused = false;
  placeLabelBoxes([...additions, target] as never, bounds);
  assert.equal(target.node.style.display, 'none', 'priority returns to normal after focus leaves');
});

test('fixed cluster captions stay on their own plot or yield to an obstacle', async () => {
  const { placeLabelBoxes } = await import('../src/labels');
  const bounds = { right: 800, bottom: 500, hud: [], icons: [] };
  const cluster = {
    x: 300, y: 120, w: 80, h: 16, node: { style: {} },
    s: { id: 'cluster', prio: 25, fixed: true, rec: { kind: 'dir', title: 'api' } },
  };
  const place = () => placeLabelBoxes([cluster] as never, bounds);
  assert.equal(place()[0]?.y, 120);
  const blocked = { ...bounds, icons: [{ x: 300, y: 120, w: 20, h: 8 }] };
  assert.equal(placeLabelBoxes([cluster] as never, blocked).length, 0);
  assert.equal(place()[0]?.y, 120);
  cluster.x = 20;
  assert.equal(place().length, 0, 'no clamping across the map edge');
});
