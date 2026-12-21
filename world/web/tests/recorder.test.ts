import { exportSize } from '../src/export-plan';
import { applyCameraGoal, stepCamera } from '../src/camera';
import { easeWheelZoom } from '../src/canvas-gestures';
import { enterExportView, exportTimelapse } from '../src/timelapse-export';
import { testState } from './state-fixture';
import assert from 'node:assert/strict';
import test from 'node:test';
import { saveRecording } from '../src/desktop-host';
import { compositeRecorderFrame, createRecorder, pickRecorderMime } from '../src/recorder';

function probe(supported: (mime: string) => boolean) {
  const probed: string[] = [];
  const choice = pickRecorderMime({ isTypeSupported(value) { probed.push(value); return supported(value); } })!;
  return { probed, choice };
}

test('the recorder probes MP4/H.264 before WebM and stops at the first supported format', () => {
  const any = probe(() => true);
  assert.deepEqual(any.probed, [any.choice.mime], 'it stops at the first supported format');
  assert.match(any.choice.mime, /^video\/mp4;codecs=avc1/, 'H.264 MP4 comes first');
  assert.equal(any.choice.ext, 'mp4');
  const webmOnly = probe(mime => mime.startsWith('video/webm'));
  assert.ok(webmOnly.probed.length > 1 && webmOnly.probed.slice(0, -1).every(mime => mime.startsWith('video/mp4')),
    'every MP4 format is tried before WebM');
  assert.equal(webmOnly.probed.at(-1), webmOnly.choice.mime);
  assert.match(webmOnly.choice.mime, /^video\/webm/);
  assert.equal(webmOnly.choice.ext, 'webm');
});

test('a throwing or unsuccessful codec probe falls back to the browser default', () => {
  assert.deepEqual(pickRecorderMime({ isTypeSupported() { throw Error('unavailable'); } }), { mime: '', ext: 'webm' });
  assert.deepEqual(pickRecorderMime({ isTypeSupported: () => false }), { mime: '', ext: 'webm' });
  assert.equal(pickRecorderMime(null), null);
});

test('a browser without recording support leaves the timeline usable', () => {
  const timeline = [{ at: '2026-01-01', total: 0 }, { at: '2026-01-02', total: 1 }];
  const state = testState();
  state.factories.push({ factory: 'demo', settlement: { timeline } });
  const messages: string[] = [];
  const recorder = createRecorder({} as HTMLCanvasElement, state, {
    onUnsupported: message => messages.push(message), closeMenus: () => assert.fail(), stopReplay: () => assert.fail(),
    startReplayLoop: () => assert.fail(), renderPlaybackFrame: () => assert.fail(), redraw: () => assert.fail(), syncTimelineUI: () => assert.fail(),
  });
  recorder.startRecording();
  assert.deepEqual(messages, ['Video recording is not supported in this browser.']);
  assert.equal(state.tlRecording, false);
});

test('native video save rejection releases recording state and tracks and reports the error', async () => {
  const originals = ['window', 'document', 'MediaRecorder'].map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)] as const);
  let stopped = 0;
  const stream = { getTracks: () => [{ stop: () => stopped++ }] };
  const canvas = { width: 1280, height: 720, getContext: () => ({}), captureStream: () => stream };
  let active: FakeRecorder;
  class FakeRecorder {
    static isTypeSupported() { return true; }
    mimeType = 'video/mp4'; state = 'inactive';
    ondataavailable?: (event: { data: Blob }) => void;
    onstop?: () => void;
    constructor() { active = this; }
    start() { this.state = 'recording'; }
    stop() { this.state = 'inactive'; this.onstop?.(); }
  }
  const set = (key: string, value: unknown) => Object.defineProperty(globalThis, key, { configurable: true, value });
  set('MediaRecorder', FakeRecorder);
  set('window', { __ZEROSHOT_DESKTOP__: { saveVideo: async () => { throw new Error('Disk full'); } } });
  set('document', { createElement: () => canvas });
  try {
    const state = testState();
    state.factories.push({ factory: 'demo', settlement: { timeline: [{ at: '2026-01-01', total: 0 }, { at: '2026-01-02', total: 1 }] } });
    let fail!: (message: string) => void;
    const failed = new Promise<string>(resolve => { fail = resolve; });
    const recorder = createRecorder(canvas as unknown as HTMLCanvasElement, state, {
      onUnsupported: fail, closeMenus() {}, stopReplay() {}, startReplayLoop() {},
      renderPlaybackFrame() {}, redraw() {}, syncTimelineUI() {}, saveRecording,
    });
    recorder.startRecording();
    assert.equal(state.tlRecording, true);
    active!.ondataavailable?.({ data: new Blob(['video'], { type: 'video/mp4' }) });
    recorder.stopRecording();
    assert.match(await failed, /Could not save video.*Disk full/);
    assert.equal(state.tlRecording, false);
    assert.equal(stopped, 1);
  } finally {
    for (const [key, descriptor] of originals) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else Reflect.deleteProperty(globalThis, key);
    }
  }
});

