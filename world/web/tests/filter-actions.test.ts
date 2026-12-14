import test from 'node:test';
import assert from 'node:assert/strict';
import { createFilterActions } from '../src/filter-actions';
import { createPrefStore, createStore } from '../src/store';

const caps = { localActions: false, chat: false, recording: false };

test('legacy dashboard filters cannot hide recorded history when the player opens', () => {
  const prefs = createPrefStore({ getItem: () => 'true', setItem() {} });
  const state = createStore(prefs, caps);
  assert.equal(state.onlyActive || state.onlyWorked24h || state.onlyFactories, false);
  assert.equal(state.tlLive, false);
});

test('map label mode and tooltips default sensibly, persist, cycle, and survive filter clears', () => {
  const saved = new Map<string, string>();
  const prefs = createPrefStore({ getItem: key => saved.get(key) ?? null, setItem: (key, value) => { saved.set(key, value); } });
  const state = createStore(prefs, caps);
  assert.equal(state.labelMode, 'minimal');
  assert.equal(state.showAllLabels, false);
  assert.equal(state.showTooltips, true);
  let filterUpdates = 0, displayUpdates = 0;
  const filters = createFilterActions(state, prefs, () => filterUpdates++, () => displayUpdates++);
  filters.toggleLabels();
  assert.equal(state.labelMode, 'all');
  assert.equal(state.showAllLabels, true);
  assert.equal(filterUpdates, 0);
  assert.equal(displayUpdates, 1);
  assert.equal(createStore(prefs, caps).labelMode, 'all');
  filters.toggleLabels();
  assert.equal(state.labelMode, 'off');
  assert.equal(createStore(prefs, caps).labelMode, 'off');
  filters.setTooltips(false);
  assert.equal(state.showTooltips, false);
  assert.equal(createStore(prefs, caps).showTooltips, false);
  filters.clear();
  assert.equal(state.labelMode, 'off', 'clearing settlement filters keeps display label mode');
  assert.equal(state.showTooltips, false, 'clearing settlement filters keeps tooltip setting');
  filters.toggleLabels();
  assert.equal(createStore(prefs, caps).labelMode, 'minimal');
  filters.toggleTooltips();
  assert.equal(createStore(prefs, caps).showTooltips, true);
  assert.equal(createStore(createPrefStore(null, '?labels=off&tooltips=0'), caps).labelMode, 'off');
  assert.equal(createStore(createPrefStore(null, '?labels=off&tooltips=0'), caps).showTooltips, false);
});
