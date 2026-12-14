import { townIdOf, factoryById } from '../src/repository-bindings';
import assert from 'node:assert/strict';
import test from 'node:test';
import { createStore, createPrefStore } from '../src/store';
import { isVisible, visibleTownIds } from '../src/selectors';
import { excludedTownIds } from '../src/target-visibility';
import { scopeRowMeta, sortScopeTowns } from '../src/hud/scope-meta';
import { createTargetActions } from '../src/target-actions';
import type { Factory } from '../src/factory-types';
import type { WorldTransport } from '../src/types';

function makeRepo(name: string, extra: Partial<Factory> = {}): Factory {
  return {
    factory: name,
    kind: 'repo',
    auto: false,
    repoRoot: `/repos/${name}`,
    branch: 'feat/noisy-branch-name',
    diff: { files: 3, added: 12, deleted: 4 },
    ...extra,
  };
}

function liveState(factories: Factory[], liveAgents: { attachedTo: string }[] = []) {
  const prefs = createPrefStore(null, '');
  const state = createStore(prefs, { localActions: true, chat: true, recording: true });
  state.factories = factories;
  state.externalAgents = liveAgents.map((a, i) => ({
    id: `ext-${i}`,
    title: 'Working',
    harness: 'claude',
    state: 'working',
    attachedTo: a.attachedTo,
  }));
  return state;
}

test('live mode shows explicit targets and live auto repos while collapsing idle auto repos', () => {
  const state = liveState(
    [
      makeRepo('core', { auto: false }),
      makeRepo('live-auto', { auto: true }),
      makeRepo('old-auto', { auto: true }),
      makeRepo('hidden-explicit', { auto: false }),
    ],
    [{ attachedTo: 'live-auto' }],
  );
  state.hiddenTargets.add('/repos/hidden-explicit');

  assert.deepEqual(
    visibleTownIds(state).map((i) => factoryById(state.factories, i).factory),
    ['core', 'live-auto'],
  );
  const { discovered, hidden } = excludedTownIds(state, (s, f) =>
    s.externalAgents.some((a) => a.attachedTo === f.factory && a.state === 'working'),
  );
  assert.deepEqual(discovered.map((i) => factoryById(state.factories, i).factory), ['old-auto']);
  assert.deepEqual(hidden.map((i) => factoryById(state.factories, i).factory), ['hidden-explicit']);
});

test('first-run auto-only users without explicit targets or live agents keep discovered repos visible', () => {
  const state = liveState([
    makeRepo('auto-a', { auto: true }),
    makeRepo('auto-b', { auto: true }),
  ]);
  assert.deepEqual(
    visibleTownIds(state).map((i) => factoryById(state.factories, i).factory),
    ['auto-a', 'auto-b'],
  );
});

test('embed mode keeps auto repos visible unless explicitly hidden', () => {
  const prefs = createPrefStore(null, '');
  const state = createStore(prefs, { localActions: false, chat: false, recording: true });
  state.factories = [
    makeRepo('explicit', { auto: false }),
    makeRepo('auto-idle', { auto: true }),
  ];
  assert.equal(isVisible(state, state.factories[1]), true);
  state.hiddenTargets.add('/repos/auto-idle');
  assert.equal(isVisible(state, state.factories[1]), false);
});

test('scope switcher sorts active settlements first and omits noisy idle branch metadata', () => {
  const state = liveState(
    [
      makeRepo('.github', { branch: 'docs/category-discovery' }),
      makeRepo('anyshot', { branch: 'feat/anyshot-topology-planner' }),
      makeRepo('company', { branch: 'main', settlement: { totalCommits: 42 } }),
      makeRepo('zeroshot-world', { branch: 'main' }),
    ],
    [{ attachedTo: 'company' }, { attachedTo: 'zeroshot-world' }],
  );

  const sorted = sortScopeTowns(state, state.factories.map(townIdOf)).map((i) => factoryById(state.factories, i).factory);
  assert.deepEqual(sorted, ['company', 'zeroshot-world', '.github', 'anyshot']);
  assert.deepEqual(scopeRowMeta(state, state.factories[0]), ['', '']);
  assert.deepEqual(scopeRowMeta(state, state.factories[1]), ['', '']);
  assert.deepEqual(scopeRowMeta(state, state.factories[2]), ['42 commits', '']);
});

test('createTargetActions toggles visibility, promotes discovered repos, adds targets, and clears hidden', async () => {
  const calls: string[] = [];
  const state = liveState([
    makeRepo('core', { auto: false }),
    makeRepo('old-auto', { auto: true }),
  ]);
  let changed = 0;
  const transport: WorldTransport = {
    capabilities: { localActions: true, chat: true, recording: true },
    fetchStatus: async () => ({ loading: true }),
    fetchSkins: async () => ({ skins: [] }),
    fetchTargets: async () => ({
      targets: ['/repos/core'],
      hidden: [],
      editable: true,
      canBrowse: true,
    }),
    setTargetVisibility: async (target, visible, promote) => {
      calls.push(`vis:${target}:${visible}:${promote}`);
      return {
        ok: true,
        targets: promote ? ['/repos/core', target] : ['/repos/core'],
        hidden: visible ? [] : [target],
      };
    },
    addTarget: async (path) => {
      calls.push(`add:${path}`);
      return { ok: true, path, name: 'fresh', targets: ['/repos/core', path], hidden: [] };
    },
    clearHiddenTargets: async () => {
      calls.push('clear');
      return { ok: true, hidden: [] };
    },
    browseTargetFolder: async (initialDir) => {
      calls.push(`browse:${initialDir || ''}`);
      return { cancelled: false, path: '/repos/picked', name: 'picked', kind: 'repo' };
    },
  };

  const actions = createTargetActions(state, transport, () => { changed += 1; });
  await actions.loadCatalog();
  assert.equal(state.targetsEditable, true);
  assert.equal(state.canBrowseTargets, true);
  assert.equal(state.configuredTargets.has('/repos/core'), true);

  await actions.setSettlementVisible(townIdOf(state.factories[0]), false);
  assert.equal(state.hiddenTargets.has('/repos/core'), true);
  assert.equal(calls.includes('vis:/repos/core:false:false'), true);

  await actions.setSettlementVisible(townIdOf(state.factories[1]), true);
  assert.equal(state.shownAutoTargets.has('/repos/old-auto'), true);
  assert.equal(calls.includes('vis:/repos/old-auto:true:true'), true);

  const added = await actions.addTargetPath('/repos/fresh');
  assert.equal(added.ok, true);
  assert.equal(state.configuredTargets.has('/repos/fresh'), true);

  const picked = await actions.browseTargetFolder();
  assert.equal(picked.path, '/repos/picked');
  assert.equal(calls.includes('browse:/repos'), true);

  await actions.clearHiddenTargets();
  assert.equal(state.hiddenTargets.size, 0);
  assert.ok(changed >= 5);
});
