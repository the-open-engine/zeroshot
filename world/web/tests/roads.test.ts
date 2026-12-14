import assert from 'node:assert/strict';
import test from 'node:test';
import { GroundSpace } from '../src/ground-space';
import { placeDistrictPlots, reserveHighwayCorridors } from '../src/layout/compound';
import { connectDestination, createSettlementNetwork, exportedJunctions, seedPassingRoad } from '../src/street-network';
import { polylineCrossings } from '../src/street-branches';
import { buildWorld, createLayoutCache } from '../src/layout/world';
import { distPtSeg, townFootprintR } from '../src/math';
import { flattenMapPath, offsetPolyline } from '../src/road-surface';
import { compoundLocalRoads, isRoadFocused } from '../src/road-focus';
import { shareRegionalTrunks } from '../src/regional-trunks';
import { connectPointToPlot, GAP, groundRoute, polylineLength, totalTurn } from '../src/ground-route';
import type { District } from '../src/layout/types';
import type { Compound, RepoRoad } from '../src/world-types';
import { testState } from './state-fixture';

const town = (name: string, x: number, y: number) => ({ f: { factory: name }, cx: x, cy: y }) as unknown as Compound;

function highway(id: string, from: Compound, to: Compound, pts: number[][]): RepoRoad {
  return { id, fromComp: from, toComp: to, fromTownId: '0', toTownId: '1', pts, onGround: true } as unknown as RepoRoad;
}

const distTo = (pts: number[][], [x, y]: number[]) =>
  Math.min(...pts.slice(1).map((p, i) => distPtSeg(x, y, [...pts[i], ...p])));

test('two highways converging on one town share a trunk instead of running side by side', () => {
  const hub = town('hub', 0, 0), north = town('north', -20, 3), south = town('south', -20, -3);
  // Both arrive from the west and run less than a road width apart for the last eight units.
  const first = highway('north', north, hub, [[-20, 3], [-8, 0.6], [0, 0.6]]);
  const second = highway('south', south, hub, [[-20, -3], [-8, -0.4], [0, -0.4]]);
  shareRegionalTrunks([first, second]);

  assert.ok(second.joins?.to, 'the later highway joins the earlier one');
  assert.equal(second.joins!.to!.host, 'north');
  assert.deepEqual(first.carries, ['south'], 'the trunk knows whose traffic it carries');
  assert.ok(!first.joins, 'the host keeps its own route');

  const own = second.ownPts!;
  assert.ok(polylineLength(own) < 16, 'the joining road stops drawing where the trunk takes over');
  assert.ok(distTo(first.pts, own.at(-1)!) < 1e-6, 'its own surface ends on the trunk');
  assert.deepEqual(second.pts.at(-1), first.pts.at(-1), 'traffic still runs all the way to the shared town');
  assert.ok(own.every(p => p[0] < -1), 'no second road is drawn along the shared stretch');
});

test('highways that only meet at the gate keep their own approach', () => {
  const hub = town('hub', 0, 0), west = town('west', -20, 0), east = town('east', 20, 0);
  const first = highway('west', west, hub, [[-20, 0], [0, 0]]);
  const second = highway('east', east, hub, [[20, 0], [0, 0]]);
  shareRegionalTrunks([first, second]);
  assert.ok(!second.joins, 'opposite approaches never merge');
  assert.ok(!first.carries);
});

test('selecting a joining highway lights up the trunk that carries it', () => {
  const trunk = { id: 'trunk', fromTownId: '0', toTownId: '1', carries: ['branch'] } as unknown as RepoRoad;
  const other = { id: 'other', fromTownId: '2', toTownId: '3' } as unknown as RepoRoad;
  assert.ok(isRoadFocused(trunk, { roadId: 'branch', townId: '' }));
  assert.ok(!isRoadFocused(other, { roadId: 'branch', townId: '' }));
  assert.ok(!isRoadFocused(trunk, { roadId: null, townId: '' }));
});

