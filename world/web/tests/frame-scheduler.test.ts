import assert from 'node:assert/strict';
import test from 'node:test';
import { createFrameScheduler, UNFOCUSED_AMBIENT_MS, type FrameHost } from '../src/frame-scheduler';
import { mapFrameInterval, mapPixelRatio, PHONE_FRAME_MS } from '../src/phone-rendering';

function fakeHost() {
  const frames = new Map<number, (ms: number) => void>();
  const timers = new Map<number, { callback: () => void; ms: number }>();
  let next = 1;
  const state = { focused: true, hidden: false };
  const host: FrameHost = {
    request: callback => { frames.set(next, callback); return next++; },
    cancel: id => { frames.delete(id); },
    setTimer: (callback, ms) => { timers.set(next, { callback, ms }); return next++ as unknown as ReturnType<typeof setTimeout>; },
    clearTimer: id => { timers.delete(id as unknown as number); },
    focused: () => state.focused,
    hidden: () => state.hidden,
  };
  const flushFrames = (ms = 0) => { const due = [...frames.values()]; frames.clear(); due.forEach(f => f(ms)); };
  const fireTimers = () => { const due = [...timers.values()]; timers.clear(); due.forEach(t => t.callback()); };
  return { host, frames, timers, state, flushFrames, fireTimers };
}

test('ambient motion runs every animation frame while the map has focus', () => {
  const fake = fakeHost();
  let painted = 0;
  const scheduler = createFrameScheduler(fake.host, () => { painted++; scheduler.ambient(); });
  scheduler.redraw();
  for (let i = 0; i < 5; i++) fake.flushFrames();
  assert.equal(painted, 5);
  assert.equal(fake.timers.size, 0);
});

test('ambient motion slows to a timer tick without focus, and changes still paint at once', () => {
  const fake = fakeHost();
  fake.state.focused = false;
  let painted = 0;
  const scheduler = createFrameScheduler(fake.host, () => { painted++; scheduler.ambient(); });
  scheduler.redraw();
  fake.flushFrames();
  assert.equal(painted, 1);
  assert.equal(fake.frames.size, 0, 'no frame is requested until the slow tick');
  assert.deepEqual([...fake.timers.values()].map(t => t.ms), [UNFOCUSED_AMBIENT_MS]);

  // A change paints on the next frame and replaces the pending tick.
  scheduler.redraw();
  assert.equal(fake.timers.size, 0);
  fake.flushFrames();
  assert.equal(painted, 2);

  fake.fireTimers();
  fake.flushFrames();
  assert.equal(painted, 3);
});

test('cancel drops both a pending frame and a pending tick; hidden pages schedule nothing', () => {
  const fake = fakeHost();
  fake.state.focused = false;
  const scheduler = createFrameScheduler(fake.host, () => {});
  scheduler.ambient();
  assert.equal(fake.timers.size, 1);
  scheduler.cancel();
  assert.equal(fake.timers.size, 0);
  scheduler.redraw();
  scheduler.cancel();
  assert.equal(fake.frames.size, 0);
  fake.state.hidden = true;
  scheduler.redraw();
  scheduler.ambient();
  assert.equal(fake.frames.size + fake.timers.size, 0);
});

test('Auto lighting wakes a still map without a full-rate animation and cancels on dispose', () => {
  const fake = fakeHost();
  let paints = 0;
  const scheduler = createFrameScheduler(fake.host, () => paints++);
  scheduler.wake(60_000);
  assert.deepEqual([...fake.timers.values()].map(t => t.ms), [60_000]);
  fake.fireTimers(); fake.flushFrames();
  assert.equal(paints, 1);
  scheduler.wake(60_000); scheduler.cancel();
  assert.equal(fake.timers.size + fake.frames.size, 0);
});

test('phone frames coalesce changes at 30 FPS and resume full rate on a wider viewport', () => {
  const fake = fakeHost();
  let interval = PHONE_FRAME_MS;
  fake.host.frameInterval = () => interval;
  const painted: number[] = [];
  const scheduler = createFrameScheduler(fake.host, ms => { painted.push(ms); scheduler.redraw(); });
  scheduler.redraw();
  fake.flushFrames(0);
  fake.flushFrames(1000 / 60);
  scheduler.redraw(); scheduler.redraw();
  assert.equal(fake.frames.size, 1, 'changes share one pending frame');
  fake.flushFrames(1000 / 30);
  assert.deepEqual(painted, [0, 1000 / 30]);
  interval = 0;
  fake.flushFrames(50);
  assert.equal(painted.length, 3);
  scheduler.cancel();
  assert.equal(fake.frames.size, 0);
});

test('a phone caps map raster detail while desktop and low-density displays retain their density', () => {
  assert.equal(mapPixelRatio(true, 3), 1);
  assert.equal(mapPixelRatio(true, 2), 1);
  assert.equal(mapPixelRatio(true, 1), 1);
  assert.equal(mapPixelRatio(false, 3), 3);
  assert.equal(mapFrameInterval(true), PHONE_FRAME_MS);
  assert.equal(mapFrameInterval(false), 0);
  assert.equal(mapFrameInterval(true, true), 0, 'recordings keep their full frame cadence');
});
