import { townIdOf } from '../src/repository-bindings';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { auditWorld, lastingMoves, replaySnapshot } from '../src/world-audit';
import { readSnapshot } from '../src/snapshot-contract';
import { positionLifetime, positionTowns, worldPositions } from '../src/world-positions';
import { applyStatusPayload } from '../src/snapshot-state';
import { buildWorld, createWorldReplay } from '../src/layout/world';
import { timelineSpan } from '../src/timeline-state';
import { testState } from './state-fixture';

const input = () => readSnapshot(JSON.parse(readFileSync(new URL('./fixtures/world-audit.json', import.meta.url), 'utf8')));
const town = (name: string) => townIdOf(input().factories!.find(f => f.factory === name)!);
const at = (day: number) => Date.parse(`2026-12-0${day}T12:00:00Z`);

test('a replay can seek backwards without modifying the source snapshot', () => {
  const snapshot = input();
  const original = structuredClone(snapshot);
  const player = replaySnapshot(snapshot);
  const before = worldPositions(player.at(at(2)));
  assert.notDeepEqual(worldPositions(player.at(at(8))), before);
  assert.deepEqual(worldPositions(player.at(at(2))), before);
  assert.deepEqual(snapshot, original);
});

test('passing runs, carts and the agent bench change without moving lasting ground', () => {
  const steps = [...auditWorld(input(), { from: at(1), to: at(3), steps: 3 })];
  assert.deepEqual(steps.flatMap(s => s.moves), []);
  const change = steps[1].changes.find(c => c.town === town('mill'))!;
  assert.equal(change.commits, 0);
  assert.ok(change.sites.added.length);
  assert.ok(change.camp.removed.length);
  assert.ok(change.carts.added.length);
  assert.ok(change.bench.added.length);
  assert.ok(steps[1].positions.some(p => p.kind === 'agent'));
  assert.ok(steps[2].changes.find(c => c.town === town('mill'))!.sites.removed.length);
});

test('a folder commit only changes affected lasting things in its town', () => {
  const steps = [...auditWorld(input(), { from: at(4), to: at(5), steps: 2 })];
  const changed = steps[1];
  assert.ok(changed.moves.length, 'exercise actual geometry movement');
  assert.deepEqual(changed.changes.find(c => c.town === town('mill'))!.folders, ['src']);
  assert.equal(changed.changes.find(c => c.town === town('mill'))!.commits, 10);
  assert.ok(changed.moves.every(m => m.towns.includes(town('mill')) && !m.withoutCommit));
  const stable = (s: typeof changed) => s.positions.filter(p =>
    positionTowns(p).includes(town('neighbour')) || p.kind === 'coast' || p.kind === 'town'
    || p.kind === 'folder' && p.id.includes('docs'));
  assert.deepEqual(stable(steps[0]), stable(changed));
});

test('movement without a local commit fails even when a different town commits', () => {
  const steps = [...auditWorld(input(), { from: at(4), to: at(5), steps: 2 })];
  const before = steps[0].positions;
  const after = before.map(p => p.kind === 'town' && positionTowns(p).includes(town('neighbour')) ? { ...p, x: p.x + 1 } : p);
  const moves = lastingMoves(before, after, steps[1].changes);
  assert.equal(moves.length, 1);
  assert.equal(moves[0].withoutCommit, true);
});

