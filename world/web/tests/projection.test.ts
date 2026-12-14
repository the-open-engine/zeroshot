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