test('quarters leave the way toward each trading town clear', () => {
  const folders = Array.from({ length: 14 }, (_, i) => ({ name: 'mod' + i, loc: 3000 + i * 900, files: 12 }));
  const maturity = 1.1;
  const bearings = [0, 2.2];
  const plots = placeDistrictPlots({ cx: 0, cy: 0, rawFolders: folders, seedName: 'hub', maturity, highways: bearings });
  const coreR = townFootprintR(maturity);
  for (const angle of bearings) {
    const ray = [Math.cos(angle) * coreR, Math.sin(angle) * coreR, Math.cos(angle) * (coreR + 16), Math.sin(angle) * (coreR + 16)];
    for (const p of plots) assert.ok(distPtSeg(p.x, p.y, ray) >= p.maxR + 0.6, `${p.fl.name} sits in a highway's way into town`);
  }
});

function tradingTowns() {
  const state = testState();
  const when = '2026-12-09T10:00:00Z';
  const folders = Array.from({ length: 12 }, (_, i) => ({ name: 'mod' + i, loc: (i + 1) * 4200, files: 24 }));
  state.factories = ['hub', 'south', 'east', 'west'].map((factory, idx) => ({
    factory, repoRoot: '/' + factory, kind: 'repo',
    folders: idx === 0 ? folders : folders.slice(0, 5),
    settlement: { totalCommits: 250, totalLoc: 190000, lastAt: when },
    pipeline: idx === 0 ? {
      pullRequests: [{ number: 1, title: 'PR 1', url: 'https://example.invalid/pr/1', branch: 'feat/roads', ci: 'passing' }],
      backlog: { total: 5, items: [{ number: 10, title: 'Task 10' }] },
    } : undefined,
  }));
  state.relations = [
    { from: 'hub', to: 'south', weight: 12, grade: 2 },
    { from: 'hub', to: 'east', weight: 8, grade: 1 },
    { from: 'hub', to: 'west', weight: 4, grade: 0 },
  ];
  return buildWorld(state, createLayoutCache(), Date.parse(when));
}

test('highways run into busy towns without hooking around houses', () => {
  const world = tradingTowns();
  for (const road of world.repoRoads.filter(r => r.onGround)) {
    assert.ok(totalTurn(road.pts) < 0.6, `${road.id} turns ${totalTurn(road.pts).toFixed(2)} rad on its way`);
  }
});

test('every quarter gets a street, not a detour around the town', () => {
  const world = tradingTowns();
  for (const c of world.compounds) {
    for (const d of c.districts) {
      const gap = Math.hypot(d.x - c.cx, d.y - c.cy);
      assert.ok(polylineLength(d.road) < Math.max(gap * 2.2, gap + 5), `${c.f.factory}/${d.name} street winds ${polylineLength(d.road).toFixed(1)} for ${gap.toFixed(1)}`);
    }
  }
});

test('work-site spurs are drawn as lanes with the town streets', () => {
  const state = testState();
  const when = '2026-12-09T10:00:00Z';
  const lanes = Array.from({ length: 3 }, (_, i) => ({
    lane: String(i), state: i < 2 ? 'running' : 'idle', diff: { folders: ['src'] },
    crew: [{ step: 'build', active: i < 2 }],
  }));
  state.factories = [{
    factory: 'hub', repoRoot: '/hub', kind: 'factory', lanes,
    folders: ['src', 'tests', 'docs'].map(name => ({ name, loc: 40000, files: 60 })),
    settlement: { totalCommits: 100, totalLoc: 120000, lastAt: when },
  }];
  const [hub] = buildWorld(state, createLayoutCache(), Date.parse(when)).compounds;
  assert.ok(hub.sites.length > 0, 'the hub has a work site');
  const layers = compoundLocalRoads(hub);
  for (const s of hub.sites) {
    for (const pts of s.renderRoads ?? s.allRoads) {
      const layer = layers.find(l => l.pts === pts);
      assert.ok(layer, 'site road is part of the street layers');
      assert.equal(layer!.grade, 0, 'a site spur is never wider than a lane');
    }
  }
});

test('yard clutter placed beside a highway corridor still leaves the road room to pass', () => {
  const ground = new GroundSpace();
  const center = { x: 0, y: 0 };
  ground.add({ ...center, r: 2.4 });
  reserveHighwayCorridors(ground, center, 2.4, [0]);
  // Crates that would rather sit right on the line, between and on the corridor's own circles.
  for (let i = 0; i < 24; i++) ground.place({ x: 3.2 + i * 0.55, y: (i % 2 ? 1 : -1) * 0.2 }, 0.33);
  assert.ok(ground.passable({ x: 3.4, y: 0 }, { x: 17.5, y: 0 }, GAP), 'a highway runs straight through the corridor');
});

