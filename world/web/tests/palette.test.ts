import test from 'node:test';
import assert from 'node:assert/strict';
import { createSearchIndex, searchPalette, type SearchEntry } from '../src/palette-search';
import { paletteTargets } from '../src/palette-targets';
import { createCommandRegistry, registerCoreCommands } from '../src/palette-commands';
import { createPngSnapshot } from '../src/png-snapshot';
import { createFilterActions } from '../src/filter-actions';
import { createStore, createPrefStore } from '../src/store';
import type { WorldApp } from '../src/app-types';

const row = (id: string, section: string, label: string, active = false): SearchEntry => ({ id, section, label, active, detail: '', run() {} });
const ids = (index: ReturnType<typeof createSearchIndex>, query: string, recent: string[] = []) => searchPalette(index, query, recent).flatMap(g => g.entries.map(e => e.id));

test('fuzzy search matches gaps, paths and accents, prioritizes prefixes, and bounds rendering without limiting search', () => {
  const index = createSearchIndex([
    row('gap', 'Settlements', 'compiler parser'), row('exact', 'Settlements', 'cpp'),
    row('folder', 'Districts / Folders', 'src/CrèmeParser'),
    row('weak', 'Agents', 'scan read code from repo making entries parse results'),
    // More rows than one group shows, so the last row proves search still reaches past the display cap.
    ...Array.from({ length: 200 }, (_, i) => row(`repo${i}`, 'Settlements', `repository-${i}`)),
  ]);
  assert.equal(ids(index, 'cpp')[0], 'exact');
  assert.ok(ids(index, 'cpp').includes('gap'));
  assert.equal(ids(index, 'src creme')[0], 'folder');
  assert.deepEqual(ids(index, 'repository-199'), ['repo199']);
  assert.ok(ids(index, '').length <= 120);
  assert.deepEqual(ids(index, 'xyz-not-here'), []);
});

test('empty search surfaces deduplicated recent jumps and active agents first, tolerating removed recents', () => {
  const index = createSearchIndex([row('r', 'Settlements', 'Repo'), row('a', 'Agents', 'Active', true), row('i', 'Agents', 'Idle')]);
  const groups = searchPalette(index, '', ['gone', 'r', 'a']);
  assert.deepEqual(groups.map(g => g.title), ['Recent jumps', 'Agents']);
  assert.deepEqual(ids(index, '', ['gone', 'r', 'a']), ['r', 'a', 'i']);
  assert.equal(searchPalette(index, '', [])[0].title, 'Active agents');
});

function fixture() {
  const prefs = createPrefStore(null, '');
  const state = createStore(prefs, { localActions: false, chat: false, recording: false });
  state.factories = [{ factory: 'project', kind: 'repo', repoRoot: '/project', folders: [{ name: 'src/parser' }], waiting: [{ number: 22, title: 'Global fuzzy palette' }],
    lanes: [{ lane: 'one', state: 'running', run: 'shared', title: 'Factory build' }] }];
  state.externalAgents = [{ id: 'live', title: 'Codex task', harness: 'codex', state: 'working', attachedTo: 'project' },
    { id: 'idle', title: 'Claude task', harness: 'claude', state: 'idle', attachedTo: 'project' }];
  state.expeditions = [{ run: 'shared', title: 'Build', attachedTo: 'project' }];
  state.expeditionTimeline = [{ run: 'recent', title: 'Recent run', attachedTo: 'project', ended: new Date().toISOString() },
    { run: 'old', title: 'Old run', ended: '2000-01-01T00:00:00Z' }];
  return { state, prefs, snapshot: createPngSnapshot(state, prefs, { paint() {}, closeMenus() {}, changed() {} }) } as WorldApp;
}

test('registry checks current availability and exposes real actions with capability gates', () => {
  const app = fixture(), registry = createCommandRegistry();
  let applied = 0;
  registerCoreCommands(app, registry, createFilterActions(app.state, app.prefs, () => applied++));
  assert.equal(registry.entries().some(e => e.id === 'command:record'), false);
  const labelsCmd = registry.entries().find(e => e.id === 'command:showAllLabels')!;
  assert.match(labelsCmd.label, /minimal/i);
  labelsCmd.run();
  assert.equal(app.state.labelMode, 'all');
  assert.match(registry.entries().find(e => e.id === 'command:showAllLabels')!.label, /all/i);
  const tipsCmd = registry.entries().find(e => e.id === 'command:showTooltips')!;
  assert.match(tipsCmd.label, /on/i);
  tipsCmd.run();
  assert.equal(app.state.showTooltips, false);
  assert.match(registry.entries().find(e => e.id === 'command:showTooltips')!.label, /off/i);
  let enabled = false, invoked = false;
  const unregister = registry.register({ id: 'future', label: 'Future feature', available: () => enabled, run: () => { invoked = true; } });
  assert.equal(registry.entries().some(e => e.id === 'command:future'), false);
  enabled = true; registry.entries().find(e => e.id === 'command:future')!.run();
  assert.equal(invoked, true); unregister();
  assert.equal(registry.entries().some(e => e.id === 'command:future'), false);
});
