import { townIdOf } from '../src/repository-bindings';
import assert from 'node:assert/strict';
import test from 'node:test';
import { pairKey } from '../src/layout/roads';
import { placeSettlementCells } from '../src/town-placement';
import type { Factory, Relation } from '../src/factory-types';

const NAMES = ['core', 'cli', 'docs', 'site', 'app', 'infra', 'sdk', 'bench', 'ops', 'labs'];

function towns(names: string[]): Factory[] {
  return names.map((factory, i) => ({
    factory, repoRoot: '/' + factory, kind: 'repo',
    settlement: { firstAt: new Date(Date.UTC(2024, i, 1)).toISOString() },
  }) as Factory);
}

const RELATIONS: Relation[] = [
  { from: 'cli', to: 'core', weight: 40, grade: 2, mutual: true },
  { from: 'sdk', to: 'core', weight: 20, grade: 2 },
  { from: 'app', to: 'sdk', weight: 9, grade: 1 },
  { from: 'site', to: 'docs', weight: 6, grade: 1 },
  { from: 'docs', to: 'core', weight: 5, grade: 1 },
  { from: 'infra', to: 'app', weight: 16, grade: 2 },
  { from: 'bench', to: 'core', weight: 3, grade: 0 },
  { from: 'ops', to: 'infra', weight: 2, grade: 0 },
  { from: 'ops', to: 'cli', weight: 1, grade: 0 },
  { from: 'labs', to: 'bench', weight: 1, grade: 0 },
];

function place(names: string[], relations: Relation[]) {
  const factories = towns(names);
  const { cells, anchors, roads } = placeSettlementCells(factories.map(townIdOf), relations, factories);
  const at = new Map(factories.map(f => [f.factory!, cells.get(townIdOf(f))!]));
  return { factories, cells, anchors, roads, at };
}

function movedBetween(before: ReturnType<typeof place>, after: ReturnType<typeof place>) {
  return [...before.at].filter(([name, c]) => {
    const now = after.at.get(name);
    return now && (now.gx !== c.gx || now.gy !== c.gy);
  }).map(([name]) => name);
}

test('a new repository joins at the edge without moving the towns already there', () => {
  const before = place(NAMES, RELATIONS);
  const after = place([...NAMES, 'fresh'], [...RELATIONS, { from: 'fresh', to: 'docs', weight: 7, grade: 1 }]);
  assert.deepEqual(movedBetween(before, after), []);
});

test('reference counts and passing mentions leave the map as it is', () => {
  const before = place(NAMES, RELATIONS);
  const busier = RELATIONS.map(r => ({ ...r, weight: Math.round((r.weight ?? 1) * 1.3) }));
  assert.deepEqual(movedBetween(before, place(NAMES, busier)), [], 'more references in the same road grade move nothing');
  const quieter = RELATIONS.filter(r => !(r.from === 'ops' && r.to === 'infra'));
  assert.deepEqual(movedBetween(before, place(NAMES, quieter)), [], 'a mention that settled nothing moves nothing when it goes');
  const withoutNewest = place(NAMES.slice(0, -1), RELATIONS.filter(r => r.from !== 'labs'));
  assert.deepEqual(movedBetween(withoutNewest, before), [], 'the newest repository leaving moves nothing');
});

function seeded(seed: number) {
  let s = seed;
  return () => { s = (s * 1103515245 + 12345) % 2147483648; return s / 2147483648; };
}

function sideOf(p: number[], q: number[], r: number[]) {
  return Math.sign((q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]));
}

function crosses(a: number[], b: number[], c: number[], d: number[]) {
  return sideOf(a, b, c) * sideOf(a, b, d) < 0 && sideOf(c, d, a) * sideOf(c, d, b) < 0;
}

function passDistance(p: number[], a: number[], b: number[]) {
  const dx = b[0] - a[0], dy = b[1] - a[1];
  const u = Math.max(0, Math.min(1, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / (dx * dx + dy * dy)));
  return Math.hypot(p[0] - a[0] - dx * u, p[1] - a[1] - dy * u);
}

