import test from 'node:test';
import assert from 'node:assert/strict';
import {
  amphitheaterAngle,
  buildingClearance,
  buildDistrictSubBuildings,
  buildModuleBuilding,
  districtArchetype,
  drawnStories,
  moduleArchetype,
  moduleFootprintRadius,
  settlementStyle,
} from '../src/archetypes';
import { drawDistrictStructure as drawNativeDistrict } from '../src/render-districts';
import { drawDistrictStructure } from '../src/skins/orbital-structures';
import type { Building, District } from '../src/layout/types';
import type { DistrictItem } from '../src/skin-types';
import type { Factory } from '../src/factory-types';
import type { FreeRepo } from '../src/world-types';
import { readFileSync } from 'node:fs';
import { testState } from './state-fixture';
import { applyStatusPayload } from '../src/snapshot-state';
import { readSnapshot } from '../src/snapshot-contract';
import { buildWorld } from '../src/layout/world';
import { buildFreeDistricts } from '../src/layout/terrain';
import { GroundSpace } from '../src/ground-space';

// Breaks if sub-modules are weighed on the 500k-line town scale again: every one stood 14 high, one storey, no plinth.
test('folder buildings grow walls, storeys and plinths with their own lines', () => {
  const children = [300, 3000, 12000, 60000].map((loc, i) => ({ name: `m${i}`, path: `crates/m${i}`, loc, files: 8, stack: 'systems' }));
  const subs = buildDistrictSubBuildings({ name: 'crates', px: 0, py: 0, loc: 75300, fresh: false, folderStack: 'systems', children: [children[3], ...children.slice(0, 3)], totalLoc: 75300 }).subs;
  const byPath = (path: string) => subs.find(b => b.module?.path === path)!;
  const [tiny, small, mid, big] = children.map(c => byPath(c.path));
  assert.ok(tiny.tall < small.tall && small.tall < mid.tall, `${tiny.tall} < ${small.tall} < ${mid.tall}`);
  assert.equal(tiny.stories, 1);
  assert.ok(big.stories >= 2 && big.masonry >= 0.45, `a 60k-line module is a storeyed hall on a plinth (${big.stories}, ${big.masonry})`);
});

// Breaks if a layout stops handing a folder's files to the builder, so a folder the line counter skips
// (docs, planning, contracts) is sized by its zero lines again: a tier-0 shed.
test('a folder without counted lines is sized by its files in town and free-repo layouts', () => {
  const raw = JSON.parse(readFileSync(new URL('./fixtures/world-audit.json', import.meta.url), 'utf8'));
  Object.assign(raw.factories[0].folders.find((f: { name: string }) => f.name === 'docs'), { loc: 0, files: 15 });
  const state = testState();
  applyStatusPayload(state, readSnapshot(raw));
  const town = buildWorld(state, null, Date.parse('2026-12-07T00:00:00Z')).compounds.find(c => c.f.factory === 'mill')!;
  const free = buildFreeDistricts({ name: 'loose', folders: [{ name: 'docs', loc: 0, files: 15 }] } as FreeRepo, { cx: 0, cy: 0 }, new GroundSpace());
  for (const docs of [town.districtMap.get('docs')!.subs[0], free[0].subs[0]]) {
    assert.ok(docs.tier >= 1 && docs.tall > 14, `tier ${docs.tier}, walls ${docs.tall}`);
  }
});

// Breaks if a builder falls back to a plain box below some tier, or an archetype keeps only one non-box variant.
test('every archetype has at least two non-box silhouettes, even for a tiny folder', () => {
  for (const name of ['src', 'web', 'scripts', 'docs', 'tests', 'data', 'protocol']) {
    const shapes = new Map<number, string>();
    for (let i = 0; shapes.size < 3; i++) {
      const b = buildModuleBuilding({ path: `p${i}/${name}`, rx: 0.4, ry: 0.34, loc: 120, isMain: false });
      shapes.set(b.variant!, b.shape);
    }
    const nonBox = new Set([...shapes.values()].filter(s => s !== 'box'));
    assert.ok(nonBox.size >= 2, `${name}: ${[...shapes.values()]}`);
  }
});

