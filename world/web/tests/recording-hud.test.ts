import assert from 'node:assert/strict';
import test from 'node:test';
import { datePanel, drawTimelapseHud, recordingCounters, recordingHudTokens, RECORDING_HUD_DEFAULTS } from '../src/recording-hud';
import { videoExclusionBoxes } from '../src/timelapse-hud';
import { SC_TOKENS } from '../src/skins/orbital-theme';
import { buildWorld } from '../src/layout/world';
import { townIdOf } from '../src/repository-bindings';
import { testState } from './state-fixture';
import type { ResolvedSkin } from '../src/skin-types';

test('the recorded progress rail stays fixed across dates and counter changes', () => {
  const state = testState();
  state.factories = [{ factory: 'demo', kind: 'repo', settlement: { totalLoc: 1234567, timeline: [
    { at: '2024-01-01', total: 1, totalLoc: 1 }, { at: '2024-09-29', total: 2, totalLoc: 1234567 },
  ] } }];
  state.focusTownId = townIdOf(state.factories[0]);
  state.tlLive = false;
  const cam = { ...state.cam, w: 640, h: 360 };
  const ctx = { measureText: (text: string) => ({ width: text.length * 8 }) } as unknown as CanvasRenderingContext2D;
  for (const counters of [false, true]) {
    state.recCounters = counters;
    state.tlEpochMs = new Date(2024, 0, 2).getTime();
    state.world = buildWorld(state, state.layoutCache);
    const start = datePanel(ctx, state, cam)!;
    state.tlEpochMs = Date.parse('2024-09-29');
    state.world = buildWorld(state, state.layoutCache);
    const end = datePanel(ctx, state, cam)!;
    assert.notEqual(start.dateStr, end.dateStr);
    if (counters) assert.notEqual(start.counters, end.counters);
    assert.deepEqual([end.hx, end.hw, end.sW], [start.hx, start.hw, start.sW]);
  }
});

// Every theme goes through the same token lookup. A non-default theme catches a HUD that ignores it.
test('the HUD records the theme surface, ink, border, accent and font with optional replay counters', () => {
  const tokens = SC_TOKENS;
  const state = testState();
  state.factories = [{ factory: 'demo', kind: 'repo', repoRoot: '/fixture/demo', folders: [{ name: 'src', loc: 2000 }], settlement: { totalLoc: 2000,
    timeline: [{ at: '2026-01-01', total: 1, totalLoc: 1000 }, { at: '2026-01-03', total: 2, totalLoc: 2000 }] } }];
  state.externalAgentTimeline = [{ id: 'worker', title: 'Work', attachedTo: 'demo', state: 'working', repoRoot: '/fixture/demo',
    startedMs: Date.parse('2026-01-01'), endedMs: Date.parse('2026-01-03'), spans: [[Date.parse('2026-01-01'), Date.parse('2026-01-03')]] }];
  state.activeSkin = { tokens } as unknown as ResolvedSkin;
  state.tlLive = false; state.tlFrac = .5;
  state.world = buildWorld(state, state.layoutCache);
  const paints: string[] = []; const texts: { text: string; ink: string; font: string }[] = [];
  const ctx = { fillStyle: '', strokeStyle: '', font: '', measureText: (text: string) => ({ width: text.length * 7 }),
    beginPath() {}, moveTo() {}, arcTo() {}, lineTo() {}, closePath() {},
    fill() { paints.push(this.fillStyle); }, stroke() { paints.push(this.strokeStyle); },
    fillText(text: string) { texts.push({ text, ink: this.fillStyle, font: this.font }); } };
  const cam = { ...state.cam, w: 1200, h: 800 };
  drawTimelapseHud(ctx as unknown as CanvasRenderingContext2D, state, cam);
  assert.ok(paints.includes(tokens.css['--surface']));
  assert.ok(paints.includes(tokens.css['--line-strong']));
  assert.ok(paints.includes(tokens.css['--accent']));
  assert.equal(texts[0].ink, tokens.css['--ink']);
  assert.ok(texts[0].font.includes(tokens.recording.hudFont));
  assert.equal(texts.length, 1, 'counters are off by default');
  const overlay = () => videoExclusionBoxes(ctx as unknown as CanvasRenderingContext2D, state, cam);
  const [date] = overlay();
  assert.ok(date.x + date.w / 2 < cam.w && date.y + date.h / 2 < cam.h);
  state.recCounters = true; drawTimelapseHud(ctx as unknown as CanvasRenderingContext2D, state, cam);
  assert.ok(overlay()[0].h > date.h, 'the label layout leaves room for counters');
  state.shot = { subjects: new Set(), gliding: false, placeLabel: 'Demo', hud: {
    date: false, counters: false, floaters: false, locator: false, place: true, openingCard: false, closingCard: false, watermark: '',
  } };
  const [place] = overlay();
  assert.ok(place.x < cam.w / 2 && place.y < cam.h / 2);
  state.shot.hud!.place = false;
  assert.deepEqual(overlay(), [], 'hidden video controls reserve no space');
  // Halfway between the commits the repo still has the first one's code.
  assert.match(texts.at(-1)!.text, /1 repo · 1 agent · 1,000 LOC/);
  assert.equal(texts.at(-1)!.ink, tokens.css['--muted']);
});

