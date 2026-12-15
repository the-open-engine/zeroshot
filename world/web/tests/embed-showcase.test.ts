import assert from 'node:assert/strict';
import test from 'node:test';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import {
  createEmbedPlaybackController,
  createScrollZoomGuard,
  parseEmbedOptions,
} from '../src/embed-options';
import { HudContext, HudStore } from '../src/hud/hud-store';
import { TimelineBar } from '../src/hud/TimelineBar';
import { createSnapshotController } from '../src/snapshot-controller';
import { createPrefStore, createStore } from '../src/store';
import { EmbeddedTransport } from '../src/transport';
import type { WorldSnapshot, WorldTransport } from '../src/types';

function parentFrame() {
  const events = new EventTarget();
  const sent: { type: string; payload?: unknown }[] = [];
  const parent = { postMessage(message: { type: string; payload?: unknown }) { sent.push(message); } } as Window;
  const host = {
    parent,
    addEventListener: events.addEventListener.bind(events),
    removeEventListener: events.removeEventListener.bind(events),
  };
  function push(type: string, payload: unknown, source: Window | null = parent, origin = 'https://world.example') {
    const event = Object.assign(new Event('message'), {
      source,
      origin: source ? origin : '',
      data: { type: `zeroshot-world:${type}`, payload },
    });
    events.dispatchEvent(event);
  }
  return { transport: new EmbeddedTransport(host, 'https://world.example'), push, sent };
}

test('embed showcase URL params are opt-in and preserve existing defaults when absent', () => {
  const defaults = parseEmbedOptions('');
  assert.deepEqual(defaults, {
    autoplay: false,
    loop: false,
    chrome: 'full',
    scrollZoom: 'always',
  });

  const storage = new Map<string, string>([
    ['autoplay', '1'],
    ['loop', '1'],
    ['chrome', 'minimal'],
    ['scrollZoom', 'focus'],
  ]);
  const prefsDefault = createPrefStore(
    { getItem: k => storage.get(k) ?? null, setItem: (k, v) => { storage.set(k, v); } },
    '',
  );
  const stateDefault = createStore(prefsDefault, { localActions: false, chat: false, recording: false });
  assert.equal(stateDefault.autoplay, false);
  assert.equal(stateDefault.tlLoop, false);
  assert.equal(stateDefault.chromeMode, 'full');
  assert.equal(stateDefault.scrollZoom, 'always');
  assert.equal(stateDefault.hostPaused, false);

  const prefsShowcase = createPrefStore(null, '?autoplay=1&loop=1&chrome=minimal&scrollZoom=focus');
  const stateShowcase = createStore(prefsShowcase, { localActions: false, chat: false, recording: false });
  assert.equal(stateShowcase.autoplay, true);
  assert.equal(stateShowcase.tlLoop, true);
  assert.equal(stateShowcase.chromeMode, 'minimal');
  assert.equal(stateShowcase.scrollZoom, 'focus');

  assert.equal(parseEmbedOptions('?hud=minimal').chrome, 'minimal');
  assert.equal(parseEmbedOptions('?chrome=full&hud=minimal').chrome, 'full');
  assert.equal(parseEmbedOptions('?autoplay=false&loop=0&chrome=other&scrollZoom=other').autoplay, false);
  assert.equal(parseEmbedOptions('?autoplay=false&loop=0&chrome=other&scrollZoom=other').loop, false);
  assert.equal(parseEmbedOptions('?autoplay=false&loop=0&chrome=other&scrollZoom=other').chrome, 'full');
  assert.equal(parseEmbedOptions('?autoplay=false&loop=0&chrome=other&scrollZoom=other').scrollZoom, 'always');
});

test('scrollZoom=focus gates plain wheel events behind canvas focus/click and re-locks on blur/Escape', () => {
  const always = createScrollZoomGuard('always');
  assert.equal(always.allowsWheel(), true);
  always.lock();
  assert.equal(always.allowsWheel(), true);

  const guard = createScrollZoomGuard('focus');
  assert.equal(guard.isUnlocked(), false);
  assert.equal(guard.allowsWheel(), false);
  assert.equal(guard.allowsWheel({ ctrlKey: true }), true);
  assert.equal(guard.allowsWheel({ metaKey: true }), true);

  guard.unlock();
  assert.equal(guard.isUnlocked(), true);
  assert.equal(guard.allowsWheel(), true);

  guard.lock();
  assert.equal(guard.isUnlocked(), false);
  assert.equal(guard.allowsWheel(), false);
  assert.equal(guard.allowsWheel({ ctrlKey: true }), true);
});

