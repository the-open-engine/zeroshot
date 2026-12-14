import assert from 'node:assert/strict';
import test from 'node:test';
import type { Bounds, CameraPose } from '../src/camera';
import { CLOSE_HOLD_S, CLOSE_SCALE, CLOSE_SCENE_MAX_S, SHOTS_PER_S, directCamera, leadRepositories, placeAt, poseAt, scenes, steady, takeTurns, type Framing, type Stage } from '../src/director';

const viewport = { w: 1920, h: 1080 };
const town = (x: number, y: number, r = 10): Bounds => ({ x1: x - r, y1: y - r, x2: x + r, y2: y + r });
const stageOf = (towns: Record<string, Bounds>): Stage => {
  const repositories = new Map(Object.entries(towns).map(([townId, b]) => [townId, b]));
  const boxes = [...repositories.values()];
  return { repositories, all: { x1: Math.min(...boxes.map(b => b.x1)), y1: Math.min(...boxes.map(b => b.y1)), x2: Math.max(...boxes.map(b => b.x2)), y2: Math.max(...boxes.map(b => b.y2)) } };
};
const holds = (shot: Framing, b: Bounds) => shot.box.x1 <= b.x1 + 1e-6 && shot.box.y1 <= b.y1 + 1e-6 && shot.box.x2 >= b.x2 - 1e-6 && shot.box.y2 >= b.y2 - 1e-6;
const repeat = <T>(value: T, n: number) => Array.from({ length: n }, () => value);

test('a shot follows the fewest repositories doing half the work, and nothing when nothing happened', () => {
  const curves = new Map([['0', Float64Array.from([9, 9, 0, 0])], ['1', Float64Array.from(['1', '1', '0', '0'])], ['2', Float64Array.from([4, 0, 0, 5])]]);
  assert.deepEqual(leadRepositories(curves, 0, 1), ['0']);
  assert.deepEqual(leadRepositories(curves, 3, 3), ['2']);
  assert.deepEqual(leadRepositories(curves, 2, 2), []);
  assert.deepEqual(leadRepositories(new Map([['0', Float64Array.from([5])], ['1', Float64Array.from([5])], ['2', Float64Array.from([5])]]), 0, 0), ['0', '1']);
});

test('the camera glides between neighbours with both in the picture, and never loses its subject', () => {
  const a = town(0, 0), b = town(25, 0);
  const stage = stageOf({ 0: a, 1: b });
  const subjects = [...repeat(['0'], 16), ...repeat(['1'], 16)];
  const { path, cuts, named } = directCamera(repeat(stage, 32), subjects, viewport);
  assert.equal(cuts.size, 0, 'neighbours are close enough to glide');
  assert.deepEqual([named[5], named[13], named[18], named[25]], [['0'], ['0', '1'], ['0', '1'], ['1']], 'a shot is about the next subject from the moment the camera sets off');
  assert.ok(path.slice(0, 16).every(shot => holds(shot, a)), 'the first subject stays whole until the camera has left it');
  assert.ok(path.slice(16).every(shot => holds(shot, b)), 'the second subject is whole from the moment it leads');
  assert.ok(path[15].box.x2 >= 25 && path[16].box.x1 <= 0, 'through the move the picture reaches the heart of the other subject');
  const scales = path.map((_, k) => poseAt(path, cuts, viewport, k / 31).scale);
  assert.ok(Math.max(...scales.slice(1).map((s, k) => Math.abs(Math.log(s / scales[k])))) < 0.25, 'the zoom never jumps');
});

test('the camera cuts between distant subjects instead of crossing empty map', () => {
  const a = town(0, 0), b = town(200, 150);
  const stage = stageOf({ 0: a, 1: b });
  const subjects = [...repeat(['0'], 16), ...repeat(['1'], 16)];
  const { path, cuts, named } = directCamera(repeat(stage, 32), subjects, viewport);
  assert.deepEqual([...cuts], [16]);
  assert.deepEqual([named[15], named[16]], [['0'], ['1']], 'across a cut a shot is only about its own subject');
  assert.ok(path.slice(0, 16).every(shot => holds(shot, a) && !holds(shot, b)));
  assert.ok(path.slice(16).every(shot => holds(shot, b) && !holds(shot, a)));
  const before = poseAt(path, cuts, viewport, 15.4 / 31);
  const after = poseAt(path, cuts, viewport, 15.6 / 31);
  const same = (a: CameraPose, b: CameraPose) => Math.abs(a.x - b.x) + Math.abs(a.y - b.y) + Math.abs(a.scale - b.scale) < 1e-9;
  assert.ok(same(before, poseAt(path, cuts, viewport, 15 / 31)), 'no frame blends across the cut');
  assert.ok(same(after, poseAt(path, cuts, viewport, 16 / 31)));
});