test('audit windows include both endpoints, even outside history or shorter than a minute, and omitted bounds keep short history the UI hides', () => {
  {
    const from = at(1) - 20 * 86400000, to = from + 500;
    const steps = [...auditWorld(input(), { from, to, steps: 3 })];
    assert.deepEqual(steps.map(s => Date.parse(s.at)), [from, from + 250, to]);
    assert.ok(steps.every(s => !s.positions.some(p => p.kind === 'town')));
    const noHistory = readSnapshot({ schemaVersion: 1, at: new Date(at(1)).toISOString(), factories: [{ factory: 'empty', kind: 'repo' }] });
    assert.equal([...auditWorld(noHistory, { from: at(7), to: at(8), steps: 2 })][1].at, new Date(at(8)).toISOString());
    for (const options of [{ steps: 1 }, { steps: 2.5 }, { from: at(3), to: at(2) }, { to: NaN }]) {
      assert.throws(() => [...auditWorld(input(), options)]);
    }
  }
  {
    const from = at(1), to = from + 30_000;
    for (const stamp of [undefined, new Date(to).toISOString()]) {
      const snapshot = readSnapshot({ schemaVersion: 1, at: stamp, factories: [{ factory: 'short', kind: 'repo', settlement: {
        timeline: [{ at: new Date(from).toISOString(), total: 1 }, { at: new Date(to).toISOString(), total: 2 }],
      } }] });
      const state = testState();
      applyStatusPayload(state, snapshot);
      assert.equal(timelineSpan(state), null, 'the UI still hides histories shorter than a minute');
      for (const options of [{}, { from }, { to }]) {
        const steps = [...auditWorld(snapshot, { ...options, steps: 2 })];
        assert.deepEqual(steps.map(s => Date.parse(s.at)), [from, to]);
      }
    }
  }
});

test('flat positions keep identities when world collections are reordered', () => {
  const state = testState();
  applyStatusPayload(state, input());
  const world = buildWorld(state, state.layoutCache, at(7), at(2));
  const before = worldPositions(world);
  const reordered = structuredClone(world);
  reordered.compounds.reverse();
  reordered.trees.reverse();
  reordered.coast?.lobes.reverse();
  for (const c of reordered.compounds) {
    c.districts.reverse(); c.stations.reverse(); c.sites.reverse(); c.carts.reverse();
  }
  assert.deepEqual(worldPositions(reordered), before);
  assert.ok(before.every(p => typeof p.id === 'string' && Number.isFinite(p.x) && Number.isFinite(p.y)));
  assert.ok(before.some(p => positionLifetime[p.kind] === 'passing'));
});

test('tree seeds and coast sources expose movement rather than disguising it as a new identity', () => {
  const state = testState();
  applyStatusPayload(state, input());
  const world = buildWorld(state, state.layoutCache, at(7), at(2));
  const before = worldPositions(world);
  assert.ok(world.trees.length);
  world.trees[0][0] += 1;
  world.coast!.lobes[0].r += 1;
  const moves = lastingMoves(before, worldPositions(world), []);
  assert.ok(moves.some(m => m.kind === 'tree' && m.withoutCommit));
  assert.ok(moves.some(m => m.kind === 'coast' && m.withoutCommit));
});

test('street samples measure distance along the route, independently of collinear vertices', () => {
  const state = testState();
  applyStatusPayload(state, input());
  const world = buildWorld(state, state.layoutCache, at(7), at(2));
  const d = world.compounds[0].districts[0];
  d.renderRoad = [[0, 0], [8, 0], [8, 4]];
  const before = worldPositions(world);
  d.renderRoad = [[0, 0], [1, 0], [7, 0], [8, 0], [8, 3], [8, 4]];
  assert.deepEqual(lastingMoves(before, worldPositions(world), []), []);
});




test('audit sessions start cold after live rendering and preserve the live placement cache', () => {
  const snapshot = readSnapshot(JSON.parse(readFileSync(new URL('./fixtures/world-audit-seats.json', import.meta.url), 'utf8')));
  for (const stamp of [snapshot.at, undefined]) {
    const state = testState();
    const data = readSnapshot({ ...snapshot, at: stamp });
    applyStatusPayload(state, data);
    const now = Date.parse(snapshot.at!);
    state.world = buildWorld(state, state.layoutCache, now, null);
    const live = worldPositions(state.world);
    const liveCache = structuredClone(state.layoutCache);
    const expected = [...auditWorld(data, { from: at(2), to: at(8), steps: 4 })];
    state.tlLive = false;
    for (let run = 0; run < 2; run++) {
      const project = createWorldReplay(state);
      for (const step of expected) {
        state.world = project(Date.parse(step.at));
        assert.deepEqual(worldPositions(state.world), step.positions);
      }
    }
    assert.deepEqual(state.layoutCache, liveCache, 'historical bench assignments never overwrite the live cache');
    state.tlLive = true;
    state.world = buildWorld(state, state.layoutCache, now, null);
    assert.deepEqual(worldPositions(state.world), live, 'returning live restores the original placements');
  }
});