test('autoplay starts once on the first non-loading snapshot with timeline and honors reduced motion', () => {
  const calls: string[] = [];
  let hasTimeline = false;
  let playing = false;
  const ctrl = createEmbedPlaybackController({
    autoplay: true,
    hasTimeline: () => hasTimeline,
    isReducedMotion: () => false,
    isPlaying: () => playing,
    isScrubbing: () => false,
    isRecording: () => false,
    setHostPaused: () => {},
    startFromBeginning: () => { playing = true; calls.push('start'); },
    resumePlayback: () => { playing = true; calls.push('resume'); },
    pausePlayback: () => { playing = false; calls.push('pause'); },
    suspendRendering: () => { calls.push('suspend'); },
    resumeRendering: () => { calls.push('redraw'); },
  });

  ctrl.onStatusLoaded(true);
  ctrl.onStatusLoaded(false);
  assert.deepEqual(calls, []);

  hasTimeline = true;
  ctrl.onStatusLoaded(false);
  ctrl.onStatusLoaded(false);
  assert.deepEqual(calls, ['start']);

  const reducedCalls: string[] = [];
  const reduced = createEmbedPlaybackController({
    autoplay: true,
    hasTimeline: () => true,
    isReducedMotion: () => true,
    isPlaying: () => false,
    isScrubbing: () => false,
    isRecording: () => false,
    setHostPaused: () => {},
    startFromBeginning: () => { reducedCalls.push('start'); },
    resumePlayback: () => { reducedCalls.push('resume'); },
    pausePlayback: () => { reducedCalls.push('pause'); },
    suspendRendering: () => { reducedCalls.push('suspend'); },
    resumeRendering: () => { reducedCalls.push('redraw'); },
  });
  reduced.onStatusLoaded(false);
  assert.deepEqual(reducedCalls, [], 'reduced motion must stay paused on the latest frame');
});

test('host visibility pauses active playback, suspends rendering, and resumes only if host-paused', () => {
  const calls: string[] = [];
  let playing = true;
  let hostPaused = false;
  const ctrl = createEmbedPlaybackController({
    autoplay: false,
    hasTimeline: () => true,
    isReducedMotion: () => false,
    isPlaying: () => playing,
    isScrubbing: () => false,
    isRecording: () => false,
    setHostPaused: p => { hostPaused = p; },
    startFromBeginning: () => { playing = true; calls.push('start'); },
    resumePlayback: () => { playing = true; calls.push('resume'); },
    pausePlayback: () => { playing = false; calls.push('pause'); },
    suspendRendering: () => { calls.push('suspend'); },
    resumeRendering: () => { calls.push('redraw'); },
  });

  ctrl.onHostVisibility(true);
  ctrl.onHostVisibility(true);
  assert.equal(hostPaused, true);
  assert.equal(playing, false);
  assert.deepEqual(calls, ['pause', 'suspend']);

  ctrl.onHostVisibility(false);
  assert.equal(hostPaused, false);
  assert.equal(playing, true);
  assert.deepEqual(calls, ['pause', 'suspend', 'resume']);

  // User pauses manually: host visibility toggle must not restart playback.
  playing = false;
  calls.length = 0;
  ctrl.onHostVisibility(true);
  ctrl.onHostVisibility(false);
  assert.equal(playing, false);
  assert.deepEqual(calls, ['suspend', 'redraw']);

  // Autoplay deferred while host starts paused resumes once host becomes visible.
  let deferredPlaying = false;
  const deferredCalls: string[] = [];
  const deferred = createEmbedPlaybackController({
    autoplay: true,
    hasTimeline: () => true,
    isReducedMotion: () => false,
    isPlaying: () => deferredPlaying,
    isScrubbing: () => false,
    isRecording: () => false,
    setHostPaused: () => {},
    startFromBeginning: () => { deferredPlaying = true; deferredCalls.push('start'); },
    resumePlayback: () => { deferredPlaying = true; deferredCalls.push('resume'); },
    pausePlayback: () => { deferredPlaying = false; deferredCalls.push('pause'); },
    suspendRendering: () => { deferredCalls.push('suspend'); },
    resumeRendering: () => { deferredCalls.push('redraw'); },
  });
  deferred.onHostVisibility(true);
  deferred.onStatusLoaded(false);
  assert.equal(deferredPlaying, false);
  deferred.onHostVisibility(false);
  assert.equal(deferredPlaying, true);
  assert.deepEqual(deferredCalls, ['suspend', 'resume']);
});