function lastRun(pts: number[][], length: number) {
  const out = [pts.at(-1)!];
  for (let i = pts.length - 2, walked = 0; i >= 0 && walked < length; i--) {
    walked += Math.hypot(pts[i][0] - pts[i + 1][0], pts[i][1] - pts[i + 1][1]);
    out.push(pts[i]);
  }
  return out;
}

test('a road into a walled town lines up with the gate before it reaches it', () => {
  const space = new GroundSpace();
  const town = { x: 30, y: 30, r: 2.4, gated: true };
  const village = { x: 0, y: 0, r: 1.2 };
  space.add(town); space.add(village);
  const pts = groundRoute(space, village, town);
  const gate = pts.at(-1)!;
  const normal = Math.atan2(gate[1] - town.y, gate[0] - town.x);
  assert.ok(Math.abs(Math.sin(normal * 2)) < 1e-6, 'it enters at one of the four gates');
  for (const p of lastRun(pts, 2.4)) {
    const off = Math.abs((p[0] - town.x) * Math.sin(normal) - (p[1] - town.y) * Math.cos(normal));
    assert.ok(off < 1e-6, 'the last stretch runs straight through the gateway, not round a corner in it');
  }
  const out = groundRoute(space, town, village);
  const first = out[0], aligned = lastRun(out.slice().reverse(), 2.4);
  const leave = Math.atan2(first[1] - town.y, first[0] - town.x);
  for (const p of aligned) {
    const off = Math.abs((p[0] - town.x) * Math.sin(leave) - (p[1] - town.y) * Math.cos(leave));
    assert.ok(off < 1e-6, 'a road out of a walled town leaves straight through its gate too');
  }
});

test('junction pads take the paving their streets end up with', () => {
  const ground = new GroundSpace();
  const hall = { x: 0, y: 0, r: 2 };
  const near = { x: 9, y: 0.5, r: 0.8 }, mid = { x: 16, y: 2.5, r: 0.8 }, far = { x: 23, y: 5, r: 0.8 };
  for (const p of [hall, near, mid, far]) ground.add(p);
  const net = createSettlementNetwork(ground, hall, 40);
  const opts = (roadGrade: number) => ({
    district: { roadGrade } as District,
    routeDirect: (a: typeof hall, b: typeof hall) => groundRoute(ground, a, b),
    routeFromPoint: (p: { x: number; y: number }, b: typeof hall) => connectPointToPlot(ground, p, b),
  });
  connectDestination(net, near, opts(0));
  assert.ok(connectDestination(net, mid, opts(0)).branched, 'a lane branches off the first street');
  // A busy quarter further out paves every street on its way to the hall, after the first junction was laid.
  assert.ok(connectDestination(net, far, opts(2)).branched);
  const [first] = exportedJunctions(net);
  assert.equal(first.grade, 2, 'the pad is paved like the streets it joins');
  assert.equal(first.hostW, 0.28);
  assert.equal(first.branchW, 0.28, 'the pad is as wide as the promoted side street');
});

function outpostTown() {
  const state = testState();
  const when = '2026-12-09T10:00:00Z';
  state.factories = [{
    factory: 'hub', repoRoot: '/hub', kind: 'repo',
    folders: Array.from({ length: 8 }, (_, i) => ({ name: 'mod' + i, loc: (i + 1) * 5000, files: 30 })),
    settlement: { totalCommits: 300, totalLoc: 180000, lastAt: when },
    operations: { workflows: ['deploy', 'nightly', 'release'].map(name => ({ name, state: 'running', jobs: [] })) },
  }];
  state.expeditions = ['a', 'b', 'c'].map(run => ({ run, title: 'run ' + run, attachedTo: 'hub', state: 'running' }));
  return buildWorld(state, createLayoutCache(), Date.parse(when)).compounds[0];
}

