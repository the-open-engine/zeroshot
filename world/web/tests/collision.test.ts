import assert from 'node:assert/strict';
import test from 'node:test';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { townPlot } from '../src/layout/streets';
import { distPtSeg } from '../src/math';
import { wallGap } from '../src/agent-workplaces';
import type { Circle } from '../src/layout/types';
import { testState } from './state-fixture';

function busyWorld() {
  const state = testState();
  const when = '2026-12-08T10:00:00Z';
  const folders = ['src', 'tests', 'docs', 'tools', 'shared'].map(name => ({ name, loc: 200000, files: 340 }));
  const lanes = Array.from({ length: 5 }, (_, i) => ({
    lane: String(i), state: i < 2 ? 'running' : 'idle', diff: { folders: ['src', 'tests'] },
    crew: Array.from({length: 4}, (_, j) => ({ step: 'step-' + j, active: i < 2 && j === 0 })),
  }));
  const waiting = Array.from({length: 8}, (_, i) => ({ number: i, title: 'Queued ' + i }));
  state.factories = ['mill', 'depot'].map(factory => ({
    factory, repoRoot: '/' + factory, kind: 'factory', lanes, folders, waiting,
    settlement: { totalCommits: 100, totalLoc: 1000000, lastAt: when },
  }));
  state.relations = [{ from: 'mill', to: 'depot' }];
  state.externalAgents = Array.from({ length: 20 }, (_, i) => ({
    id: 'a' + i, title: 'Worker ' + i, attachedTo: 'mill', folder: 'src', state: 'working', harness: 'codex',
  }));
  return buildWorld(state, createLayoutCache(), Date.parse(when));
}

function separated(plots: Circle[]) {
  plots.forEach((a, i) => {
    for (const b of plots.slice(i + 1)) assert.ok(Math.hypot(a.x - b.x, a.y - b.y) >= a.r + b.r - 1e-7,
      'overlap ' + JSON.stringify([a, b].map(({x,y,r}) => ({x,y,r}))));
  });
}

test('a small village keeps its workshops close to the hall and accessible by road', () => {
  const state = testState();
  const folders = [{ name: 'ops', loc: 109 }, { name: 'crates', loc: 24850 }, { name: 'web', loc: 28799 }];
  state.factories = [{
    factory: 'zeroshot-world', kind: 'repo', folders,
    settlement: { totalCommits: 50, totalLoc: 53758 },
  }];
  const [village] = buildWorld(state).compounds;
  assert.equal(village.districts.length, folders.length);
  for (const plot of village.districts) {
    const distance = Math.hypot(plot.x - village.cx, plot.y - village.cy);
    assert.ok(distance < 5, plot.name + ' sprawls beyond the village');
    assert.ok(plot.road.length >= 2, plot.name + ' has no road to the hall');
    const walk = plot.road.slice(1).reduce((length, p, i) => length + Math.hypot(p[0] - plot.road[i][0], p[1] - plot.road[i][1]), 0);
    assert.ok(walk < distance, plot.name + ' takes a detour around the courtyard');
  }
});

test('busy settlements leave room for workers, buildings, queues, and their deliveries', () => {
  const w = busyWorld();
  const streets = w.repoRoads.filter(r => r.onGround).map(r => r.pts);
  assert.equal(streets.length, 1);
  assert.equal(w.compounds.find(c => c.f.factory === 'mill')!.extWorking.length, 20);
  const approaches = new Set<number[][]>();
  const plots: Circle[] = [];
  const agents: Circle[] = [];
  const buildings: { x: number; y: number; rx: number; ry: number }[] = [];
  for (const c of w.compounds) {
    plots.push(townPlot(c.cx, c.cy, c.maturity), ...c.carts.map(p => ({...p, r: 0.40})), { ...c.barn!, r: 0.8 });
    agents.push(...c.extWorking.map(p => ({...p, r: 0.4})));
    plots.push(...c.sites.map(p => ({...p, r: 1.4})));
    plots.push(...c.secondaryScaffolds.map(p => ({...p, r: 0.5})));
    for (const d of c.districts) {
      buildings.push(...d.subs);
      streets.push(d.road);
      approaches.add(d.road);
    }
    for (const camp of [c.camp, ...c.sites.map(s => s.camp)]) {
      plots.push(...camp!.seats.filter(s => !s.m.active).map(s => ({...s, r: 0.24})));
      streets.push(camp!.road);
    }
    for (const s of c.sites) {
      assert.equal(s.allRoads.length, 2);
      streets.push(...s.allRoads);
    }
  }
  separated([...plots, ...buildings.map(b => ({ ...b, r: Math.hypot(b.rx, b.ry) }))]);
  separated([...plots, ...agents]);
  // An agent stands at a building's wall: clear of the box it is drawn as, not of a circle round its corners.
  for (const a of agents) for (const b of buildings) assert.ok(wallGap(a, b) >= a.r - 1e-7, 'agent inside a building ' + JSON.stringify([a, b]));
  for (const path of streets) {
    assert.ok(path.length >= 2, 'each destination is reachable');
    for (let i = 1; i < path.length; i++) {
      const segment = [...path[i - 1], ...path[i]];
      const clearance = approaches.has(path) && i === path.length - 1 ? 0.10 : 0.4;
      const ground = [...plots, ...agents, ...buildings.map(b => ({ ...b, r: Math.hypot(b.rx, b.ry) }))];
      for (const p of ground) assert.ok(distPtSeg(p.x, p.y, segment) >= p.r + clearance, 'street crosses occupied ground');
    }
  }
});