test('live recorder fallback keeps wheel and focus camera updates enabled', t => {
  const keys = ['VideoEncoder', 'MediaRecorder', 'document'] as const;
  const saved = keys.map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)] as const);
  t.after(() => {
    for (const [key, descriptor] of saved) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor);
      else Reflect.deleteProperty(globalThis, key);
    }
  });
  let stopped = 0;
  const stream = { getTracks: () => [{ stop: () => stopped++ }] };
  let maps = 0;
  // No text, shapes or overlays are supported on this map-only capture context.
  const ctx = { setTransform() {}, drawImage() { maps++; } };
  const canvas = { width: 800, height: 600, getContext: () => ctx, captureStream: () => stream } as unknown as HTMLCanvasElement;
  class Recorder {
    static isTypeSupported() { return true; }
    state = 'inactive';
    start() { this.state = 'recording'; }
    stop() { this.state = 'inactive'; stream.getTracks().forEach(track => track.stop()); }
  }
  for (const [key, value] of [['VideoEncoder', undefined], ['MediaRecorder', Recorder], ['document', { createElement: () => canvas }]] as const) {
    Object.defineProperty(globalThis, key, { value, configurable: true });
  }
  const state = testState();
  state.factories.push({ factory: 'demo', settlement: { timeline: [{ at: '2026-01-01', total: 0 }, { at: '2026-01-02', total: 1 }] } });
  let replayStarted = false;
  const recorder = createRecorder(canvas, state, {
    onUnsupported: message => assert.fail(message), closeMenus() {}, stopReplay() {}, redraw() {}, syncTimelineUI() {},
    startReplayLoop: recording => { replayStarted = recording; },
    renderPlaybackFrame: () => { stepCamera(state.cam, 1 / 60); },
  });
  recorder.startRecording();
  assert.equal(state.tlRecording, true);
  assert.equal(replayStarted, true);
  state.labelMode = 'off';
  state.lastPlacedLabels = [{ x: 1, y: 2, w: 10, h: 5, rec: { kind: 'dir', title: 'stale' } }];
  recorder.compositeFrame();
  assert.equal(maps, 1, 'Labels Off records only the map, even on the first frame after switching');
  assert.ok(!state.cam.poseOwnedByExport);
  const scale = state.cam.scale;
  easeWheelZoom(state.cam, { ax: 100, ay: 100, tx: 100, ty: 100 }, 1.2);
  for (let i = 0; i < 60; i++) stepCamera(state.cam, 1 / 60);
  assert.ok(state.cam.scale > scale, 'wheel target must advance while recording');
  applyCameraGoal(state.cam, { x: 200, y: 100, scale: 2 }, false);
  for (let i = 0; i < 60; i++) stepCamera(state.cam, 1 / 60);
  assert.equal(state.cam.x, 200, 'focus flight must finish while recording');
  recorder.stopRecording();
  assert.equal(state.tlRecording, false);
  assert.equal(stopped, 1);
});

test('a fresh terrain fade recomposes the map before painting sharp labels and the date', async () => {
  const state = testState();
  state.factories.push({ factory: 'demo', settlement: { timeline: [{ at: '2026-01-01', total: 0 }, { at: '2026-01-05', total: 1 }] } });
  state.lastPlacedLabels = [{ x: 100, y: 80, w: 50, h: 20, rec: { kind: 'dir', title: 'src/' } }];
  const calls: string[] = [];
  const canvas = { width: 800, height: 600, classList: { add() {}, remove() {} } } as unknown as HTMLCanvasElement;
  const capture = { width: 1920, height: 1080, toBlob(done: BlobCallback) { done(new Blob()); } } as HTMLCanvasElement;
  const ctx = new Proxy({
    measureText: (value: string) => ({ width: value.length * 6 }),
    drawImage() { calls.push('map'); },
    fillText(value: string) { calls.push(value === 'src/' ? 'label' : 'date'); },
  }, { get: (target, key) => Reflect.get(target, key) ?? (() => {}) }) as unknown as CanvasRenderingContext2D;
  const dissolve = {
    blend() { calls.push('blend'); },
    settle(i: number) { calls.push('settle'); return i === 1; },
    next() {},
  };
  const compose = () => compositeRecorderFrame({ canvas: capture, ctx, dissolve }, canvas, state);
  const frames: string[][] = [];
  await exportTimelapse({
    canvas, state, capture: () => capture, cancelled: () => false, dissolve, compose,
    actions: { renderPlaybackFrame: compose, onUnsupported: assert.fail, closeMenus() {}, stopReplay() {},
      startReplayLoop() {}, redraw() {}, syncTimelineUI() {} },
  }, {
    format: 'frames', fps: 2, durationS: 1, endHoldS: 0,
    hud: { date: true, counters: false, openingCard: false, closingCard: false, locator: false, place: false, floaters: false, watermark: '' },
    async onFrame() { frames.push(calls.splice(0)); },
  });
  const pass = ['map', 'blend', 'label', 'date'];
  assert.equal(frames.length, 2);
  assert.deepEqual(frames[1], [...pass, 'settle', ...pass]);
});

test('frame-export view freezes interactive stepping until its view is restored', () => {
  const state = testState();
  const canvas = { width: 800, height: 600, classList: { add() {}, remove() {} } } as unknown as HTMLCanvasElement;
  const leave = enterExportView(canvas, state, exportSize('1080p'));
  assert.equal(state.cam.poseOwnedByExport, true);
  const pose = { x: state.cam.x, y: state.cam.y, scale: state.cam.scale };
  easeWheelZoom(state.cam, { ax: 100, ay: 100, tx: 100, ty: 100 }, 1.2);
  for (const reduce of [false, true]) {
    assert.equal(stepCamera(state.cam, 1, reduce), false);
    assert.deepEqual({ x: state.cam.x, y: state.cam.y, scale: state.cam.scale }, pose);
  }
  leave();
  assert.equal(state.cam.poseOwnedByExport, false);
  assert.equal(canvas.width, 800);
  applyCameraGoal(state.cam, { x: 200, y: 100, scale: 2 }, false);
  assert.equal(stepCamera(state.cam, 1 / 60), true, 'interactive stepping resumes after export cleanup');
});
