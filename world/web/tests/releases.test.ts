import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import type { Marker } from '../src/layers/markers/model';
import { bannerGround, isPrerelease, releaseText, type PlacedRelease } from '../src/layers/releases/model';
import { worldLayers } from '../src/layers/runtime';
import { buildWorld } from '../src/layout/world';
import { readSnapshot } from '../src/snapshot-contract';
import { applyStatusPayload } from '../src/snapshot-state';
import type { World } from '../src/world-types';
import { testState } from './state-fixture';

const t0 = Date.parse('2026-12-02T12:00:00Z');
const MIN = 60_000;
const tag = (label: string, at: number): Marker => ({
  id: `git-tag:/mill:${label}`, kind: 'release', repo: '/mill', at: new Date(at).toISOString(), label, severity: 'ok', source: 'git-tags',
});
const banners = (w: World) => (worldLayers(w).find(b => b.layer.id === 'releases')?.items ?? []) as PlacedRelease[];

// Breaks if tags go back to one flag each, if a banner shows a tag before its time, if canaries flash, or if a release
// reached as the replay stops (the closing hold) never highlights, or if a tool's flag stands at the banner's pole.
test('Git tags fly one banner per town, never ahead of the replay, and only stable releases flash', () => {
  const s = testState();
  applyStatusPayload(s, readSnapshot(JSON.parse(readFileSync(new URL('./fixtures/world-audit.json', import.meta.url), 'utf8'))));
  const DAY = 24 * 60 * MIN, late = t0 + 30 * DAY;
  const burst = Array.from({ length: 30 }, (_, i) => tag(`v19.0.${i}`, t0 + i * MIN));
  const canaries = [tag('v19.1.0-canary.0', t0 + 10 * DAY), tag('v19.1.0-canary.1', t0 + 10 * DAY + MIN)];
  // Tool markers fill the ring round the hall, where the banner's pole stands too.
  const tools: Marker[] = Array.from({ length: 8 }, (_, i) => ({ id: `deploy-${i}`, kind: 'release', repo: '/mill', at: new Date(t0).toISOString(), source: 'deploys.jsonl' }));
  s.markers = [...burst, ...canaries, tag('pkg@19.1.0', late), ...tools];
  s.tlPlaying = true;
  const at = (ms: number) => { s.tlClock = { kind: 'rate', atMs: ms, msPerS: 60 * MIN }; return banners(buildWorld(s, s.layoutCache, ms, ms)); };
  const early = at(t0 + 2 * MIN);
  assert.equal(early.length, 1);
  assert.ok(Date.parse(early[0].marker.at) <= t0 + 2 * MIN, 'the banner never shows a tag made after the replay moment');
  assert.notEqual(early[0].flash, null, 'a new stable release highlights');
  assert.deepEqual(at(t0 + 29 * MIN).map(b => [b.text, b.more]), [['v19.0.29', 29]], 'the newest tag of the burst wins');
  assert.equal(at(t0 + 40 * MIN)[0].flash, null, 'the highlight settles');
  const canary = at(t0 + 10 * DAY + 2 * MIN)[0];
  assert.equal(canary.marker.id, canaries[1].id);
  assert.equal(canary.flash, null, 'a canary burst never flashes');
  s.tlPlaying = false; s.tlRecording = true;
  const hold = (frame: number) => {
    s.tlClock = { kind: 'frames', frame, fps: 30, frameMs: [late - DAY, late - 1, late - 1, late - 1, ...Array(40).fill(late - 1)] };
    return banners(buildWorld(s, s.layoutCache, late, late))[0];
  };
  assert.notEqual(hold(4).flash, null, 'a release reached on the last moving frame highlights during the closing hold');
  assert.equal(hold(40).flash, null);
  const flagged = buildWorld(s, s.layoutCache, t0, t0);
  assert.deepEqual(flagged.markers!.map(m => m.marker.id).sort(), tools.map(m => m.id), 'tags never stand as flags; tool markers keep theirs');
  for (const f of flagged.markers!) for (const c of bannerGround(banners(flagged)[0])) assert.ok(Math.hypot(f.x - c.x, f.y - c.y) >= c.r, 'a tool flag never stands at the banner');
});

// Breaks if banner text shows the raw tag or loses the part that tells releases apart.
test('release text keeps the version and trims tag noise', () => {
  assert.equal(releaseText('v19.0.0'), 'v19.0');
  assert.equal(releaseText('v19.0.2'), 'v19.0.2');
  assert.equal(releaseText('release-2.1.0'), 'v2.1');
  assert.equal(releaseText('next@15.1.0-canary.3'), 'v15.1-canary.3');
  assert.equal(releaseText('2024-01-05'), '2024-01-05');
  assert.equal(isPrerelease('next@15.0.0'), false, 'a package named next is not a prerelease');
  assert.equal(isPrerelease('v1.2.0-rc.1'), true);
  assert.equal(isPrerelease('nightly-2026-12-01'), true);
});
