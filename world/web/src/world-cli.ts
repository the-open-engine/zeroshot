/** Node-only entry point. All projection and comparison logic lives in DOM-free modules. */
import { readFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { parseArgs } from 'node:util';
import { once } from 'node:events';
import { readSnapshot } from './snapshot-contract.js';
import { auditWorld, type AuditStep } from './world-audit.js';

const usage = 'npm --prefix web run world -- <status.json> [--from <iso>] [--to <iso>] [--steps <n>] [--json]';

function isoTime(name: string, value: string | undefined) {
  if (value === undefined) return undefined;
  if (!/^\d{4}-\d\d-\d\dT\d\d:\d\d(?::\d\d(?:\.\d+)?)?(?:Z|[+-]\d\d:\d\d)$/.test(value) || !Number.isFinite(Date.parse(value))) {
    throw new Error(`${name} must be an ISO timestamp with a timezone`);
  }
  return Date.parse(value);
}

function describeStep(step: AuditStep) {
  const lines = [`${step.at}  ${step.moves.length} lasting moves`];
  for (const c of step.changes) {
    const change = JSON.stringify(c);
    const active = c.commits || c.folders.length || [c.sites, c.camp, c.carts, c.bench]
      .some(w => w.added.length || w.removed.length || w.moved.length || w.occupants && w.occupants[0] !== w.occupants[1]);
    if (active || step.moves.some(m => m.towns.includes(c.town))) lines.push(`  town ${change}`);
  }
  for (const m of step.moves) {
    lines.push(`  ${m.withoutCommit ? 'FAIL' : 'commit'} ${m.id} (${m.from.x}, ${m.from.y}) -> (${m.to.x}, ${m.to.y})`);
  }
  return lines.join('\n') + '\n';
}

async function write(text: string) {
  if (!process.stdout.write(text)) await once(process.stdout, 'drain');
}

function argumentsForAudit() {
  const { values, positionals } = parseArgs({ allowPositionals: true, options: {
    from: { type: 'string' }, to: { type: 'string' }, steps: { type: 'string' },
    json: { type: 'boolean' }, help: { type: 'boolean', short: 'h' },
  } });
  if (values.help) return null;
  if (positionals.length !== 1) throw new Error(usage);
  // npm executes inside web/, but file arguments belong to the invoking shell.
  const path = resolve(process.env.INIT_CWD ?? process.cwd(), positionals[0]);
  const options = { from: isoTime('--from', values.from), to: isoTime('--to', values.to),
    steps: values.steps === undefined ? undefined : Number(values.steps) };
  return { path, options, json: values.json };
}

async function main() {
  const args = argumentsForAudit();
  if (!args) { await write(usage + '\n'); return; }
  const { path, options, json } = args;
  const snapshot = readSnapshot(JSON.parse(await readFile(path, 'utf8')));
  let failures = 0, moves = 0, count = 0;
  const started = performance.now();
  for (const step of auditWorld(snapshot, options)) {
    if (json && !count) await write('{"steps":[');
    failures += step.moves.filter(m => m.withoutCommit).length;
    moves += step.moves.length;
    await write(json ? `${count ? ',' : ''}${JSON.stringify(step)}` : describeStep(step));
    count++;
  }
  const summary = { steps: count, lastingMoves: moves, violations: failures, elapsedMs: performance.now() - started };
  await write(json ? `],"summary":${JSON.stringify(summary)}}\n` : `${JSON.stringify(summary)}\n`);
  if (failures) process.exitCode = 1;
}

main().catch(error => {
  process.stderr.write(`world audit failed — ${error instanceof Error ? error.message : String(error)}\n`);
  process.exitCode = 2;
});
