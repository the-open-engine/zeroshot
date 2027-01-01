import assert from 'node:assert/strict';
import test, { type TestContext } from 'node:test';
import type { WorldDom } from '../src/dom';
import type { HudStore } from '../src/hud/hud-store';
import { createTimelineUI } from '../src/timeline-ui';
import { testState } from './state-fixture';

function stubGlobal(t: TestContext, key: string, value: unknown) {
  const previous = Object.getOwnPropertyDescriptor(globalThis, key);
  Object.defineProperty(globalThis, key, { configurable: true, writable: true, value });
  t.after(() => {
    if (previous) Object.defineProperty(globalThis, key, previous);
    else Reflect.deleteProperty(globalThis, key);
  });
}

/** An untrimmed 1x replay over a day of history, driven by a simulated clock and frame queue. */
function replayFixture(t: TestContext, renderMs = 0) {
  // After-hooks run in registration order, so dispose before the stubs it uses are restored.
  let dispose = () => {};
  t.after(() => dispose());
  const clock = { now: 0 };
  t.mock.method(performance, 'now', () => clock.now);
  stubGlobal(t, 'window', Object.assign(new EventTarget(), { matchMedia: () => ({ matches: false }) }));
  const doc = Object.assign(new EventTarget(), { hidden: false });
  stubGlobal(t, 'document', doc);
  let pending: FrameRequestCallback | null = null;
  stubGlobal(t, 'requestAnimationFrame', (fn: FrameRequestCallback) => { pending = fn; return 1; });
  stubGlobal(t, 'cancelAnimationFrame', () => { pending = null; });
  const state = testState();
  state.factories = [{ factory: 'repo', repoId: 'repo', settlement: { timeline: [{ at: '2026-01-01', total: 1 }] } }];
  state.lastAt = '2026-01-02';
  state.tlLive = false;
  let renders = 0;
  const timeline = createTimelineUI({} as WorldDom, state, { notifySync() {}, notifyLive() {} } as HudStore, {
    renderPlaybackFrame() { renders++; clock.now += renderMs; },
    redraw() {}, closeMenus() {}, startRecording() {}, stopRecording() { state.tlRecording = false; },
    toggleMenu() {}, rebuildAndRender() {}, cancelScheduledFrame() {},
  });
  dispose = timeline.dispose;
  /** Fire the pending animation frame `delay` ms after the last render finished. */
  const frame = (delay: number) => {
    const fn = pending;
    assert.ok(fn, 'replay requested a frame');
    pending = null;
    clock.now += delay;
    const at = clock.now;
    fn(at);
    return at;
  };
  const setHidden = (hidden: boolean) => { doc.hidden = hidden; doc.dispatchEvent(new Event('visibilitychange')); };
  return { state, timeline, clock, frame, setHidden, renders: () => renders, pending: () => pending };
}

// Bug: capping each frame's elapsed time stretched a 10 s replay to 14.8 s on a large map.
test('visible replay keeps clock time through a slow first render and 300 ms frames, rendering once per frame', t => {
  const { state, timeline, frame, renders } = replayFixture(t, 300);
  timeline.startReplayLoop(false);
  frame(0);
  assert.ok(Math.abs(state.tlFrac - 0.03) < 1e-9, 'the first render counts toward playback');
  let endedAt = 0;
  while (state.tlPlaying) endedAt = frame(0);
  assert.equal(endedAt, 10200, 'a 10 s replay ends on the first frame after 10 s');
  assert.equal(renders(), 35, 'one render per animation frame, none backfilled');
  assert.equal(state.tlFrac, 1);
  assert.equal(state.tlLive, false, 'the end remains a paused historical frame');
  timeline.startReplayLoop(false);
  assert.equal(state.tlFrac, 0, 'play from the end rewinds to the start');
});

// Bug: the first frame after a background tab returns would jump by the time spent hidden.
test('time spent hidden does not advance replay on resume', t => {
  const { state, timeline, clock, frame, setHidden } = replayFixture(t);
  timeline.startReplayLoop(false);
  frame(100);
  clock.now += 50;
  setHidden(true);
  frame(1000);
  assert.ok(Math.abs(state.tlFrac - 0.01) < 1e-9, 'a throttled frame while hidden does not advance');
  clock.now += 60_000;
  setHidden(false);
  frame(16);
  assert.ok(Math.abs(state.tlFrac - 0.0166) < 1e-9, 'only visible time counts');
});

// Bug: lifting the per-frame bound for recordings would skip history in the captured video.
test('recording still advances at most 80 ms per slow frame', t => {
  const { state, timeline, frame } = replayFixture(t);
  state.tlRecording = true;
  timeline.startReplayLoop(true);
  frame(300);
  assert.ok(Math.abs(state.tlFrac - 0.008) < 1e-9);
});

// Bug: stopping replay and pressing Play cleared followSuspended and snapped the view back.
test('stopReplay and interactive startReplayLoop preserve manual camera takeover', t => {
  const { state, timeline } = replayFixture(t);
  state.followAction = true;
  state.followSuspended = true;
  timeline.startReplayLoop(false);
  assert.equal(state.followSuspended, true, 'pressing Play after manual navigation keeps follow suspended');
  timeline.stopReplay();
  assert.equal(state.followSuspended, true, 'pausing replay does not clear manual camera takeover');
  timeline.startReplayLoop(false);
  assert.equal(state.followSuspended, true, 're-starting replay after pause still keeps follow suspended');

  // Even if the user moved the camera before followSuspended was set (e.g. from live mode), Play respects it.
  state.followSuspended = false;
  state.cam.userMoved = true;
  timeline.startReplayLoop(false);
  assert.equal(state.followSuspended, true, 'pressing Play after manual pan/zoom suspends follow');
});
