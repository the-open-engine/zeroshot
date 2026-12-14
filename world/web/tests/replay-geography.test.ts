import assert from 'node:assert/strict';
import test from 'node:test';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { factoryStateAt } from '../src/projection';
import { shouldShowMinimap } from '../src/minimap';
import { landElevation } from '../src/world-coast';
import type { Factory } from '../src/factory-types';
import { testState } from './state-fixture';

const date = (day: number) => new Date(Date.UTC(2026, 0, 1 + day)).toISOString();

function repo(name: string, first: number): Factory {
  return {
    factory: name, kind: 'repo', repoRoot: '/' + name, folders: [{ name: 'src', loc: 80000, files: 100 }],
    settlement: { firstAt: date(first), lastAt: date(20), totalCommits: 40, totalLoc: 80000, timeline: [
      { at: date(first), total: 1, totalLoc: 0, folders: {}, folderLoc: {} },
      { at: date(20), total: 40, totalLoc: 80000, folders: { src: 40 }, folderLoc: { src: 80000 } },
    ] },
  };
}

function sampleState() {
  const state = testState();
  state.lastAt = date(30);
  state.factories = [repo('old', 0), repo('new', 15)];
  state.relations = [{ from: 'old', to: 'new', weight: 20 }];
  return state;
}

test('a known founding date is respected when history is sparse or still loading', () => {
  const f = repo('sampled', 5), settlement = f.settlement!;
  settlement.timeline = settlement.timeline!.slice(1);
  assert.equal(factoryStateAt(f, Date.parse(date(4))).founded, false);
  const early = factoryStateAt(f, Date.parse(date(6)));
  assert.equal(early.founded, true);
  assert.deepEqual(early.folders, {});
  settlement.timeline = [];
  assert.equal(factoryStateAt(f, Date.parse(date(4))).founded, false);
});

test('replay keeps Today’s coast and map extent while towns, districts and highways appear on their dates', () => {
  const state = sampleState(), cache = state.layoutCache;
  const today = buildWorld(state, cache, undefined, null);
  const site = today.compounds.find(c => c.f.factory === 'new')!;
  assert.ok(today.coast && today.repoRoads.some(r => r.onGround) && site.districts.length);
  state.tlLive = false;
  state.tlWinDays = 0;
  for (const frac of [0.2, 0.8, 0.55, 0.1]) {
    state.tlFrac = frac;
    const past = buildWorld(state, cache);
    assert.strictEqual(past.coast, today.coast);
    assert.deepEqual(past.bounds, today.bounds);
    assert.ok(landElevation(past.coast!, site.cx, site.cy) > 2);
    const town = past.compounds.find(c => c.f.factory === 'new');
    assert.equal(!!town, frac >= 0.5);
    assert.equal(past.repoRoads.length > 0, frac >= 0.5);
    assert.equal(town?.districts.length ?? 0, frac >= 2 / 3 ? 1 : 0);
    if (town) assert.deepEqual([town.cx, town.cy], [site.cx, site.cy]);
  }
  const cold = buildWorld(state, createLayoutCache());
  assert.deepEqual(cold.coast, today.coast, 'opening in the past works before Live was ever rendered');
  state.factories = [...state.factories, repo('later', 28)];
  const refreshed = buildWorld(state, cache);
  state.tlLive = true;
  assert.deepEqual(refreshed.coast, buildWorld(state, cache).coast);
  assert.notDeepEqual(refreshed.coast, today.coast, 'new snapshot updates the reference while paused');
});

test('a detached expedition reappears on its own dry site without bringing later camps or roads with it', () => {
  const state = sampleState();
  const expedition = (name: string, start: number, end: number) => ({
    run: name, title: name, repoName: name, repoRoot: '/' + name,
    started: date(start), startedMs: Date.parse(date(start)), endedMs: Date.parse(date(end)),
  });
  const active = expedition('live-camp', 25, 31), past = expedition('old-camp', 4, 10);
  state.expeditions = [active];
  state.expeditionTimeline = [active, past];
  const today = buildWorld(state, state.layoutCache, undefined, null);
  state.tlLive = false;
  state.tlWinDays = 0;
  state.tlFrac = 0.2;
  const replay = buildWorld(state, state.layoutCache);
  assert.deepEqual(today.freeNodes.map(n => n.repo.name), ['live-camp']);
  assert.deepEqual(replay.freeNodes.map(n => n.repo.name), ['old-camp']);
  assert.strictEqual(replay.coast, today.coast);
  const [old] = replay.freeNodes;
  assert.ok(landElevation(today.coast!, old.cx, old.cy) > 2);
  state.tlFrac = 0.9;
  const [back] = buildWorld(state, state.layoutCache).freeNodes;
  assert.deepEqual([back.cx, back.cy], [today.freeNodes[0].cx, today.freeNodes[0].cy]);
});

test('the zoomed minimap stays available even before the first town exists', () => {
  const state = sampleState();
  state.factories.push(repo('third', 16), repo('fourth', 18));
  const today = buildWorld(state, state.layoutCache, undefined, null);
  state.tlLive = false;
  state.tlWinDays = 365;
  state.tlFrac = 0;
  const empty = buildWorld(state, state.layoutCache);
  assert.equal(empty.compounds.length, 0);
  assert.strictEqual(empty.coast, today.coast);
  const cam = { ...state.cam, w: 800, h: 600, scale: 3 };
  assert.ok(shouldShowMinimap(today, cam) && shouldShowMinimap(empty, cam));
});

test('scrubbing changes the houses inside a folder without borrowing future children or scaling their lines twice', () => {
  const state = testState();
  const f = repo('library', 0);
  const child = (name: string, loc: number) => ({ name, path: 'src/' + name, files: 2, loc });
  const before = [child('old', 1200), child('api', 800)];
  const after = [child('new', 35000), child('api', 45000)];
  f.folders![0].children = after;
  f.folders![0].childHistory = [{ total: 4, children: before }, { total: 40, children: after }];
  f.settlement!.timeline!.splice(0, 1,
    { at: date(0), total: 1, folders: { src: 1 }, folderLoc: { src: 10 } },
    { at: date(3), total: 4, folders: { src: 4 }, folderLoc: { src: 2000 } });
  state.factories = [f];
  const houses = (day: number | null) => buildWorld(state, state.layoutCache, Date.parse(date(21)),
    day == null ? null : Date.parse(date(day))).compounds[0].districts[0].subs;
  const live = houses(null);
  const early = houses(5);
  assert.deepEqual(early.map(s => s.module?.path), ['src/old', 'src/api']);
  assert.ok(early[1].tall < live[1].tall);
  assert.deepEqual(houses(1).map(s => s.module?.path), ['src']);
  assert.deepEqual(houses(20).map(s => s.module), live.map(s => s.module));
  assert.deepEqual(houses(5).map(s => s.tall), early.map(s => s.tall));
});
