import { testState } from './state-fixture';
import type { Factory } from '../src/factory-types';
import assert from 'node:assert/strict';
import test from 'node:test';
import { quiet } from '../src/time';
import { hitChanged } from '../src/hit-testing';
import { indexFactory } from '../src/projection-index';
import { projectFactoryAt, workflowsAt } from '../src/projection';
import { createLayoutCache, buildWorld } from '../src/layout/world';

test('historical inactivity uses the replay epoch', () => {
  const oldMember = { active: true, recent: [{ at: '2026-01-01T10:00:00Z', kind: 'tool', text: 'edit' }], started: '2026-01-01T09:50:00Z' };
  const replayAt = Date.parse('2026-01-01T10:02:00Z');
  assert.equal(quiet(oldMember, replayAt), 0, '2m elapsed during replay must not appear quiet');
  const laterReplayAt = Date.parse('2026-01-01T10:15:00Z');
  assert.equal(quiet(oldMember, laterReplayAt), 15, '15m elapsed during replay should report 15');
});
test('hit identity distinguishes items in the same settlement', () => {
  assert.equal(hitChanged({ kind: 'folder', townId: '0', folder: { name: 'src' } }, { kind: 'folder', townId: '0', folder: { name: 'tests' } }), true);
  assert.equal(hitChanged({ kind: 'folder', townId: '0', folder: { name: 'src' } }, { kind: 'folder', townId: '0', folder: { name: 'src' } }), false);
  assert.equal(hitChanged({ kind: 'wait', townId: '0', n: 0 }, { kind: 'wait', townId: '0', n: 1 }), true);
  assert.equal(hitChanged({ kind: 'done', townId: '0', n: 0 }, { kind: 'done', townId: '0', n: 1 }), true);
  assert.equal(hitChanged({ kind: 'epic', townId: '0', epic: { number: 1 } }, { kind: 'epic', townId: '0', epic: { number: 2 } }), true);
  assert.equal(hitChanged({ kind: 'category', townId: '0', category: 'bug' }, { kind: 'category', townId: '0', category: 'feat' }), true);
});
test('projections preserve step spans and compute building heights without a DOM', () => {
  const rawFactory: Factory = {
    factory: 'demo',
    kind: 'factory',
    lanes: [],
    folders: [{ name: 'src', loc: 1200, files: 10, commits: 20 }],
    settlement: { totalLoc: 1200, totalCommits: 20, firstAt: '2026-01-01T00:00:00Z', lastAt: '2026-01-10T00:00:00Z', timeline: [] },
    operations: {
      workflows: [{
        name: 'ship',
        jobs: [{
          id: '1',
          scheduled: '2026-01-05T10:00:00Z',
          started: '2026-01-05T10:01:00Z',
          finished: '2026-01-05T10:20:00Z',
          runs: [{
            id: 'r1',
            title: 'build',
            started: '2026-01-05T10:01:00Z',
            finished: '2026-01-05T10:20:00Z',
            steps: [['code', Date.parse('2026-01-05T10:01:00Z'), Date.parse('2026-01-05T10:15:00Z')]],
          }],
        }],
      }],
    },
  };
  const ep = Date.parse('2026-01-05T10:05:00Z');
  indexFactory(rawFactory);
  const proj1 = projectFactoryAt(rawFactory, ep);
  assert.equal('_projCache' in rawFactory, false, 'projectFactoryAt must not mutate raw factory');
  assert.deepEqual(proj1.operations?.workflows[0].jobs[0].runs?.[0].steps, ['code']);
  const proj2 = workflowsAt(proj1, ep);
  assert.deepEqual(proj2[0].jobs[0].runs[0].steps, ['code'], 're-projecting projected workflows must remain idempotent');


  const state = {
    ...testState(),
    factories: [rawFactory],
    expeditions: [],
    expeditionTimeline: [],
    externalAgents: [],
    externalAgentTimeline: [],
    relations: [],
    focusTownId: '',
    onlyFactories: false,
    onlyActive: false,
    tlLive: true,
    tlFrac: 1,
    tlWinDays: 0,
    tlWinStart: null,
    tlWinEnd: null,
  };
  const world = buildWorld(state, createLayoutCache(), Date.parse('2026-01-11T00:00:00Z'));
  assert.equal(world.compounds.length, 1);
  assert.ok(world.compounds[0].peakZ > 0, 'buildWorld must precompute comp.peakZ without render-time mutation');
});