// Breaks if dependency buildings take their archetype from the top folder again, making all of web/ one kind.
test('modules under one top folder take archetypes from their own names', () => {
  const archs = ['web/src/render-districts.ts', 'web/src/camera.test.ts', 'web/src/snapshot-store.ts', 'web/src/protocol.ts']
    .map(path => moduleArchetype(path, 1));
  assert.deepEqual(archs, ['atelier', 'watchtower', 'granary', 'belfry']);
});

// Breaks if a word has a second owner: `server` alone and inside `game-server` must be the same kind of building.
test('a word names the same archetype alone and inside a longer name', () => {
  for (const [alone, longer] of [['server', 'game-server'], ['api', 'rest-api'], ['workers', 'bg-workers']]) {
    assert.equal(districtArchetype(longer, null, 0), districtArchetype(alone, null, 0), `${alone} vs ${longer}`);
    assert.equal(moduleArchetype(`web/src/${longer}.ts`, 0), moduleArchetype(`web/src/${alone}.ts`, 0), `${alone}.ts vs ${longer}.ts`);
  }
});

// Breaks if every polyglot repo is forced into a citadel again.
test('a repo hall follows its primary stack, not its count of stacks', () => {
  const repo = (stack: string, stacks: string[]) => ({ kind: 'repo', settlement: { stack, stacks, totalLoc: 80000 } }) as unknown as Factory;
  assert.equal(settlementStyle(repo('web', ['web', 'systems'])), 'atelier');
  assert.equal(settlementStyle(repo('script', ['script', 'web'])), 'guildhall');
});

// Breaks if the Orbital skin draws every building in a district as the district's own archetype.
test('Orbital draws each building by its own archetype', () => {
  const calls: string[] = [];
  const g = new Proxy({ still: { matches: true } }, {
    get: (target, key) => key in target ? target[key as 'still'] : (...args: unknown[]) => {
      calls.push(String(key));
      if (key === 'withGroundShadow') (args[1] as () => void)();
    },
  });
  const sub = { x: 0, y: 0, rx: 0.4, ry: 0.4, tall: 20, arch: 'belfry', isMain: false } as Building;
  drawDistrictStructure(g as never, { sub, d: { arch: 'foundry', idx: 0 } as District, townId: 't', isHot: false, ruin: 0 } as unknown as DistrictItem);
  assert.ok(calls.includes('hexPrism'), `protocol buildings are hex prisms: ${calls}`);
});

test('large modules keep growing vertically within the same footprint', () => {
  const sizes = [100_000, 250_000, 500_000, 1_000_000, 2_000_000];
  const module = (loc: number) => buildModuleBuilding({ path: 'engine/kernel', rx: 0.7, ry: 0.7, loc, isMain: true });
  const district = (loc: number) => buildDistrictSubBuildings({ name: 'engine', px: 0, py: 0, fresh: false, loc, children: [
    { name: 'kernel', path: 'engine/kernel', loc, files: 200 }, { name: 'ext', path: 'engine/ext', loc: 500, files: 8 },
  ] }).subs[0];
  for (const build of [module, district]) {
    const towers = sizes.map(build);
    for (const [i, next] of towers.slice(1).entries()) {
      assert.ok(next.tall > towers[i].tall && next.peakZ > towers[i].peakZ);
      assert.equal(next.rx, towers[i].rx);
      assert.equal(next.ry, towers[i].ry);
    }
    assert.ok(towers[towers.length - 1].peakZ < 150, `even a 2M-LOC landmark stays bounded against occlusion (${towers[towers.length - 1].peakZ})`);
  }
});

