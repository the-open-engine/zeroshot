import assert from 'node:assert/strict';
import test from 'node:test';
import { createStore, createPrefStore } from '../src/store';
import { buildWorld } from '../src/layout/world';
import { createReplayControls } from '../src/replay-controls';
import { planClip } from '../src/replay-plan';
import { createZenMode } from '../src/zen-mode';
import { townIdOf } from '../src/repository-bindings';
import { CLOSE_SCALE } from '../src/director';
import type { Lot, Ward } from '../src/village-types';

function replay() {
  const saved = new Map<string, string>();
  const prefs = createPrefStore({ getItem: key => saved.get(key) ?? null, setItem: (key, val) => { saved.set(key, val); } });
  const state = createStore(prefs, { recording: true, chat: false, localActions: false });
  state.cam.w = 1200; state.cam.h = 800;
  state.factories = [0, 1].map(i => ({ factory: `repo-${i}`, kind: 'repo', folders: [{ name: 'src', loc: 3000, files: 20 }],
    settlement: { totalLoc: 3000, timeline: [
      { at: `2026-01-0${i + 1}`, total: 1, totalLoc: 1000 }, { at: '2026-01-10', total: 100, totalLoc: 3000 },
    ] } }));
  state.lastAt = '2026-01-11'; state.tlLive = false; state.tlFrac = .3;
  let builds = 0;
  const stage = { state, actions: { rebuildWorld() { builds++; state.world = buildWorld(state, state.layoutCache); } } };
  stage.actions.rebuildWorld();
  return { state, prefs, stage, builds: () => builds, controls: createReplayControls(stage, prefs, () => {}) };
}
const pose = (state: ReturnType<typeof replay>['state']) => [state.cam.x, state.cam.y, state.cam.scale];

test('interactive camera plans without laying out worlds, follows new towns, then yields without changing saved camera consent', () => {
  const { state, controls, prefs, builds, stage } = replay();
  state.tlLive = true;
  controls.yieldCamera();
  assert.equal(state.followAction, true, 'navigation outside replay does not alter the preference');
  assert.equal(state.followSuspended, false, 'navigation in live mode does not suspend follow');
  state.tlLive = false;
  state.tlPlaying = true;
  const laid = builds();
  controls.frame();
  // A survey of full rebuilds on Play froze the first click for ~600 ms on large maps.
  assert.equal(builds(), laid, 'Play plans the camera without laying out a world');
  assert.equal(state.tlFrac, .3, 'planning leaves the visible moment alone');
  assert.ok(state.world?.epochMs && state.world.epochMs < Date.parse('2026-01-11'));
  assert.ok(state.shot?.subjects.size, 'follow directs the camera at work');
  // Every live refresh replaced the factories and re-ran that survey.
  for (let i = 0; i < 3; i++) { state.factories = [...state.factories]; state.tlFrac += .1; controls.frame(); }
  assert.equal(builds(), laid, 'live refreshes replan without laying out a world');
  const late = { factory: 'late', kind: 'repo', folders: [{ name: 'src', loc: 3000, files: 20 }], settlement: { totalLoc: 3000, timeline: [
    { at: '2026-01-08', total: 1, totalLoc: 1000 }, { at: '2026-01-10', total: 900, totalLoc: 3000 }] } };
  state.factories = [...state.factories, late];
  state.tlFrac = .25; controls.frame();
  assert.ok(!state.shot!.subjects.has(townIdOf(late)), 'a town is not filmed before it is founded');
  state.tlFrac = .85; controls.frame();
  assert.ok(state.shot!.subjects.has(townIdOf(late)), 'a refresh founding a busy town turns the camera to it');
  assert.equal(builds(), laid);
  controls.yieldCamera();
  assert.equal(state.shot, undefined);
  assert.equal(createStore(prefs, state.capabilities).followAction, true);
  assert.ok(planClip(stage, 100, state.cam).shots, 'temporary takeover does not disable the next export plan');
  state.cam.x += 124; const manual = pose(state);
  state.tlFrac = .8; controls.frame();
  assert.deepEqual(pose(state), manual, 'manual camera is never overwritten');
  assert.equal(state.followSuspended, true);
  controls.resume(); controls.frame();
  assert.notDeepEqual(pose(state), manual);
  controls.yieldCamera();
  state.tlFrac = 0; controls.frame();
  assert.equal(state.followSuspended, true, 'automatic loop restart must not take the camera back');
  controls.clearPlan(); controls.frame();
  assert.equal(state.followSuspended, true, 'clearing a shot plan on pause or resume keeps manual camera takeover');
  controls.reset(); controls.frame();
  assert.equal(state.followSuspended, false, 'explicit reset clears the temporary takeover');
  // Navigating while paused in replay also suspends follow so pressing Play does not reset the view.
  state.tlPlaying = false;
  controls.yieldCamera();
  assert.equal(state.followSuspended, true, 'navigation while paused in replay suspends follow');
  state.cam.x += 90; const pausedPose = pose(state);
  state.tlPlaying = true; controls.clearPlan(); controls.frame();
  assert.deepEqual(pose(state), pausedPose, 'resuming playback after paused navigation keeps the manual view');
  controls.resume(); controls.frame();
  assert.notDeepEqual(pose(state), pausedPose, 'explicit resume hands the camera back to follow action');
  controls.toggleFollow();
  assert.equal(createStore(prefs, state.capabilities).followAction, false, 'only an explicit preference change persists');
  controls.toggleCounters();
  assert.equal(createStore(prefs, state.capabilities).recCounters, true);
});