test('highways, submodule roads included, run only between tied towns, never cross and never run over a town', () => {
  for (let seed = 1; seed <= 25; seed++) {
    const rand = seeded(seed);
    const names = Array.from({ length: 14 }, (_, i) => 'repo' + i);
    const relations: Relation[] = [];
    for (let i = 1; i < names.length; i++) {
      for (let k = 0; k < 2; k++) {
        const j = Math.floor(rand() * i);
        if (k && rand() < 0.4) continue;
        relations.push({ from: names[i], to: names[j], weight: 1, grade: Math.floor(rand() * 3), mutual: rand() < 0.2, submodule: rand() < 0.15 });
      }
    }
    const { cells, anchors, roads } = place(names, relations);
    const tied = new Set(relations.flatMap(r => [`${r.from}:${r.to}`, `${r.to}:${r.from}`]));
    for (const [a, b] of anchors) assert.ok(roads.has(pairKey(a, b)), `seed ${seed}: ${JSON.parse(a)[1]} has no highway to the town it settled beside`);
    const links = [...roads].map(pair => {
      const [a, b] = (JSON.parse(pair) as string[]);
      assert.ok(tied.has(`${JSON.parse(a)[1]}:${JSON.parse(b)[1]}`), `seed ${seed}: a highway joins ${JSON.parse(a)[1]} and ${JSON.parse(b)[1]} without a tie`);
      const ca = cells.get(a)!, cb = cells.get(b)!;
      return [[ca.gx, ca.gy], [cb.gx, cb.gy]];
    });
    for (let i = 0; i < links.length; i++) {
      for (let j = i + 1; j < links.length; j++) {
        assert.ok(!crosses(links[i][0], links[i][1], links[j][0], links[j][1]), `seed ${seed}: two highways cross`);
      }
    }
    const used = new Set([...cells.values()].map(c => `${c.gx},${c.gy}`));
    assert.equal(used.size, cells.size, `seed ${seed}: two towns share a cell`);
    for (const c of cells.values()) {
      for (const [a, b] of links) {
        const ends = [a, b].some(p => p[0] === c.gx && p[1] === c.gy);
        assert.ok(ends || passDistance([c.gx, c.gy], a, b) >= 0.45, `seed ${seed}: a highway runs over a town`);
      }
    }
  }
});

test('a town with submodules in several towns gets each road that runs clear and no other', () => {
  // Two apps that both vendor the same three libraries: not every pair can have a straight road.
  const names = ['app', 'lib-a', 'lib-b', 'lib-c', 'desk'];
  const relations: Relation[] = ['lib-a', 'lib-b', 'lib-c'].flatMap(lib => ['app', 'desk'].map(user => ({ from: user, to: lib, grade: 3, weight: 0, submodule: true })));
  const { cells, roads } = place(names, relations);
  const links = [...roads].map(pair => (JSON.parse(pair) as string[]).map(i => [cells.get(i)!.gx, cells.get(i)!.gy]));
  for (let i = 0; i < links.length; i++) {
    for (let j = i + 1; j < links.length; j++) assert.ok(!crosses(links[i][0], links[i][1], links[j][0], links[j][1]), 'two submodule roads cross');
  }
  for (const c of cells.values()) {
    for (const [a, b] of links) {
      const ends = [a, b].some(p => p[0] === c.gx && p[1] === c.gy);
      assert.ok(ends || passDistance([c.gx, c.gy], a, b) >= 0.45, 'a submodule road runs over a town');
    }
  }
  assert.ok(roads.size >= names.length - 1, 'every town still has a road');
});

function withAutos(autos: { name: string; month: number }[], relations: Relation[]) {
  const configured = towns(NAMES);
  const extra = autos.map(({ name, month }) => ({
    factory: name, repoRoot: '/' + name, kind: 'repo', auto: true,
    settlement: { firstAt: new Date(Date.UTC(2020, month, 1)).toISOString() },
  }) as Factory);
  const factories = [...configured, ...extra];
  const { cells } = placeSettlementCells(factories.map(townIdOf), [...RELATIONS, ...relations], factories);
  return { at: new Map(factories.map(f => [f.factory!, cells.get(townIdOf(f))!])), cells };
}

test('auto-discovered repositories never move a configured target, however old or tied they are', () => {
  const base = withAutos([], []).at;
  const cases = [
    withAutos([{ name: 'ancient', month: 0 }], [{ from: 'ancient', to: 'core', weight: 50, grade: 2, mutual: true }]),
    withAutos([{ name: 'loner', month: 0 }], []),
    withAutos([{ name: 'x', month: 1 }, { name: 'y', month: 2 }], [
      { from: 'x', to: 'y', weight: 20, grade: 2 }, { from: 'y', to: 'sdk', weight: 20, grade: 2 },
      { from: 'x', to: 'bench', weight: 1, grade: 0 },
    ]),
    withAutos([{ name: 'p', month: 3 }, { name: 'q', month: 4 }], [{ from: 'p', to: 'q', weight: 20, grade: 2 }]),
  ];
  for (const { at, cells } of cases) {
    for (const [name, c] of base) assert.deepEqual(at.get(name), c, `${name} moved`);
    const used = [...cells.values()].map(c => `${c.gx},${c.gy}`);
    assert.equal(new Set(used).size, used.length, 'no two towns share a cell');
  }
});

test('the same inputs in any order place every town in the same cell', () => {
  const factories = towns(NAMES);
  const ids = factories.map(townIdOf);
  const a = placeSettlementCells(ids, RELATIONS, factories).cells;
  const b = placeSettlementCells(ids.slice().reverse(), RELATIONS.slice().reverse(), factories.slice().reverse()).cells;
  for (const id of ids) assert.deepEqual(b.get(id), a.get(id));
});