test('EmbeddedTransport forwards verified zeroshot-world:visibility messages and ignores foreign ones', () => {
  const { transport, push } = parentFrame();
  const seen: boolean[] = [];
  const state = createStore(createPrefStore(null), transport.capabilities);
  const controller = createSnapshotController(transport, state, {
    closeInspect() {},
    rebuildWorld() {},
    onStatusLoaded() {},
    onCapabilities() {},
    onVisibility(paused) { seen.push(paused); },
    onOffline() {},
  });
  const stop = controller.start();

  push('visibility', { paused: true }, null);
  push('visibility', { paused: true }, {} as Window, 'https://evil.example');
  push('visibility', { paused: 'yes' });
  assert.deepEqual(seen, []);

  push('visibility', { paused: true });
  push('visibility', { paused: false });
  assert.deepEqual(seen, [true, false]);

  stop();
  push('visibility', { paused: true });
  assert.deepEqual(seen, [true, false]);
});

test('chrome=minimal renders a lightweight bottom playback bar without trim handles or desktop options menu', () => {
  const snapshot: WorldSnapshot = {
    at: '2026-06-15T12:00:00Z',
    factories: [{
      factory: 'demo',
      kind: 'repo',
      settlement: {
        totalCommits: 42,
        totalLoc: 5000,
        firstAt: '2026-01-01T00:00:00Z',
        lastAt: '2026-06-15T00:00:00Z',
        timeline: [
          { at: '2026-01-01T00:00:00Z', total: 10 },
          { at: '2026-06-15T00:00:00Z', total: 42 },
        ],
      },
    }],
    expeditions: [],
    expeditionTimeline: [],
    externalAgents: [],
    externalAgentTimeline: [],
    relations: [],
  };
  const transport = {
    capabilities: { localActions: false, chat: false, recording: false },
    fetchStatus: async () => snapshot,
    fetchSkins: async () => ({ skins: [] }),
  } satisfies WorldTransport;

  const noopActions = { timelineReset() {} } as unknown as HudStore['actions'];

  const minimalState = createStore(createPrefStore(null, '?chrome=minimal'), transport.capabilities);
  minimalState.loading = false;
  minimalState.factories = snapshot.factories;
  minimalState.lastAt = snapshot.at;
  const minimalHud = new HudStore(minimalState, transport);
  minimalHud.actions = noopActions;
  const minimalHtml = renderToStaticMarkup(
    createElement(HudContext.Provider, { value: minimalHud }, createElement(TimelineBar)),
  );
  assert.match(minimalHtml, /id="tl-play"/);
  assert.match(minimalHtml, /id="tl-track"/);
  assert.match(minimalHtml, /id="tl-status"/);
  assert.doesNotMatch(minimalHtml, /id="tl-more-btn"/);
  assert.doesNotMatch(minimalHtml, /id="tl-in"/);
  assert.doesNotMatch(minimalHtml, /id="tl-out"/);

  const emptyMinimalState = createStore(createPrefStore(null, '?chrome=minimal'), transport.capabilities);
  const emptyMinimalHud = new HudStore(emptyMinimalState, transport);
  emptyMinimalHud.actions = noopActions;
  const emptyMinimalHtml = renderToStaticMarkup(
    createElement(HudContext.Provider, { value: emptyMinimalHud }, createElement(TimelineBar)),
  );
  assert.equal(emptyMinimalHtml, '', 'minimal chrome hides empty timeline bar before history loads');

  const fullState = createStore(createPrefStore(null), transport.capabilities);
  fullState.loading = false;
  fullState.factories = snapshot.factories;
  fullState.lastAt = snapshot.at;
  const fullHud = new HudStore(fullState, transport);
  fullHud.actions = noopActions;
  const fullHtml = renderToStaticMarkup(
    createElement(HudContext.Provider, { value: fullHud }, createElement(TimelineBar)),
  );
  assert.match(fullHtml, /id="tl-more-btn"/);
  assert.match(fullHtml, /id="tl-in"/);
  assert.match(fullHtml, /id="tl-out"/);
});
