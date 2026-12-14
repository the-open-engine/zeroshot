import assert from 'node:assert/strict';
import test from 'node:test';
import { readDescriptor } from './harness-fixture';
import { testState } from './state-fixture';
import { makeStubCtx } from './skin-fixture';
import { buildWorld } from '../src/layout/world';
import { harnessDisplayName, harnessMeta } from '../src/format';
import { drawExternalWorker } from '../src/render-figures';
import { setHarnessCatalog, modelHarnessColor } from '../src/harness-catalog';

const descriptor = readDescriptor(new URL('./fixtures/harnesses/demo.toml', import.meta.url));

test('a descriptor tool keeps its snapshot style through projection and actual worker drawing', () => {
  const at = '2026-12-11T12:00:00Z';
  const state = testState();
  state.factories = [{ factory: 'demo', kind: 'repo', repoRoot: '/repo',
    settlement: { totalLoc: 5000, totalCommits: 10, firstAt: '2026-12-01T00:00:00Z', lastAt: at },
    folders: [{ name: 'src', loc: 5000, files: 5 }] }];
  state.externalAgents = [{ id: 'demo-agent:501', title: 'Demo work', harness: descriptor.id, label: descriptor.label,
    harnessStyle: { name: descriptor.label, ...descriptor.style },
    state: 'working', attachedTo: 'demo', cwd: '/repo', folder: 'src', started: at, lastActive: at }];
  const projected = buildWorld(state, null, Date.parse(at)).compounds[0].extWorking[0];
  assert.ok(projected, 'custom agent reaches the map');
  // A later catalog must not change the appearance captured in this snapshot.
  setHarnessCatalog([{ ...descriptor, style: { ...descriptor.style, color: '#000000' } }]);
  assert.equal(harnessMeta(projected.a).color, '#ff00aa');
  const fills: string[] = [];
  const ctx = new Proxy(makeStubCtx(), { set(target, key, value) {
    if (key === 'fillStyle') fills.push(value);
    return Reflect.set(target, key, value);
  } });
  drawExternalWorker({ ctx, state, cam: state.cam, reducedMotion: true } as never, projected, 0);
  assert.ok(fills.includes('#ff00aa'), 'body uses the descriptor color');
  assert.ok(fills.includes('#440033'), 'cloak uses the descriptor color');
});

test('snapshot catalog supplies names and model colors without a frontend tool list', () => {
  setHarnessCatalog([{ ...descriptor, models: ['demo-model'] }]);
  assert.equal(harnessDisplayName({ id: 'demo-agent' }, 'fallback'), 'Demo Agent');
  assert.equal(harnessDisplayName({ id: 'demo-agent', name: 'Renamed Agent' }, 'fallback'), 'Renamed Agent');
  assert.equal(harnessDisplayName({ id: 'unknown', label: 'Local Tool' }, 'fallback'), 'Local Tool');
  assert.equal(harnessMeta({ harness: 'DEMO-AGENT' }).name, 'demo');
  assert.equal(modelHarnessColor('demo-model-v2'), '#ff00aa');
  setHarnessCatalog([]);
  assert.equal(modelHarnessColor('demo-model-v2'), null, 'model cache follows the snapshot');
  assert.equal(harnessMeta({ harness: 'unknown', label: 'Local Tool' }).name, 'Local Tool');
});

test('disk and live replay keep the style observed at each time after the catalog changes or disappears', () => {
  const state = testState();
  const at = Date.parse('2026-12-11T12:00:00Z');
  const pink = { name: descriptor.label, ...descriptor.style };
  const green = { ...pink, color: '#00ff00' };
  state.factories = [{ factory: 'demo', kind: 'repo', repoRoot: '/repo',
    settlement: { totalLoc: 5000, totalCommits: 10, firstAt: '2026-12-01T00:00:00Z', lastAt: new Date(at).toISOString() },
    folders: [{ name: 'src', loc: 5000, files: 5 }] }];
  const base = { id: 'demo-agent:501', title: 'Demo work', harness: descriptor.id, attachedTo: 'demo', folder: 'src',
    harnessStyle: green, startedMs: at, endedMs: at + 60_000, spans: [[at, at + 60_000]] };
  for (const catalog of [[], [{ ...descriptor, style: { ...descriptor.style, color: '#000000' } }]]) {
    setHarnessCatalog(catalog);
    for (const history of [
      { harnessStyleTrail: [[at, pink], [at + 30_000, green]] as [number, typeof pink][] },
      { observations: [{ atMs: at, state: 'working', harnessStyle: pink }, { atMs: at + 30_000, state: 'working', harnessStyle: green }] },
    ]) {
      state.externalAgentTimeline = [{ ...base, ...history }];
      for (const [offset, color] of [[10_000, '#ff00aa'], [40_000, '#00ff00']] as const) {
        const projected = buildWorld(state, null, at + 60_000, at + offset).compounds[0].extWorking[0];
        assert.ok(projected);
        assert.equal(harnessMeta(projected.a).color, color);
      }
    }
  }
});