test('replay uses measured plots through deletion, recreation, reverse scrubbing and Live', () => {
  const state = testState();
  const dates = [1, 2, 3].map(day => `2026-02-0${day}T00:00:00Z`);
  const old = { name: 'old', loc: 300, files: 3, children: [] };
  const repo: Factory = {
    factory: 'sample', kind: 'repo', folders: [{ name: 'assets', files: 2, commits: 3 }],
    settlement: { totalCommits: 3, firstAt: dates[0], lastAt: dates[2], historicalFolders: [old], timeline: [
      { at: dates[0], total: 1, folderFiles: { old: 3, assets: 1 }, folderLoc: { old: 300 } },
      { at: dates[1], total: 2, folderFiles: {}, folders: { old: 2, assets: 2 } },
      { at: dates[2], total: 3, folderFiles: { assets: 2 } },
    ] },
  };
  state.onlyActive = false;
  state.factories = [repo];
  indexFactory(repo);
  const cache = createLayoutCache();
  const districts = (i: number | null) => buildWorld(state, cache, Date.parse(dates[2]), i === null ? null : Date.parse(dates[i])).compounds[0].districtMap;
  assert.equal(districts(0).get('old')?.locAtT, 300);
  assert.equal(districts(0).get('assets')?.filesAtT, 1);
  assert.equal(districts(1).size, 0);
  assert.equal(districts(2).get('assets')?.filesAtT, 2);
  assert.equal(districts(0).size, 2);
  assert.deepEqual([...districts(null).keys()], ['assets']);
});

test('successive names reuse one site while simultaneous folders keep distinct plots', () => {
  const state = testState();
  const dates = [1, 2, 3].map(day => `2026-03-0${day}T00:00:00Z`);
  const repo: Factory = {
    factory: 'sample', kind: 'repo', folders: [{ name: 'current', files: 1 }],
    settlement: { totalCommits: 3, firstAt: dates[0], lastAt: dates[2],
      historicalFolders: ['a', 'b', 'c'].map(name => ({ name, files: 1 })), timeline: [
        { at: dates[0], total: 1, folderFiles: { a: 1, b: 1 } },
        { at: dates[1], total: 2, folderFiles: { c: 1, b: 1 } },
        { at: dates[2], total: 3, folderFiles: { current: 1 } },
      ] },
  };
  state.onlyActive = false;
  state.factories = [repo];
  indexFactory(repo);
  const cache = createLayoutCache();
  const at = (i: number, name: string) => {
    const { x, y } = buildWorld(state, cache, Date.parse(dates[2]), Date.parse(dates[i])).compounds[0].districtMap.get(name)!;
    return [x, y];
  };
  assert.deepEqual(at(0, 'a'), at(1, 'c'));
  assert.deepEqual(at(1, 'b'), at(0, 'b'));
  assert.notDeepEqual(at(0, 'a'), at(0, 'b'));
});

test('a chain of renames keeps the same site, spacing and placement seed as a single live plot', () => {
  const names = ['one', 'two', 'three', 'four', 'five'];
  const folders = names.map(name => ({ name, files: 1, loc: 80, children: [] }));
  const timeline = names.map((name, i) => ({
    at: `2026-04-0${i + 1}T00:00:00Z`, total: i + 1, totalLoc: 80, folderFiles: { [name]: 1 }, folderLoc: { [name]: 80 },
  }));
  const state = testState();
  const repo: Factory = {
    factory: 'sample', kind: 'repo', folders: folders.slice(-1),
    settlement: { totalLoc: 80, totalCommits: names.length, timeline, historicalFolders: folders.slice(0, -1) },
  };
  state.onlyActive = false;
  state.factories = [repo];
  indexFactory(repo);
  const cache = createLayoutCache();
  const now = Date.parse(timeline.at(-1)!.at);
  const points = timeline.map(({ at }, i) => {
    const town = buildWorld(state, cache, now, Date.parse(at)).compounds[0];
    const { idx, x, y } = town.districtMap.get(names[i])!;
    return { idx, x, y };
  });
  state.factories = [{ ...repo, settlement: { totalLoc: 80 } }];
  const { idx, x, y } = buildWorld(state, cache, now, null).compounds[0].districts[0];
  for (const point of points) assert.deepEqual(point, { idx, x, y });
});