test('every workflow house and expedition camp has a track to town', () => {
  const hub = outpostTown();
  assert.ok(hub.stations.length > 0 && hub.exps.length > 0, 'the town has workflow houses and camps');
  assert.equal(hub.outpostRoads?.length, hub.stations.length + hub.exps.length);
  for (const pts of hub.outpostRoads!) assert.ok(polylineLength(pts) > 0.5, 'each track leads somewhere');
});

function strictlyCross(a: number[], b: number[], c: number[], d: number[]) {
  const side = (p: number[], q: number[], r: number[]) => (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
  const touches = (p: number[], q: number[], r: number[]) => distPtSeg(p[0], p[1], [q[0], q[1], r[0], r[1]]) < 0.06;
  if (touches(a, c, d) || touches(b, c, d) || touches(c, a, b) || touches(d, a, b)) return false;
  return side(a, b, c) * side(a, b, d) < 0 && side(c, d, a) * side(c, d, b) < 0;
}

test('town streets meet at junctions instead of crossing each other', () => {
  for (const town of [...tradingTowns().compounds, outpostTown()]) {
    const streets = compoundLocalRoads(town).map(l => l.pts);
    for (let i = 0; i < streets.length; i++) {
      for (let j = i + 1; j < streets.length; j++) {
        for (let p = 1; p < streets[i].length; p++) {
          for (let q = 1; q < streets[j].length; q++) {
            assert.ok(!strictlyCross(streets[i][p - 1], streets[i][p], streets[j][q - 1], streets[j][q]), `${town.f.factory}: two streets cross`);
          }
        }
      }
    }
  }
});

test('a street to a quarter just outside a gate turns to it instead of running past and doubling back', () => {
  const space = new GroundSpace();
  const town = { x: 0, y: 0, r: 2.4, gated: true };
  const quarter = { x: -5.1, y: -2.3, r: 0.7 };
  space.add(town); space.add(quarter);
  const pts = groundRoute(space, town, quarter);
  assert.ok(pts.length >= 2);
  const reach = Math.max(...pts.map(p => -p[0]));
  assert.ok(reach <= -quarter.x + quarter.r, `the street runs out to x=${(-reach).toFixed(2)}, past the quarter`);
  const straight = Math.hypot(pts.at(-1)![0] - pts[0][0], pts.at(-1)![1] - pts[0][1]);
  assert.ok(polylineLength(pts) < straight * 1.5, `the street winds ${polylineLength(pts).toFixed(1)} for ${straight.toFixed(1)}`);
});

test('a street that would cross another starts from it instead', () => {
  const ground = new GroundSpace();
  const hall = { x: 0, y: 0, r: 2 };
  const east = { x: 12, y: 0, r: 0.8 }, north = { x: 7, y: -6, r: 0.8 };
  for (const p of [hall, east, north]) ground.add(p);
  const net = createSettlementNetwork(ground, hall, 40);
  const first = connectDestination(net, east, {
    routeDirect: (a, b) => groundRoute(ground, a, b), routeFromPoint: (p, b) => connectPointToPlot(ground, p, b),
  });
  // Houses between the two leave no straight lane, and the only route on offer swings round and across the first street.
  for (const x of [4, 7, 10]) ground.add({ x, y: -2.8, r: 1.6 });
  const second = connectDestination(net, north, { routeDirect: () => [[0, 2.2], [6, 2.2], [7, -5.2]], routeFromPoint: () => [] });
  assert.ok(second.branched, 'it leaves from the street it would have crossed');
  for (let p = 1; p < second.pts.length; p++) {
    for (let q = 1; q < first.pts.length; q++) {
      assert.ok(!strictlyCross(second.pts[p - 1], second.pts[p], first.pts[q - 1], first.pts[q]), 'the streets cross');
    }
  }
});

test('two checkouts of one repository each keep their own road, and only the settling one is a highway', () => {
  const state = testState();
  const when = '2026-12-10T10:00:00Z';
  const repo = (factory: string, repoId: string, i: number) => ({
    factory, repoId, repoRoot: '/' + factory, kind: 'repo',
    folders: [{ name: 'src', loc: 9000, files: 20 }],
    settlement: { totalCommits: 80, totalLoc: 30000, lastAt: when, firstAt: new Date(Date.UTC(2025, i, 1)).toISOString() },
  });
  state.factories = [repo('cloud', 'github.com/o/cloud', 0), repo('cloud-trial', 'github.com/o/cloud', 1), repo('site', 'github.com/o/site', 2)];
  state.relations = [
    { from: 'cloud-trial', to: 'cloud', fromRepoId: 'github.com/o/cloud', toRepoId: 'github.com/o/cloud', weight: 20, grade: 2 },
    { from: 'site', to: 'cloud', fromRepoId: 'github.com/o/site', toRepoId: 'github.com/o/cloud', weight: 6, grade: 1 },
    { from: 'site', to: 'cloud-trial', fromRepoId: 'github.com/o/site', toRepoId: 'github.com/o/cloud', weight: 1, grade: 0 },
  ];
  const world = buildWorld(state, createLayoutCache(), Date.parse(when));
  const ids = world.repoRoads.map(r => r.id);
  assert.equal(new Set(ids).size, ids.length, 'each road has its own id');
  const fromSite = world.repoRoads.filter(r => r.fromComp.f.factory === 'site' && r.onGround);
  assert.deepEqual(fromSite.map(r => r.toComp.f.factory), ['cloud'], 'only the road to the town it settled beside is on the ground');
});

test('a street that has to cross a passing highway meets it at a crossroads and still runs from the hall', () => {
  const ground = new GroundSpace();
  const hall = { x: 0, y: 0, r: 2 }, quarter = { x: 12, y: 0, r: 0.8 };
  for (const p of [hall, quarter]) ground.add(p);
  const net = createSettlementNetwork(ground, hall, 40);
  seedPassingRoad(net, [[6, -30], [6, 30]], 1);
  const res = connectDestination(net, quarter, {
    routeDirect: (a, b) => groundRoute(ground, a, b), routeFromPoint: (p, b) => connectPointToPlot(ground, p, b),
  });
  assert.ok(!res.branched && res.pts[0][0] < 6, 'the street is not cut off from the hall at the highway');
  const pads = exportedJunctions(net);
  assert.equal(pads.length, 2, 'one pad on each side of the highway');
  for (const j of pads) assert.ok(Math.abs(j.x - 6) < 1e-6 && j.hostW === 0.52, 'the pads sit on the highway');
  assert.ok(pads[0].bx * pads[1].bx < 0, 'the street leaves the crossroads both ways');
});

test('a crossing through a corner of the road counts once, and a street ending on the road does not cross it', () => {
  assert.deepEqual(polylineCrossings([[0, 0], [10, 0]], [[5, -5], [5, 0], [6, 5]]).map(c => c.pt), [[5, 0]]);
  assert.equal(polylineCrossings([[0, 0], [5, 0]], [[5, -5], [5, 5]]).length, 0);
});

test('a street meets the stretch another street runs from the hall door at a junction, not across it', () => {
  const ground = new GroundSpace();
  const hall = { x: 0, y: 0, r: 2 };
  const east = { x: 12, y: 0, r: 0.8 }, south = { x: 2, y: -6, r: 0.8 };
  for (const p of [hall, east, south]) ground.add(p);
  // The router starts streets clear of the hall, and the door stretch to them is drawn in afterwards.
  const net = createSettlementNetwork(ground, hall, 40, pt => [pt[0] / Math.hypot(pt[0], pt[1]), pt[1] / Math.hypot(pt[0], pt[1])]);
  connectDestination(net, east, { routeDirect: () => [[3, 0], [11.2, 0]], routeFromPoint: () => [] });
  for (const x of [4, 7, 10]) ground.add({ x, y: -2.8, r: 1.6 });
  const second = connectDestination(net, south, { routeDirect: () => [[2, 2.6], [2, -5.2]], routeFromPoint: () => [] });
  assert.ok(second.branched, 'it leaves from the door stretch it would have crossed');
  assert.ok(Math.hypot(second.pts[0][0] - 2, second.pts[0][1]) < 1e-6, 'at the point where it met it');
});

test('regional roads extend cleanly into settlement gates and flatten smoothly', () => {
  const world = tradingTowns();
  const [road] = world.repoRoads.filter(r => r.onGround);
  assert.ok(road.renderPts && road.renderPts.length > road.pts.length, 'regional road extends seamlessly into settlement gates');
  const firstGap = Math.hypot(road.renderPts[0][0] - road.fromComp.cx, road.renderPts[0][1] - road.fromComp.cy);
  const rawGap = Math.hypot(road.pts[0][0] - road.fromComp.cx, road.pts[0][1] - road.fromComp.cy);
  assert.ok(firstGap < rawGap, 'renderPts reaches closer to the town plaza than the collision centerline');

  const bent = flattenMapPath([[0, 0], [4, 0], [4, 4]]);
  const edge = offsetPolyline(bent, 0.48);
  assert.equal(edge.length, bent.length);
  assert.ok(edge.every(([x, y]) => Number.isFinite(x) && Number.isFinite(y)));
});

test('multi-district towns branch off trunks via junctions without crossings or doorstep hairpins', () => {
  const world = tradingTowns();
  const hub = world.compounds.find(c => c.f.factory === 'hub')!;
  assert.equal(hub.districts.length, 12);
  assert.ok(hub.districts.every(d => (d.renderRoad ?? d.road).length >= 2), 'every district has a road');
  assert.ok((hub.junctions?.length || 0) >= 4, 'outer districts connect via trunk junctions instead of starburst spokes');

  const hallGateR = 2.4;
  const hallSpokes = [
    ...hub.districts.map(d => d.renderRoad ?? d.road),
    ...(hub.pipelineRoads || []),
    ...world.repoRoads.filter(r => r.onGround && (r.fromComp === hub || r.toComp === hub)).map(r => r.renderPts ?? r.pts),
  ].filter(pts => pts.length >= 2 && (
    Math.hypot(pts[0][0] - hub.cx, pts[0][1] - hub.cy) <= hallGateR
    || Math.hypot(pts.at(-1)![0] - hub.cx, pts.at(-1)![1] - hub.cy) <= hallGateR
  ));
  assert.ok(hallSpokes.length <= 8, `expected <= 8 avenues leaving hub plaza, got ${hallSpokes.length}`);

  // No strict crossings between local roads and regional roads around the hub.
  const allRoads = [
    ...hub.districts.map(d => d.renderRoad ?? d.road),
    ...(hub.pipelineRoads || []),
    ...world.repoRoads.filter(r => r.onGround && (r.fromComp === hub || r.toComp === hub)).map(r => r.renderPts ?? r.pts),
  ];
  const orient = (a: number[], b: number[], c: number[]) => (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
  const touches = (p: number[], a: number[], b: number[]) => distPtSeg(p[0], p[1], [a[0], a[1], b[0], b[1]]) < 0.08;
  let crossings = 0;
  for (let i = 0; i < allRoads.length; i++) {
    for (let j = i + 1; j < allRoads.length; j++) {
      for (let p = 1; p < allRoads[i].length; p++) {
        for (let q = 1; q < allRoads[j].length; q++) {
          const a = allRoads[i][p - 1], b = allRoads[i][p], c = allRoads[j][q - 1], d = allRoads[j][q];
          if (touches(a, c, d) || touches(b, c, d) || touches(c, a, b) || touches(d, a, b)) continue;
          if (orient(a, b, c) * orient(a, b, d) < -1e-6 && orient(c, d, a) * orient(c, d, b) < -1e-6) crossings++;
        }
      }
    }
  }
  assert.equal(crossings, 0, 'hub road network should have zero crossings');

  // Pipeline courier routes still traverse all the way from hub gate to landmark frontage.
  const prRoute = hub.pipelineRoutes?.find(r => r.kind === 'pr');
  assert.ok(prRoute && prRoute.pts.length >= 2);
  assert.ok(Math.hypot(prRoute.pts[0][0] - hub.cx, prRoute.pts[0][1] - hub.cy) <= hallGateR, 'PR courier starts at town plaza');

  // Rendered district streets tuck flush inside rectangular building walls (no floating stubs).
  for (const d of hub.districts) {
    const end = (d.renderRoad ?? d.road).at(-1)!;
    const touchesWall = d.subs.some(b => Math.abs(end[0] - b.x) <= b.rx + 0.02 && Math.abs(end[1] - b.y) <= b.ry + 0.02);
    assert.ok(touchesWall, `${d.name} renderRoad should dock flush against its building wall`);
  }
});