test('house footprints and heights span steep tiers across LOC without saturating early', () => {
  const radii = [100, 500, 2000, 10000, 50000].map(loc => moduleFootprintRadius(loc, false));
  for (let i = 1; i < radii.length; i++) {
    assert.ok(radii[i] > radii[i - 1], `footprint must keep growing past 322 LOC: ${radii}`);
  }
  assert.ok(radii[4] / radii[0] >= 2.5, `50k vs 100 LOC footprint ratio should read clearly (${(radii[4] / radii[0]).toFixed(2)}x)`);

  const cottage = buildModuleBuilding({ path: 'pkg/tiny.ts', rx: radii[0], ry: radii[0], loc: 100, isMain: false });
  const hall = buildModuleBuilding({ path: 'pkg/core.ts', rx: radii[4], ry: radii[4], loc: 50000, isMain: false });
  assert.ok(cottage.tall <= 12 && cottage.stories === 1, `100-LOC cottage stays squat (${cottage.tall}, ${cottage.stories}s)`);
  assert.ok(hall.stories === 3 && hall.tall / cottage.tall >= 4, `50k-LOC hall reads dramatically taller (${hall.tall} vs ${cottage.tall})`);
  assert.equal(drawnStories(hall.stories, hall.tall), 3, 'drawnStories matches assigned 3 storeys');
  assert.ok(buildingClearance(0.7, 0.6, 105) > buildingClearance(0.7, 0.6, 25), 'tall landmarks get extra courtyard clearance');

  // Verify drawDistrict actually renders all 3 stepped storeys for a 20k-LOC non-main box building (not stuck behind old 54px cutoff).
  const mid20k = {
    ...buildModuleBuilding({ path: 'pkg/engine.ts', rx: moduleFootprintRadius(20000, false), ry: moduleFootprintRadius(20000, false), loc: 20000, isMain: false }),
    shape: 'box',
    chimney: false,
  };
  assert.equal(mid20k.stories, 3);
  assert.equal(drawnStories(mid20k.stories, mid20k.tall), 3);
  const countPolys = (sub: Building) => {
    let polys = 0;
    const noop = () => {};
    const ctx = new Proxy({ fillStyle: '', strokeStyle: '', lineWidth: 1, globalAlpha: 1 }, {
      get: (target, prop) => {
        if (prop === 'fill') return () => { polys++; };
        if (prop in target) return target[prop as keyof typeof target];
        return noop;
      },
    });
    drawNativeDistrict({ ctx, cam: { scale: 0.3, x: 0, y: 0, w: 800, h: 600 }, reducedMotion: true } as never, {
      sub, d: { name: 'pkg', arch: 'foundry', idx: 0 } as District, townId: 't', isHot: false, ruin: 0,
    } as unknown as DistrictItem);
    return polys;
  };
  assert.ok(
    countPolys(mid20k) > countPolys({ ...mid20k, stories: 2 }),
    '20k-LOC box building must draw its stepped 3rd storey instead of falling back to 2 storeys',
  );
});

test('multi-building districts arrange taller siblings behind shorter cottages to avoid occlusion', () => {
  const children = [
    { name: 'engine', path: 'crates/engine', loc: 25000, files: 40, stack: 'systems' },
    { name: 'runtime', path: 'crates/runtime', loc: 12000, files: 24, stack: 'systems' },
    { name: 'store', path: 'crates/store', loc: 5000, files: 12, stack: 'systems' },
    { name: 'fmt', path: 'crates/fmt', loc: 1000, files: 4, stack: 'systems' },
    { name: 'util', path: 'crates/util', loc: 150, files: 2, stack: 'systems' },
  ];
  const { subs } = buildDistrictSubBuildings({
    name: 'crates', px: 0, py: 0, loc: 43150, fresh: false, folderStack: 'systems', children, totalLoc: 43150,
  });
  const depth = (path: string) => {
    const b = subs.find(s => s.module?.path === path)!;
    return b.x + b.y;
  };
  const backAvg = (depth('crates/runtime') + depth('crates/store')) / 2;
  const frontAvg = (depth('crates/fmt') + depth('crates/util')) / 2;
  assert.ok(backAvg < frontAvg, `taller siblings (${backAvg.toFixed(2)}) must sit behind shorter cottages (${frontAvg.toFixed(2)})`);

  // A lone sibling next to the center landmark flanks outside the dead-center -3pi/4 shadow axis.
  const loneOffset = Math.abs(amphitheaterAngle(0, 1) - (-3 * Math.PI) / 4);
  assert.ok(loneOffset >= 0.8, `single sibling should flank clear of the north-west shadow (${loneOffset.toFixed(2)} rad)`);
});
