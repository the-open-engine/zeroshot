import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import test from 'node:test';
import { readSnapshot } from '../src/snapshot-contract';

const web = fileURLToPath(new URL('..', import.meta.url));
const run = (...args: string[]) => spawnSync(process.execPath, ['--import', 'tsx', 'src/world-cli.ts', ...args], {
  cwd: web, encoding: 'utf8', env: { ...process.env, INIT_CWD: web },
});

test('CLI emits parseable positions, reports violations with exit 1, and rejects bad input with exit 2', () => {
  const fixture = 'tests/fixtures/world-audit.json';
  const clean = run(fixture, '--steps', '3', '--json');
  assert.equal(clean.status, 0, clean.stderr);
  const output = JSON.parse(clean.stdout);
  assert.equal(output.steps.length, 3);
  assert.ok(output.steps[0].positions.length);
  assert.equal(output.summary.violations, 0);
  const dir = mkdtempSync(join(tmpdir(), 'world-audit-'));
  try {
    const snapshot = JSON.parse(readFileSync(join(web, fixture), 'utf8'));
    // Deliberately broken history changes ground without increasing the commit counter.
    snapshot.factories = [snapshot.factories[0]];
    const factory = snapshot.factories[0];
    snapshot.at = '2026-12-01T00:00:30Z';
    snapshot.externalAgentTimeline = [];
    factory.runTimeline = [];
    factory.queueTimeline = [];
    factory.settlement.timeline[1].total = 20;
    factory.settlement.timeline[1].at = '2026-12-01T00:00:20Z';
    factory.settlement.lastAt = factory.settlement.timeline[1].at;
    const path = join(dir, 'no-commit.json');
    writeFileSync(path, JSON.stringify(snapshot));
    // Bounds inside the history prove --from and --to reach the audit; omitted bounds are covered in
    // world-audit.test.ts.
    const start = '2026-12-01T00:00:05Z', end = factory.settlement.timeline[1].at;
    const broken = run(path, '--steps', '2', '--from', start, '--to', end, '--json');
    assert.equal(broken.status, 1, broken.stderr);
    const report = JSON.parse(broken.stdout);
    assert.ok(report.summary.violations > 0);
    assert.deepEqual(report.steps.map((step: { at: string }) => step.at),
      [new Date(start).toISOString(), new Date(end).toISOString()]);
  } finally { rmSync(dir, { recursive: true, force: true }); }
  const bad = run(fixture, '--steps', '1', '--json');
  assert.equal(bad.status, 2);
  assert.match(bad.stderr, /at least 2/);
  assert.equal(bad.stdout, '');
  // Every failure leaves through the same exit-2 handler, so the wrong-shape file is checked in process.
  assert.throws(() => readSnapshot({ ...JSON.parse(readFileSync(join(web, 'tests/fixtures/connection-rollup.json'), 'utf8')), schemaVersion: 1 }),
    /Expected a list of world targets/);
});