test('a subject that is not founded yet is not framed, and no subject means everything', () => {
  const a = town(0, 0), b = town(30, 0), c = town(0, 30);
  const early = stageOf({ 0: a });
  const late = stageOf({ 0: a, 1: b, 2: c });
  const plan = directCamera([...repeat(early, 8), ...repeat(late, 24)], [...repeat(['1'], 20), ...repeat(null, 12)], viewport);
  assert.ok(plan.path.slice(0, 4).every(shot => holds(shot, a) && !holds(shot, b)), 'before it exists, the camera stays on what does');
  assert.ok(holds(plan.path.at(-1)!, a) && holds(plan.path.at(-1)!, b) && holds(plan.path.at(-1)!, c), 'the closing shot shows everything');
  assert.deepEqual(scenes(repeat(late, 3), [['0'], ['0'], ['0']]), [[0, 2]]);
});

test('a framing is held long enough to be worth a move, and a flicker of work elsewhere does not move the camera', () => {
  assert.deepEqual(steady([['0'], ['0'], ['0'], ['1'], ['0'], ['0'], ['0']], 3), Array.from({ length: 7 }, () => ['0']), 'a one-shot blip stays on the subject');
  const long = steady([...repeat(['0'], 5), ...repeat(['1'], 2), ...repeat(['1', '2'], 6)], 4);
  assert.deepEqual(long, [...repeat(['0'], 5), ...repeat(['1', '2'], 8)], 'a short run joins the neighbour it shares most with');
  assert.equal(new Set(steady([['0'], ['1']], 5).map(String)).size, 1, 'a clip too short for two subjects has one framing');
  assert.deepEqual(steady([null, null, ['0'], null], 2), [null, null, null, null], 'quiet moments show everything');
  const flicker = Array.from({ length: 48 }, (_, k) => (k % 5 === 4 ? ['1'] : ['0']));
  const { named } = directCamera(repeat(stageOf({ 0: town(0, 0), 1: town(25, 0) }), 48), flicker, viewport);
  assert.ok(named.every(ids => ids.join() === '0'), 'the camera stays on the town doing the work');
});

test('the camera eases into and out of a move, with no jolt between planned shots', () => {
  const stage = stageOf({ 0: town(0, 0), 1: town(25, 0) });
  const { path, cuts } = directCamera(repeat(stage, 40), [...repeat(['0'], 20), ...repeat(['1'], 20)], viewport);
  const frames = 40 * 15;
  const xs = Array.from({ length: frames + 1 }, (_, i) => poseAt(path, cuts, viewport, i / frames));
  const speed = xs.slice(1).map((p, i) => Math.hypot(p.x - xs[i].x, p.y - xs[i].y) + Math.abs(Math.log(p.scale / xs[i].scale)) * 1000);
  const peak = Math.max(...speed);
  assert.ok(peak > 0, 'the camera moves');
  const jolt = Math.max(...speed.slice(1).map((v, i) => Math.abs(v - speed[i])));
  assert.ok(jolt < peak * 0.08, `speed jumps by ${(jolt / peak * 100).toFixed(0)}% of its peak in one frame`);
  assert.ok(speed[0] < peak * 0.01 && speed.at(-1)! < peak * 0.01, 'it sets off from rest and comes to rest');
});

test('a short opening or closing shot of everything is kept, so the clip starts and ends on the whole map', () => {
  const held = steady([...repeat(['0'], 6), null, null], 4);
  assert.deepEqual(held.slice(-2), [null, null]);
  assert.deepEqual(held.slice(0, 6), repeat(['0'], 6));
  assert.deepEqual(steady([null, ...repeat(['0'], 6)], 4), [null, ...repeat(['0'], 6)], 'the opening stands');
  assert.deepEqual(steady([...repeat(['0'], 6), null, ...repeat(['0'], 6)], 4), repeat(['0'], 13), 'a glimpse of everything in the middle is folded away');
});

const runLengths = (subjects: (string[] | null)[]) => subjects.reduce<[string | null, number][]>((runs, ids) => {
  const townId = ids?.[0] ?? null;
  if (runs.at(-1)?.[0] === townId) runs.at(-1)![1]++; else runs.push([townId, 1]);
  return runs;
}, []);

