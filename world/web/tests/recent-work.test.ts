import assert from 'node:assert/strict';
import test from 'node:test';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { indexRecentWork, lastWorkAt, workedInLastDay } from '../src/recent-work';
import { isVisible } from '../src/selectors';
import { testState } from './state-fixture';

test('the rolling day includes completed agent and factory work and excludes commit-only, CI-only and parked repos', () => {
  const state = testState();
  const now = Date.now(), cutoff = now - 86_400_000;
  const at = (ms: number) => new Date(ms).toISOString();
  state.lastAt = at(now);
  state.factories = [
    {factory:'commit', settlement:{lastAt:at(now)}},
    {factory:'CI', operations:{workflows:[{name:'test',state:'running',jobs:[]}]}},
    {factory:'lane', lanes:[{lane:'A', state:'running'}]},
    {factory:'ended lane', runTimeline:[{id:'run',ended:at(cutoff)}]},
    {factory:'standalone', repoRoot:'/repo'},
  ];
  state.externalAgentTimeline = [
    {id:'a', title:'', attachedTo:'boundary', spans:[[cutoff - 55,cutoff]]},
    {id:'b', title:'', attachedTo:'old', spans:[[cutoff - 70,cutoff - 1]]},
    {id:'c', title:'', attachedTo:'parked', lastActive:at(cutoff-1), spans:[[cutoff-100,now]]},
  ];
  state.externalAgents = [{id:'now', title:'', attachedTo:'live', state:'working'}];
  state.expeditionTimeline = [{run:'run',title:'',repoRoot:'/repo',endedAt:at(now - 100)}];
  state.lastWorkByRepo = indexRecentWork(state);
  const names = ['commit','CI','lane','ended lane','standalone','boundary','old','parked','live'];
  assert.deepEqual(names.filter(n => workedInLastDay(state,n,now)), ['lane','ended lane','standalone','boundary','live']);
  assert.equal(workedInLastDay(state, 'boundary', now + 1), false);
});

test('recent-work filtering keeps the same village coordinates', () => {
  const state = testState();
  state.factories = Array.from({length:19}, (_,i)=>({factory:'village-'+i,kind:'repo'}));
  const cache = createLayoutCache();
  const positions = () => new Map(buildWorld(state,cache).compounds.map(c=>[c.f.factory,[c.cx,c.cy]]));
  const original = positions();
  const selected = 'village-4';
  state.onlyWorked24h = true;
  state.lastWorkByRepo.set(selected, Date.now()-1000);
  assert.deepEqual([...positions()], [[selected,original.get(selected)]]);
});

test('recent-work isolates duplicate repository names and binds repoId-only sessions', () => {
  const state = testState();
  const now = Date.now();
  const at = (ms: number) => new Date(ms).toISOString();
  state.lastAt = at(now);
  state.factories = [
    { factory: 'api', kind: 'repo', repoId: 'github.com/org-a/api', repoRoot: '/org-a/api' },
    { factory: 'api', kind: 'repo', repoId: 'github.com/org-b/api', repoRoot: '/org-b/api' },
  ];
  state.externalAgents = [
    { id: 'worker-b', title: 'Work', repoId: 'github.com/org-b/api', state: 'working' },
  ];
  state.lastWorkByRepo = indexRecentWork(state);
  assert.equal(lastWorkAt(state, state.factories[0]), undefined);
  assert.equal(lastWorkAt(state, state.factories[1]), now);
  assert.equal(workedInLastDay(state, state.factories[0], now), false);
  assert.equal(workedInLastDay(state, state.factories[1], now), true);
  state.onlyWorked24h = true;
  assert.equal(isVisible(state, state.factories[0]), false);
  assert.equal(isVisible(state, state.factories[1]), true);
});
