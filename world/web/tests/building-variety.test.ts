import test from 'node:test';
import assert from 'node:assert/strict';
import { buildDistrictSubBuildings, buildModuleBuilding, districtArchetype, moduleArchetype, settlementStyle } from '../src/archetypes';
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
  }
});