test('a close clip gives every town doing real work a turn, holds each turn, and keeps none too long', () => {
  const shots = 40 * SHOTS_PER_S;
  const curves = new Map([['0', Float64Array.from({ length: shots }, () => 10)], ['1', Float64Array.from({ length: shots }, () => 3)], ['2', Float64Array.from({ length: shots }, () => 9)]]);
  const windows = Array.from({ length: shots }, (_, k) => [k, k] as [number, number]);
  const turns = takeTurns(curves, windows, (_, townId) => townId !== '2');
  const runs = runLengths(turns);
  assert.ok(turns.every(ids => ids?.[0] !== '2'), 'a town with nothing on the map to watch never gets a turn, however busy its runs');
  assert.ok(runs.some(([townId]) => townId === '1'), 'a quieter town with real work gets a turn');
  assert.ok(runs.slice(0, -1).every(([, n]) => n >= CLOSE_HOLD_S * SHOTS_PER_S), 'every turn is long enough to see');
  assert.ok(runs.every(([, n]) => n <= CLOSE_SCENE_MAX_S * SHOTS_PER_S), 'no town keeps the camera while another waits');
  assert.deepEqual(takeTurns(new Map([['0', new Float64Array(8)]]), windows.slice(0, 8), () => true), repeat(null, 8), 'no work, no town');
});

test('a close clip opens on everything, glides into the first town, holds still on its work, and cuts between towns', () => {
  const a = town(0, 0, 30), b = town(400, 300, 30);
  const stage: Stage = { ...stageOf({ 0: a, 1: b }), work: new Map([['0', town(-10, 5, 6)], ['1', town(410, 290, 6)]]) };
  const opening = 10;
  const wanted = [...repeat(null, opening), ...repeat(['0'], 30), ...repeat(['1'], 30)];
  const { path, cuts, named } = directCamera(repeat(stage, wanted.length), wanted, viewport, false, true);
  assert.ok(path.slice(0, opening).every(shot => holds(shot, stage.all)), 'the opening shows everything');
  assert.ok(!cuts.has(opening), 'into the first town is a glide');
  assert.ok(cuts.has(opening + 30), 'between distant towns is a cut');
  const inA = path.slice(opening, opening + 30);
  assert.ok(inA.every(shot => shot === inA[0]), 'one framing for the whole turn: the camera holds still');
  assert.ok(holds(inA[0], stage.work!.get('0')!) && !holds(inA[0], a), 'the picture is on where the work is, not the whole town');
  const pose = poseAt(path, cuts, viewport, (opening + 20) / (wanted.length - 1));
  assert.ok(pose.scale >= CLOSE_SCALE.min - 1e-9 && pose.scale <= CLOSE_SCALE.max + 1e-9, 'close enough to see agents work');
  const scales = path.map((_, k) => poseAt(path, cuts, viewport, k / (wanted.length - 1)).scale).slice(0, opening + 30);
  assert.ok(Math.max(...scales.slice(1).map((v, k) => Math.abs(Math.log(v / scales[k])))) < 0.6, 'the glide in never jumps');
  assert.deepEqual([named[opening + 5], named[opening + 35]], [['0'], ['1']]);
});

test('a close shot names its town only once the camera has arrived, and never on everything', () => {
  const a = town(0, 0, 30), b = town(400, 300, 30);
  const stage: Stage = { ...stageOf({ 0: a, 1: b }), work: new Map([['0', town(0, 0, 6)], ['1', town(400, 300, 6)]]) };
  const wanted = [...repeat(null, 10), ...repeat(['0'], 30), ...repeat(['1'], 30)];
  const { path, cuts, named } = directCamera(repeat(stage, wanted.length), wanted, viewport, false, true);
  assert.equal(placeAt(path, cuts, named, 4), null);
  assert.equal(placeAt(path, cuts, named, 10)?.shown, 0, 'still gliding in');
  assert.deepEqual(placeAt(path, cuts, named, 25), { townId: '0', shown: 1 });
  assert.ok(placeAt(path, cuts, named, 39.4)!.shown < 1, 'fading as the turn ends');
  assert.ok(placeAt(path, cuts, named, 41)!.shown > 0 && placeAt(path, cuts, named, 41)!.townId === '1', 'a cut arrives at once');
});

test('reduced motion holds and cuts between subjects without intermediate camera sweeps', () => {
  const a = { x1: 0, y1: 0, x2: 10, y2: 10 }, b = { x1: 100, y1: 0, x2: 110, y2: 10 };
  const stage = { all: { x1: 0, y1: 0, x2: 110, y2: 10 }, repositories: new Map([['0', a], ['1', b]]) };
  const vp = { w: 1000, h: 700 };
  // Each subject leads for longer than a framing is held.
  const plan = directCamera(Array.from({ length: 32 }, () => stage), [...Array.from({ length: 16 }, () => ['0']), ...Array.from({ length: 16 }, () => ['1'])], vp, true);
  const before = poseAt(plan.path, plan.cuts, vp, 0);
  const after = poseAt(plan.path, plan.cuts, vp, 1);
  for (const u of [.1, .2, .3, .4]) assert.deepEqual(poseAt(plan.path, plan.cuts, vp, u), before);
  for (const u of [.6, .7, .8, .9]) assert.deepEqual(poseAt(plan.path, plan.cuts, vp, u), after);
  assert.notDeepEqual(before, after);
});