test('a close replay still films one busy town up close', () => {
  const { state, controls, builds } = replay();
  state.factories = state.factories.map(f => ({ ...f, settlement: { ...f.settlement, timeline: [
    f.settlement!.timeline![0], { at: '2026-01-09T12:00:00Z', total: 50, totalLoc: 2000 }, f.settlement!.timeline![1]] } }));
  state.tlIn = .8; state.tlSpeed = .25; state.tlPlaying = true; state.tlFrac = .86;
  const laid = builds();
  controls.frame();
  assert.equal(builds(), laid);
  assert.equal(state.shot?.subjects.size, 1, 'one town at a time');
  assert.ok(state.cam.targetScale >= CLOSE_SCALE.min, 'close enough to watch its work');
});

test('atlas trees hydrating in place during Play replan the camera on the projected plots', () => {
  const { state, controls, builds } = replay();
  state.villageLayout = 'dependencies'; state.villageTrees = new Map();
  state.tlPlaying = true; state.tlFrac = .7;
  controls.frame();
  const folders = [state.cam.targetX, state.cam.targetY, state.cam.targetScale];
  const born = Date.parse('2026-01-02');
  const ward = (id: number, path: string, x: number): Ward => ({ id, path, file: path || undefined, at: [x, 0], r: 5, count: 1, alive: 1, loc: 9000, spans: [[born, -1]], hull: [], landmarks: [] });
  const lot = (path: string): Lot => ({ path, importers: 9, at: [0, 0], door: [0, 0], loc: 9000, states: [[born, 1]] });
  const files = ['a.ts', 'b.ts', 'c.ts', 'd.ts', 'e.ts', 'f.ts'];
  // VillageStore.prepareLayouts publishes trees into the existing Map, so the Map's identity says nothing.
  for (const f of state.factories) state.villageTrees.set(townIdOf(f), { root: ward(0, '', 0), version: 'atlas', tiles: new Map([
    [0, { wards: files.map((file, i) => ward(i + 1, file, i * 40)), lots: files.map(lot), streets: [] }]]) });
  controls.frame();
  assert.notDeepEqual([state.cam.targetX, state.cam.targetY, state.cam.targetScale], folders, 'the camera frames the new plots');
  assert.equal(builds(), 1, 'only the fixture laid out a world');
});

test('live recording shares camera consent while frame export owns its own camera', () => {
  const { state, controls } = replay();
  state.tlRecording = true;
  controls.frame(); assert.ok(state.shot);
  controls.yieldCamera(); assert.equal(state.followAction, true); assert.equal(state.followSuspended, true);
  controls.resume(); state.recProgress = 0;
  state.cam.x = 999; controls.frame(); assert.equal(state.cam.x, 999);
});

test('disabled export direction performs no camera survey and still maps the trimmed timeline', () => {
  const { state, stage, builds } = replay();
  state.followAction = false; state.tlIn = .2; state.tlOut = .8;
  const before = builds();
  const plan = planClip(stage, 100, state.cam);
  assert.equal(plan.shots, undefined);
  assert.equal(builds(), before);
  assert.equal(plan.frac(0), .2);
  assert.equal(plan.frac(99), .8);
});

test('a video of part of the history closes on that range, one of the whole history on what exists', () => {
  const { state, stage } = replay();
  state.followAction = false;
  assert.equal(planClip(stage, 100, state.cam).card, undefined, 'the whole history');
  state.tlWinDays = 3;
  const lastDays = planClip(stage, 100, state.cam).card;
  assert.ok(lastDays, 'a narrowed window such as the last 3 days, with in and out left at 0 and 1');
  assert.ok(lastDays.commits > 0 && lastDays.commits < 99, 'only the commits made in those days');
  state.tlWinDays = 0; state.tlIn = .5;
  assert.ok(planClip(stage, 100, state.cam).card, 'a trimmed clip');
  assert.equal(planClip(stage, 100, state.cam, true).card, undefined, 'a replay on screen has no closing card');
});

test('Zen preserves selection and replay and restores focus, and disposal removes the mode', () => {
  const { state } = replay();
  state.inspect = { kind: 'factory', townId: '0' }; state.tlPlaying = true;
  const classes = new Set<string>(); const focused: string[] = [];
  const doc = { activeElement: { isConnected: true, getClientRects: () => [1], focus: () => focused.push('previous') },
    body: { classList: { toggle: (key: string, on: boolean) => on ? classes.add(key) : classes.delete(key), remove: (key: string) => classes.delete(key) } },
    getElementById: () => ({ focus: () => focused.push('map') }) } as unknown as Document;
  const zen = createZenMode(state, () => {}, doc);
  zen.toggle(); assert.equal(classes.has('zen-mode'), true);
  assert.equal(state.inspect.townId, '0'); assert.equal(state.tlPlaying, true); assert.equal(state.tlFrac, .3);
  zen.toggle(); assert.equal(classes.has('zen-mode'), false); assert.deepEqual(focused, ['map', 'previous']);
  zen.toggle(); zen.dispose(); assert.equal(state.zenMode, false); assert.equal(classes.size, 0);
});