test('old and partial custom recording token sets inherit safe defaults without losing overrides', () => {
  assert.deepEqual(recordingHudTokens(), RECORDING_HUD_DEFAULTS);
  const custom = recordingHudTokens({ townBg: '#abc', hudInk: '#fff', hudFont: 'monospace' });
  assert.equal(custom.hudBg, RECORDING_HUD_DEFAULTS.hudBg);
  assert.equal(custom.hudInk, '#fff'); assert.equal(custom.hudFont, 'monospace');
});

test('producer-shaped expeditions without crew count active workers in live and replay frames', () => {
  const state = testState();
  const start = Date.parse('2026-01-01'), end = Date.parse('2026-01-03');
  state.factories = [{ factory: 'demo', kind: 'repo', folders: [{ name: 'src', loc: 2000 }],
    settlement: { totalLoc: 2000, timeline: [{ at: '2026-01-01', total: 1, totalLoc: 1000 }, { at: '2026-01-03', total: 2, totalLoc: 2000 }] } }];
  const expedition = { run: 'running-job', title: 'Implementation', attachedTo: 'demo', started: '2026-01-01',
    startedMs: start, endedMs: end, step: 'implement', stepStarted: '2026-01-01',
    executions: [{ execution: 'worker-1', step: 'implement', started: '2026-01-01' }] };
  state.expeditions = [expedition];
  state.expeditionTimeline = [{ ...expedition, steps: [['implement', start, end]] }];
  state.tlLive = false; state.tlFrac = .5;
  state.world = buildWorld(state, state.layoutCache);
  assert.equal(state.world.compounds[0].exps[0].e.run, 'running-job');
  assert.equal(state.world.compounds[0].exps[0].e.crew, undefined);
  assert.equal(recordingCounters(state), '1 repo · 1 agent · 1,000 LOC');
  // A later live snapshot may have more workers than were active at the replay epoch.
  expedition.executions.push({ execution: 'worker-2', step: 'verify', started: '2026-01-02' });
  state.world = buildWorld(state, state.layoutCache);
  assert.equal(recordingCounters(state), '1 repo · 1 agent · 1,000 LOC');
  state.tlLive = true; state.world = buildWorld(state, state.layoutCache);
  assert.equal(recordingCounters(state), '1 repo · 2 agents · 2,000 LOC');
  state.tlLive = false; state.tlFrac = 1; state.world = buildWorld(state, state.layoutCache);
  assert.equal(recordingCounters(state), '1 repo · 0 agents · 2,000 LOC');
});
