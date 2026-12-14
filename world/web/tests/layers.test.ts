import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import * as React from 'react';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { layers, registerLayer } from '../src/layers/registry';
import { collectLayerLabels, drawLayers, layerPositions, registerLayerHits, runLayerPhase, worldLayers } from '../src/layers/runtime';
import type { Layer, LayerLabel } from '../src/layers/types';
import { GroundSpace } from '../src/ground-space';
import { createHitRegistry, hitAt, hitId } from '../src/hit-testing';
import { createCommandRegistry, registerCoreCommands } from '../src/palette-commands';
import { positionLifetime, worldPositions } from '../src/world-positions';
import { applyStatusPayload } from '../src/snapshot-state';
import { readSnapshot } from '../src/snapshot-contract';
import type { WorldApp } from '../src/app-types';
import type { FilterActions } from '../src/filter-actions';
import type { Selection, World } from '../src/world-types';
import { makeStubCtx, testGeometry } from './skin-fixture';
import { testState } from './state-fixture';

const at = Date.parse('2026-12-02T12:00:00Z');
function state() {
  const s = testState();
  applyStatusPayload(s, readSnapshot(JSON.parse(readFileSync(new URL('./fixtures/world-audit.json', import.meta.url), 'utf8'))));
  return s;
}
function lasting(w: World) {
  return [
    ...worldPositions(w).filter(p => positionLifetime[p.kind] === 'lasting'),
    ...layerPositions(w).filter(p => p.lifetime === 'lasting'),
  ];
}

// This feature exists only in this file. No production registry, skin, router, types or layout edits.
test('one registered feature reaches projection, claims, paint, picks, labels and commands', async () => {
  const s = state(), before = buildWorld(s, createLayoutCache(), at, null);
  let derives = 0, draws = 0, commands = 0, claims = 0;
  const selection: Selection = { kind: 'layer:probe', layerId: 'probe', itemId: 'one' };
  const probe: Layer<{ id: string; x: number; y: number; at: number }> = {
    id: 'probe', phase: 'work', lifetime: 'passing',
    derive(ctx) { derives++; return [{ id: 'one', x: 0, y: 0, at: ctx.at }]; },
    key: item => item.id, position: item => item,
    claim(ground, items) { claims++; for (const item of items) ground.add({ ...item, r: 200 }); },
    draw() { draws++; },
    hits(env) { env.hits.addPoint({ ...selection, x: 600, y: 500, r: 10, label: 'Probe' }); },
    labels(ctx) { ctx.add({ id: 'probe-label', x: 600, y: 500, prio: 1, cls: 'wl', html: 'Probe', selection, onclick: () => ctx.actions.openInspect(selection) }); return []; },
    selections: { 'layer:probe': { id: sel => `probe:${sel.itemId}`, priority: 3 } },
    commands: () => [{ id: 'probe-command', label: 'Show probe', run() { commands++; } }],
  };
  const dispose = registerLayer(probe);
  try {
    s.world = buildWorld(s, createLayoutCache(), at, null);
    assert.equal(derives, 1); assert.equal(claims, 1);
    assert.deepEqual(lasting(s.world), lasting(before), 'even a huge passing claim cannot move trees, streets or the coast');
    const g = testGeometry(makeStubCtx()), hits = createHitRegistry();
    const env = { ...g._env, state: s, hits, cam: s.cam };
    runLayerPhase('work', { state: s, world: s.world, ground: new GroundSpace(), streets: [], towns: [], at, nowMs: at });
    for (let i = 0; i < 3; i++) drawLayers(g, undefined, { env, t: i, shown: s.world.compounds });
    assert.equal(draws, 3); assert.equal(derives, 1); assert.equal(claims, 1);
    registerLayerHits(env);
    assert.equal(hitAt(hits, 600, 500)?.kind, 'layer:probe');
    assert.equal(hitId(selection), 'probe:one');
    const labels: LayerLabel[] = [];
    let inspected: Selection | undefined;
    collectLayerLabels({ state: s, cam: s.cam, add: label => labels.push(label), actions: { openInspect: sel => { inspected = sel; } } });
    labels.find(label => label.id === 'probe-label')!.onclick(); assert.deepEqual(inspected, selection);
    const registry = createCommandRegistry();
    registerCoreCommands({ state: s, snapshot: { available: () => false } } as WorldApp, registry, {} as FilterActions);
    registry.entries().find(c => c.id === 'command:probe-command')!.run(); assert.equal(commands, 1);
    s.world = buildWorld(s, createLayoutCache(), at, at + 1);
    const item = worldLayers(s.world).find(b => b.layer.id === probe.id)!.items[0] as { at: number };
    assert.equal(item.at, at + 1, 'seek derives the requested replay time');
    assert.ok(derives > 1);
  } finally { dispose(); }
});

test('phase validation rejects passing foundations, late lasting ground and duplicate hit ownership', () => {
  const base: Layer<never> = { id: 'invalid', lifetime: 'passing', phase: 'towns', derive: () => [], key: () => '', position: () => ({ x: 0, y: 0 }), draw() {} };
  assert.throws(() => registerLayer(base), /cannot claim/);
  assert.throws(() => registerLayer({ ...base, lifetime: 'lasting', phase: 'work' }), /cannot claim/);
  assert.throws(() => registerLayer({ ...base, phase: 'work', selections: { marker: {} } }), /Duplicate layer hit kind/);
});

// Every future registration participates automatically, including its own lasting coordinates.
test('every registered layer runs at its phase and obeys lasting versus passing layout during work transitions', () => {
  const s = state(), cache = createLayoutCache();
  const worlds = [1, 2, 3].map(day => buildWorld(s, cache, at, Date.parse(`2026-12-0${day}T12:00:00Z`)));
  for (const layer of layers()) for (const w of worlds) {
    assert.ok(worldLayers(w).some(b => b.layer === layer), `${layer.id} ran at its phase`);
  }
  const first = new Map(lasting(worlds[0]).map(p => [p.id, [p.x, p.y]]));
  for (const w of worlds.slice(1)) for (const p of lasting(w)) {
    if (first.has(p.id)) assert.deepEqual([p.x, p.y], first.get(p.id), p.id);
  }
});
