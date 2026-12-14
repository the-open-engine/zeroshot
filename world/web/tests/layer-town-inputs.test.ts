import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { GroundSpace } from '../src/ground-space';
import { registerLayer } from '../src/layers/registry';
import { pipelineLayer } from '../src/layers/pipeline/layer';
import { drawLayers, runLayerPhase, worldLayers } from '../src/layers/runtime';
import type { DeriveContext, Layer, LayerPhase } from '../src/layers/types';
import { testState } from './state-fixture';
import { makeStubCtx, testGeometry } from './skin-fixture';

function scene() {
  const fixture = JSON.parse(readFileSync(new URL('./fixtures/agent-collisions.json', import.meta.url), 'utf8'));
  const state = Object.assign(testState(), fixture);
  state.factories[0].pipeline = { state: 'ready', mainCi: 'passing', pullRequests: [{ number: 11, title: 'PR', branch: 'feature', ci: 'passing' }] };
  return { state, at: Date.parse(fixture.at) };
}

test('phase contexts expose town anchors, then placed folders, then stations before work exists', () => {
  const { state, at } = scene();
  const contexts = new Map<LayerPhase, DeriveContext>();
  const phases: LayerPhase[] = ['towns', 'highways', 'folders', 'metaTowers', 'streets'];
  const disposers = phases.map(phase => registerLayer({
    id: `town-input-${phase.toLowerCase()}`, phase, lifetime: 'lasting',
    derive(ctx) {
      assert.equal(ctx.towns.length, 1);
      assert.equal(ctx.towns[0].snap.founded, true);
      if (phase !== 'streets') assert.equal(ctx.world.compounds.length, 0, 'the public placement input precedes finished compounds');
      contexts.set(phase, ctx); return [];
    },
    key: () => '', position: () => ({ x: 0, y: 0 }), draw() {},
  }));
  try {
    const world = buildWorld(state, createLayoutCache(), at);
    for (const phase of phases) {
      const town = contexts.get(phase)!.towns[0];
      assert.equal(town.townId, world.compounds[0].townId);
      assert.deepEqual([town.cx, town.cy], [world.compounds[0].cx, world.compounds[0].cy]);
      if (phase === 'towns' || phase === 'highways') {
        assert.equal(town.folders, undefined); assert.equal(town.stations, undefined);
      } else {
        assert.ok(town.folders!.districts.length);
        assert.equal(town.folders!.districtMap.size, world.compounds[0].districtMap.size);
        assert.ok(town.folders!.liveOuterR >= town.folders!.coreR);
        if (phase === 'folders') assert.equal(town.stations, undefined);
        else assert.deepEqual(town.stations, world.compounds[0].stations);
      }
    }
    const ctx = contexts.get('metaTowers')!;
    const captured = pipelineLayer.capture!(ctx);
    // A fresh world and state have no private preparation or observation ledger.
    const clone = { ...ctx, towns: structuredClone(ctx.towns), world: structuredClone(world), state: testState(), ground: new GroundSpace() };
    const expected = pipelineLayer.derive(ctx, captured);
    assert.deepEqual(pipelineLayer.derive(clone, structuredClone(captured)), expected);
    assert.equal(expected.filter(item => item.kind === 'prYard').length, 1);
    assert.equal(clone.ground.circles.length, 0, 'pure derivation never claims ground');
  } finally { disposers.forEach(dispose => dispose()); }
});

test('a test-only lasting town landmark claims before sites and camps using only the layer contract', () => {
  const { state, at } = scene();
  const baseline = buildWorld(state, createLayoutCache(), at);
  const town = baseline.compounds[0], site = town.sites[0];
  assert.ok(site);
  // Choose a town-relative landmark location occupied by work in the unextended map.
  const offset = { x: site.x - town.cx, y: site.y - town.cy };
  const landmark: Layer<{ id: string; x: number; y: number; r: number }> = {
    id: 'lasting-town-landmark', phase: 'metaTowers', lifetime: 'lasting',
    derive(ctx) {
      return ctx.towns.map(town => {
        assert.ok(town.folders); assert.ok(town.stations);
        return { id: town.townId, x: town.cx + offset.x, y: town.cy + offset.y, r: 1.2 };
      });
    },
    claim(ground, items) { items.forEach(item => ground.add(item)); },
    key: item => item.id, position: item => item, draw() {},
  };
  const dispose = registerLayer(landmark);
  try {
    const cache = createLayoutCache();
    const built = buildWorld(state, cache, at);
    const placed = worldLayers(built).find(batch => batch.layer.id === landmark.id)!.items[0] as { x: number; y: number; r: number };
    assert.deepEqual([placed.x, placed.y], [site.x, site.y]);
    for (const comp of built.compounds) {
      for (const work of [...comp.sites, ...comp.sites.flatMap(s => s.camp ? [s.camp] : []), ...(comp.camp ? [comp.camp] : [])]) {
        assert.ok(Math.hypot(work.x - placed.x, work.y - placed.y) > placed.r, 'passing sites and camps avoid the claimed landmark');
      }
    }
    assert.notDeepEqual([built.compounds[0].sites[0].x, built.compounds[0].sites[0].y], [site.x, site.y]);
    state.factories[0].lanes = []; state.externalAgents = []; state.expeditions = [];
    const quiet = buildWorld(state, cache, at + 1000);
    const quietItem = worldLayers(quiet).find(batch => batch.layer.id === landmark.id)!.items[0];
    assert.deepEqual(quietItem, placed, 'ending work does not move the lasting town landmark');
    const replay = buildWorld(state, cache, at + 1000, at);
    assert.deepEqual(worldLayers(replay).find(batch => batch.layer.id === landmark.id)!.items[0], placed,
      'replay uses the same town anchor through the public context');
  } finally { dispose(); }
});

test('registry captures observation memory once per rebuild and keeps derive and frames independent of it', () => {
  const { state, at } = scene();
  let captures = 0, derives = 0, memory = 7;
  const probe: Layer<{ value: number }, number> = {
    id: 'captured-observation', phase: 'work', lifetime: 'passing',
    capture() { captures++; return memory; },
    derive(_ctx, captured) { derives++; return [{ value: captured }]; },
    key: () => 'one', position: () => ({ x: 0, y: 0 }), draw() {},
  };
  const dispose = registerLayer(probe);
  try {
    state.world = buildWorld(state, createLayoutCache(), at);
    memory = 9;
    const ctx = { state, world: state.world, at, nowMs: at, ground: new GroundSpace(), streets: [], towns: [] };
    runLayerPhase('work', ctx);
    const g = testGeometry(makeStubCtx());
    drawLayers(g, undefined, { env: { ...g._env, state }, t: 1, shown: state.world.compounds });
    assert.equal(captures, 1); assert.equal(derives, 1);
    assert.deepEqual(worldLayers(state.world).find(batch => batch.layer.id === probe.id)!.items, [{ value: 7 }]);
    state.world = buildWorld(state, createLayoutCache(), at + 1);
    assert.equal(captures, 2); assert.equal(derives, 2);
    assert.deepEqual(worldLayers(state.world).find(batch => batch.layer.id === probe.id)!.items, [{ value: 9 }]);
  } finally { dispose(); }
});
