import assert from 'node:assert/strict';
import test from 'node:test';
import { indexRecentWork } from '../src/recent-work';
import { isVisible, lastCommitAgeDays, settlementAgeDays, vitalityFromDays } from '../src/selectors';
import { testState } from './state-fixture';

test('recent agent activity revives old repos while dormant repos fade and remain reachable by age', () => {
  const state = testState();
  const now = Date.now();
  const at = (days: number) => new Date(now - days * 86_400_000).toISOString();
  state.lastAt = at(0);
  state.factories = [
    { factory:'recent', kind:'repo', auto:true, settlement:{lastAt:at(365)} },
    { factory:'dormant', kind:'repo', auto:true, settlement:{lastAt:at(0)} },
    { factory:'working', kind:'repo', auto:true, settlement:{lastAt:at(365)} },
  ];
  state.externalAgentTimeline = [
    {id:'recent', title:'', attachedTo:'recent', endedAt:at(0.5)},
    {id:'dormant', title:'', attachedTo:'dormant', endedAt:at(20)},
  ];
  state.externalAgents = [{id:'working', title:'', attachedTo:'working', state:'working'}];
  state.lastWorkByRepo = indexRecentWork(state);
  assert.equal(settlementAgeDays(state, state.factories[0], null, now), 0.5);
  assert.equal(settlementAgeDays(state, state.factories[1], null, now), 20);
  assert.equal(settlementAgeDays(state, state.factories[2], null, now), 0);
  const vitality = state.factories.map(f => vitalityFromDays(settlementAgeDays(state, f, null, now)));
  assert.ok(vitality[1] < vitality[0]);
  assert.equal(vitality[2], 1);
  state.onlyWorked24h = true;
  assert.deepEqual(state.factories.filter(f=>isVisible(state,f)).map(f=>f.factory), ['recent','working']);
  state.onlyWorked24h = false;
  assert.equal(state.factories.filter(f=>isVisible(state,f)).length, 3);
});

test('commit age stays factual while activity changes dormancy, including replay and unknown history', () => {
  const state = testState();
  const now = Date.now();
  const day = 86_400_000;
  const at = (days: number) => new Date(now - days * day).toISOString();
  const repo = { factory:'recent', kind:'repo', auto:true, settlement:{lastAt:at(100)} };
  state.factories = [repo];
  state.externalAgentTimeline = [{id:'done', title:'', attachedTo:'recent', endedAt:at(.5)}];
  state.lastWorkByRepo = indexRecentWork(state);
  assert.equal(settlementAgeDays(state, repo, null, now), .5);
  assert.equal(lastCommitAgeDays(repo.settlement, null, now), 100);
  state.externalAgents = [{id:'live', title:'', attachedTo:'recent', state:'working'}];
  assert.equal(settlementAgeDays(state, repo, null, now), 0);
  assert.equal(lastCommitAgeDays(repo.settlement, null, now), 100);
  assert.equal(lastCommitAgeDays(undefined, null, now), null);
  assert.equal(lastCommitAgeDays({}, null, now), null);
  assert.equal(lastCommitAgeDays(repo.settlement, now - 50 * day, now), 50);
  assert.equal(lastCommitAgeDays(repo.settlement, now - 110 * day, now), null);
  const timeline = [{at:at(100), total:1}, {at:at(20), total:2}];
  assert.equal(lastCommitAgeDays({lastAt:at(20), timeline}, now - 50 * day, now), 50);
  assert.equal(lastCommitAgeDays({timeline}, now - 110 * day, now), null);
  // A big repo's frames are months apart, so a commit between two of them is dated by its day and the town stays lived in.
  const age = lastCommitAgeDays({lastAt:at(20), timeline, commitDays:[Math.floor((now - 52 * day) / day)]}, now - 50 * day, now)!;
  assert.ok(age >= 2 && age < 3, String(age));
});

test('per-repository activity survives a busy repo exhausting the replay timeline', () => {
  const state = testState();
  const now = Date.now();
  const at = (days: number) => new Date(now - days * 86_400_000).toISOString();
  state.lastAt = at(0);
  state.factories = [
    {factory:'busy', kind:'repo', auto:true, settlement:{lastAt:at(100)}, lastAgentActivityAt:at(.1)},
    {factory:'quiet', kind:'repo', auto:true, settlement:{lastAt:at(100)}, lastAgentActivityAt:at(.5)},
    {factory:'dormant', kind:'repo', auto:true, settlement:{lastAt:at(100)}, lastAgentActivityAt:at(20)},
    {factory:'invalid', kind:'repo', auto:true, settlement:{lastAt:at(100)}, lastAgentActivityAt:'invalid'},
    {factory:'future', kind:'repo', auto:true, settlement:{lastAt:at(100)}, lastAgentActivityAt:at(-1)},
  ];
  state.externalAgentTimeline = Array.from({length:240}, (_,i) => ({id:`busy-${i}`, title:'Code', attachedTo:'busy', endedAt:at(.1)}));
  state.lastWorkByRepo = indexRecentWork(state);
  assert.equal(settlementAgeDays(state, state.factories[1], null, now), .5);
  assert.equal(lastCommitAgeDays(state.factories[1].settlement, null, now), 100);
  state.onlyWorked24h = true;
  assert.deepEqual(state.factories.filter(f => isVisible(state,f)).map(f => f.factory), ['busy','quiet']);
  state.onlyWorked24h = false;
  assert.equal(state.factories.filter(f => isVisible(state,f)).length, 5);
});
