import { townIdOf, factoryById } from '../src/repository-bindings';
import assert from 'node:assert/strict';
import test from 'node:test';
import type { WorldApp } from '../src/app-types';
import type { WorldDom } from '../src/dom';
import { exportFrameCount } from '../src/export-plan';
import type { Factory, ReleaseReplay } from '../src/factory-types';
import type { HudStore } from '../src/hud/hud-store';
import { factoryStateAt } from '../src/projection';
import { releaseLabel } from '../src/release-replay';
import { planClip } from '../src/replay-plan';
import { createSnapshotController } from '../src/snapshot-controller';
import { timelineSpan } from '../src/timeline-state';
import { createTimelineUI } from '../src/timeline-ui';
import { buildWorld } from '../src/layout/world';
import { LoopbackTransport } from '../src/transport';
import type { PushHandlers, SnapshotData } from '../src/types';
import { testState } from './state-fixture';

const release: ReleaseReplay = {
  previousTag: 'v1', latestTag: 'v2', previousCommit: 'base', latestCommit: 'two',
  commits: [{ sha: 'one', at: '2026-01-02' }, { sha: 'two', at: '2026-01-02' }],
  folders: [{ name: 'src', files: 3, loc: 30, commits: 2 }],
  settlement: { totalCommits: 2, totalLoc: 30, firstAt: '2026-01-01', lastAt: '2026-01-03', timeline: [
    { at: '2026-01-01', total: 0, totalLoc: 10 },
    { at: '2026-01-02', total: 1, totalLoc: 20 },
    { at: '2026-01-03', total: 2, totalLoc: 30 },
  ] },
};
const factory: Factory = { factory: 'selected', kind: 'repo', repoId: 'selected-id', repoRoot: '/selected',
  settlement: { releaseReplay: release, historyComplete: true, totalCommits: 4,
    timeline: [{ at: '2026-01-02', total: 4 }] },
};

function fixture() {
  const state = testState();
  let push!: PushHandlers;
  const transport = Object.assign(new LoopbackTransport(), {
    subscribePush(handlers: PushHandlers) { push = handlers; return () => {}; },
  });
  const ctrl = createSnapshotController(transport, state, {
    onStatusLoaded() {}, onCapabilities() {}, onOffline() {},
    closeInspect() { state.inspect = null; }, rebuildWorld() {},
  });
  ctrl.start();
  const source: SnapshotData = { schemaVersion: 1, at: '2026-01-10', factories: [{ factory: 'unrelated', repoId: 'other' }, factory],
    expeditions: [], externalAgents: [], externalAgentTimeline: [], expeditionTimeline: [], relations: [],
  };
  push.onStatus!(source);
  return { state, ctrl, push, source };
}

test('release preview and export plan share only the selected Git range, independent of live refreshes', () => {
  const { state, ctrl, push, source } = fixture();
  assert.equal(ctrl.showRelease(townIdOf(state.factories[1])), true);
  state.tlWinDays = 0; state.tlLive = false; state.followAction = false;
  assert.equal(releaseLabel(state.releaseReplay!), 'selected · v1 → v2');
  assert.deepEqual(state.factories.map(f => f.factory), ['selected']);
  assert.deepEqual(state.releaseReplay?.release?.commits.map(c => c.sha), ['one', 'two']);
  const span = timelineSpan(state)!;
  assert.equal(span.maxT, Date.parse('2026-01-03'), 'current time and later commits do not extend the release');
  const frames = exportFrameCount(15);
  const stage = { state, actions: {} };
  for (const interactive of [true, false]) {
    const plan = planClip(stage, frames, state.cam, interactive);
    const shown = Array.from({ length: frames }, (_, i) => factoryStateAt(state.factories[0], span.minT + (span.maxT - span.minT) * plan.frac(i)).totalCommits);
    assert.equal(shown[0], 0);
    assert.equal(shown.at(-1), 2);
    assert.ok(shown.every(n => n <= 2));
  }
  state.tlFrac = 1;
  push.onStatus!({ ...source, factories: [{ ...factory, settlement: { totalCommits: 999 } }], at: '2026-01-20' });
  assert.equal(state.factories[0].settlement?.totalCommits, 2);
  ctrl.endRelease();
  assert.equal(state.factories[0].settlement?.totalCommits, 999, 'Live returns to the latest snapshot, including updates received during replay');
  assert.equal(state.focusTownId, townIdOf(state.factories[0]), 'restored focus follows repository identity after reordering');
  assert.equal(state.lastAt, '2026-01-20');
});

function timelineFixture(t: import('node:test').TestContext, paint = false) {
  for (const [key, value] of [['window', new EventTarget()], ['document', Object.assign(new EventTarget(), { hidden: false })]] as const) {
    const previous = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { configurable: true, value });
    t.after(() => {
      if (previous) Object.defineProperty(globalThis, key, previous);
      else Reflect.deleteProperty(globalThis, key);
    });
  }
  const f = fixture();
  const dom = { tlTrack: { getBoundingClientRect: () => ({ left: 0, width: 100 }) } } as WorldDom;
  const layout = () => { if (paint) f.state.world = buildWorld(f.state, f.state.layoutCache); };
  const timeline = createTimelineUI(dom, f.state, { notifySync() {}, notifyLive() {} } as HudStore, {
    showRelease: f.ctrl.showRelease, endRelease: f.ctrl.endRelease,
    renderPlaybackFrame: layout, redraw() {}, closeMenus() {}, startRecording() {}, stopRecording() {},
    toggleMenu() {}, rebuildAndRender: layout, cancelScheduledFrame() {},
  });
  t.after(() => timeline.dispose());
  return { ...f, timeline };
}

test('releasing the playhead keeps the painted world unless the last move is still pending', t => {
  const { timeline, state } = timelineFixture(t, true);
  const frames = new Map<number, FrameRequestCallback>();
  globalThis.requestAnimationFrame = fn => { frames.set(1, fn); return 1; };
  globalThis.cancelAnimationFrame = id => { frames.delete(id); };
  t.after(() => {
    Reflect.deleteProperty(globalThis, 'requestAnimationFrame');
    Reflect.deleteProperty(globalThis, 'cancelAnimationFrame');
  });
  const pointer = (clientX: number) => ({ button: 0, clientX, preventDefault() {} } as React.PointerEvent<HTMLDivElement>);
  timeline.pointerDown(pointer(50), 'thumb');
  timeline.pointerMove(pointer(100));
  frames.get(1)!(0);
  frames.clear();
  const lastFrame = state.world;
  assert.equal(lastFrame?.liveMode, false);
  assert.equal(state.tlFrac, 1);
  timeline.pointerUp();
  assert.strictEqual(state.world, lastFrame, 'rebuilding would discard the sprites needed to pan');
  timeline.pointerDown(pointer(40), 'thumb');
  timeline.pointerUp();
  assert.equal(state.world?.liveMode, false, 'a quick click must still render the selected date');
  assert.equal(frames.size, 0, 'a late scrub frame must not interrupt the next pan');
});

test('resetting release zoom stays in replay, and resetting the range restores updates received while pinned', t => {
  const { state, push, source, timeline } = timelineFixture(t);
  timeline.replayRelease(townIdOf(state.factories[1]));
  state.tlIn = 0.2; state.tlOut = 0.8;
  timeline.zoomSelection();
  push.onStatus!({ ...source, at: '2026-01-20', factories: [{ ...factory, settlement: { totalCommits: 999 } }] });
  timeline.clearTrim();
  assert.equal(state.tlLive, false, 'Reset zoom cannot label a pinned release as Live');
  assert.equal(state.tlWinStart, null);
  assert.equal(state.tlWinEnd, null);
  assert.equal(state.tlFrac, 1);
  assert.equal(state.factories[0].settlement?.totalCommits, 2);
  timeline.resetRange();
  assert.equal(state.tlLive, false);
  assert.equal(state.releaseReplay, null);
  assert.equal(state.factories[0].settlement?.totalCommits, 999);
  assert.equal(state.lastAt, '2026-01-20');
});

test('Reset zoom stays paused on the last frame', t => {
  const { state, timeline } = timelineFixture(t);
  state.tlIn = 0.2; state.tlOut = 0.8;
  timeline.zoomSelection();
  assert.equal(state.tlLive, false);
  timeline.clearTrim();
  assert.equal(state.tlLive, false);
  assert.equal(state.factories.length, 2);
});

for (const tagged of [true, false]) {
  test(`${tagged ? 'release' : 'Last week'} returns to the selected named checkout when repository IDs repeat`, t => {
    const { state, source, push, timeline } = timelineFixture(t);
    const selected = { ...factory, factory: 'checkout-b', repoRoot: '/checkouts/b',
      settlement: tagged ? factory.settlement : { historyComplete: true },
    };
    const sibling = { ...selected, factory: 'checkout-a', repoRoot: '/checkouts/a' };
    const other = source.factories![0];
    push.onStatus!({ ...source, factories: [other, sibling, selected] });
    timeline.replayRelease(townIdOf(state.factories[2]));
    assert.equal(state.factories[0].factory, 'checkout-b');
    timeline.resetRange();
    assert.equal(state.focusTownId, townIdOf(state.factories[2]), 'the first checkout with the same ID is not the selected checkout');
    timeline.replayRelease(townIdOf(state.factories[2]));
    push.onStatus!({ ...source, factories: [sibling, selected, other] });
    timeline.resetRange();
    assert.equal(state.focusTownId, townIdOf(state.factories[1]), 'checkout identity survives live snapshot reordering too');
    assert.equal(factoryById(state.factories, state.focusTownId).repoRoot, '/checkouts/b');
  });
}


for (const kind of ['discovered repository', 'factory'] as const) {
  for (const repoId of ['selected-id', undefined]) {
    // A factory's legacy identity is its name, which the factory-with-repoId case already checks.
    if (kind === 'factory' && !repoId) continue;
    test(`tagged release keeps ${kind} identity and inspection with ${repoId ? 'repoId' : 'legacy binding'}`, t => {
      const { state, source, push, timeline } = timelineFixture(t);
      const selected: Factory = { ...factory, repoId,
        ...(kind === 'factory' ? { kind: 'factory' } : { kind: 'repo', auto: true }),
        lanes: [{ lane: 'live-only', state: 'running' }],
      };
      const other = source.factories[0];
      push.onStatus!({ ...source, factories: [other, selected] });
      const townId = townIdOf(selected);
      state.inspect = { kind: 'factory', townId };
      state.focusTownId = townId;
      const assertSelected = () => {
        assert.equal(townIdOf(state.factories.find(f => f.factory === selected.factory)!), townId);
        assert.equal(state.focusTownId, townId);
        assert.equal(state.inspect?.townId, townId, 'release projection must not close the inspector');
      };
      timeline.replayRelease(townId);
      assertSelected();
      assert.equal(state.factories.length, 1);
      assert.equal(state.factories[0].settlement?.totalCommits, 2, 'release history stays pinned');
      assert.equal(state.factories[0].lanes, undefined, 'current runs stay out of the projected release');
      push.onStatus!({ ...source, factories: [selected, other] });
      assertSelected();
      timeline.resetRange();
      assertSelected();
      assert.equal(state.factories.length, 2);
      assert.equal(factoryById(state.factories, townId).lanes?.[0].lane, 'live-only');
    });
  }
}
