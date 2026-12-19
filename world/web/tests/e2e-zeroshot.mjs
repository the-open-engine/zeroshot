// Verify the public command against real Git checkouts, without a global World installation.
import assert from 'node:assert/strict';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';

// Run discovery and adapter regressions before both full replay and platform smoke paths.
execFileSync(
  process.execPath,
  ['--import', 'tsx', '--test', 'tests/run-details.test.ts', 'tests/live-replay.test.ts', 'tests/world-read.test.ts'],
  {
    cwd: resolve(import.meta.dirname, '..'),
    stdio: 'inherit',
  }
);

execFileSync(
  'cargo',
  [
    'test',
    '--locked',
    '--manifest-path',
    'world/Cargo.toml',
    '--target-dir',
    'target',
    '-p',
    'zeroshot-world-core',
    '-p',
    'zeroshot-world-contract',
    '--',
    'replacement_changes_reject_null_and_preserve_omission',
    'detail_pages_match_entity_keys_independently_of_additive_metadata',
    'projection_preserves_authorized_session_activity_timestamps',
    'common::seeded_threads_are_readable_with_bundled_sqlite',
    'common::transcript_fixture_preserves_rows_and_recorded_modified_time',
    'agents::feed::tests',
    'agents::supplied::tests',
    'agents::routing::tests::parsing_windows_tool_paths_retains_drive_and_verbatim_paths',
    'external_agents_tests',
    'feeds::run_feed::tests',
    'feeds::run_details::tests',
    'render::remote::forge::tests',
    'world::targets::tests',
    'world::snapshot::tests::publishes_repository_while_run_listing_is_blocked',
    'world::identity::tests',
    'world::identity::conflicts_tests',
    'relations_tests::repository_identity',
    'workspace_identity_tests',
  ],
  { cwd: resolve(import.meta.dirname, '../../..'), stdio: 'inherit' }
);

execFileSync(
  'cargo',
  [
    'test',
    '--locked',
    '-p',
    'zeroshot',
    '--bin',
    'zeroshot',
    '--features',
    'world',
    '--',
    'world_',
  ],
  { cwd: resolve(import.meta.dirname, '../../..'), stdio: 'inherit' }
);

const binary = resolve(process.argv[2]);
const root = realpathSync(mkdtempSync(join(tmpdir(), 'world-test-')));
const home = join(root, 'home');
const workspace = join(root, 'workspace');
const env = {
  ...process.env,
  HOME: home,
  USERPROFILE: home,
  XDG_CONFIG_HOME: join(home, '.config'),
  XDG_CACHE_HOME: join(home, '.cache'),
  ZEROSHOT_HOME: join(home, '.zeroshot'),
  ZEROSHOT_BIN: join(home, 'missing'),
  ZEROSHOT_WORLD_AGENT_FEED: '',
  GIT_CONFIG_NOSYSTEM: '1',
  GIT_CONFIG_GLOBAL: join(home, '.gitconfig'),
};

function checkout(name) {
  const cwd = join(workspace, name);
  mkdirSync(join(cwd, 'src'), { recursive: true });
  const git = (...args) => execFileSync('git', args, { cwd, env, stdio: 'pipe' });
  git('init', '-q', '-b', 'main');
  // Later commits can have older or identical author dates after a rebase.
  for (const version of [1, 2, 3]) {
    writeFileSync(join(cwd, 'src', 'demo.js'), 'export const version = ' + version + ';\n');
    git('add', 'src');
    git(
      '-c',
      'user.name=Fixture',
      '-c',
      'user.email=fixture@example.invalid',
      'commit',
      '--date=' + (version === 1 ? '2025-01-03' : '2025-01-01') + 'T12:00:00Z',
      '-qm',
      'Change ' + version
    );
  }
  return cwd;
}

function verifySettlements(factories) {
  for (const entry of factories) {
    if (entry.kind === 'factory' && !entry.settlement) continue;
    if (entry.kind === 'repo' && !entry.repoRoot && !entry.checkoutRoot) {
      assert.equal(entry.settlement, undefined);
      continue;
    }
    const { settlement } = entry;
    assert.equal(settlement.totalCommits, 3);
    const frames = settlement.timeline;
    assert.deepEqual(
      frames.map((f) => f.total),
      [1, 2, 3]
    );
    assert.ok(
      frames.every((f, i) => !i || Date.parse(f.at) > Date.parse(frames[i - 1].at)),
      'Every frame must be reachable even after a rebase'
    );
  }
}

async function launch(cwd, args, expected, sessions = 0, extraEnv = {}) {
  const proc = spawn(binary, ['world', '--no-open', '--port', '0', ...args], {
    cwd,
    env: { ...env, ...extraEnv },
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  const exited = once(proc, 'close');
  let output = '',
    errors = '';
  proc.stdout.on('data', (chunk) => {
    output += chunk;
  });
  proc.stderr.on('data', (chunk) => {
    errors += chunk;
  });
  try {
    const deadline = Date.now() + 30000;
    while (Date.now() < deadline) {
      assert.equal(proc.exitCode, null, errors);
      const url = output.match(/http:\/\/127\.0\.0\.1:\d+/)?.[0];
      if (url) {
        const response = await fetch(url + '/status.json', { signal: AbortSignal.timeout(5000) });
        const snapshot = await response.json();
        if (!snapshot.loading && !snapshot.hydrating && !snapshot.startupPreview) {
          if (expected) assert.deepEqual(snapshot.factories.map((f) => f.factory).sort(), expected);
          const targets = await (await fetch(url + '/api/targets')).json();
          assert.equal(targets.editable, args.includes('--all'));
          const suggestions = await fetch(url + '/api/targets/suggest');
          if (targets.editable) {
            assert.equal(suggestions.status, 200);
          } else {
            assert.equal(suggestions.status, 403, 'A scoped replay must not suggest sibling repos');
            assert.equal(targets.canBrowse, false);
          }
          verifySettlements(snapshot.factories);
          if (process.platform === 'win32' && snapshot.factories[0]?.checkoutRoot) {
            const id = encodeURIComponent(snapshot.factories[0].repoId);
            const imports = await (await fetch(url + '/api/imports?repoId=' + id)).json();
            assert.match(imports.unavailable, /folders/i);
          }
          assert.equal(snapshot.externalAgentTimeline?.length ?? 0, sessions);
          if (args.includes('--include-agents')) {
            const local = snapshot.externalAgentTimeline.find(
              (s) => s.title === 'Change the fixture'
            );
            assert.ok(local, 'The opted-in local transcript must appear alongside supplied feeds');
            assert.equal(local.checkoutRoot, snapshot.factories[0].checkoutRoot);
          }
          assert.equal((await fetch(url + '/api/chat/capabilities')).status, 404);
          assert.match(await (await fetch(url)).text(), /<canvas/);
          console.log('Replay OK', expected, sessions, 'external sessions');
          return snapshot;
        }
      }
      await delay(50);
    }
    assert.fail('Player did not become ready. ' + output + errors);
  } finally {
    proc.kill('SIGTERM');
    const timer = setTimeout(() => proc.kill('SIGKILL'), 5000);
    const [code] = await exited;
    clearTimeout(timer);
    if (process.platform !== 'win32') assert.equal(code, 0, errors);
  }
}

function verifyRender(first, second, feedPath) {
  const cwd = join(first, 'src');
  const render = (args, options = {}) =>
    spawnSync(binary, ['world', 'render', ...args], {
      cwd,
      env: { ...env, ZEROSHOT_WORLD_FACTORY_FEED: feedPath },
      encoding: 'utf8',
      timeout: 60_000,
      ...options,
    });
  const invalid = render(['--chrome', join(root, 'missing')]);
  assert.equal(invalid.status, 1);
  assert.match(invalid.stderr, /Chrome binary not found/);
  for (const args of [
    ['--all'],
    ['--target', 'remote'],
    ['--include-agents'],
    ['--skin', 'script.js'],
    ['--duration', '1', '--fps', '1'],
    ['-o', 'file.txt'],
  ]) {
    assert.equal(render(args).status, 1, args.join(' '));
  }
  // A workspace root must never trigger discovery, even when the environment supplies a feed.
  assert.match(render([], { cwd: workspace }).stderr, /No Git repository/);
  // A file with the built-in theme's name must not be treated as custom JavaScript.
  writeFileSync(join(cwd, 'blueprint'), 'throw new Error("untrusted local file")');
  const settings = ['--size', '640x640', '--fps', '6', '--duration', '2'];
  const output = join(cwd, 'replay.mp4');
  const result = render(settings);
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout.trim(), 'replay.mp4');
  const movie = readFileSync(output);
  assert.equal(movie.toString('ascii', 4, 8), 'ftyp');
  assert.ok(movie.includes('avc1') && movie.includes('mdat'), 'Expected H.264 video');
  assert.match(render([]).stderr, /already exists/);
  assert.deepEqual(readFileSync(output), movie);
  const multi = render([first, second, ...settings, '-o', 'both.mp4']);
  assert.equal(multi.status, 0, multi.stderr);
  assert.ok(readFileSync(join(cwd, 'both.mp4')).includes('avc1'));
  console.log('Rendered single and multi-repository MP4s');
}

function scopedWorkspaces(template, scenario) {
  const views = ['one', 'two'].map((scope) => ({
    ...structuredClone(template),
    scope: { id: scope, sources: ['provider', 'alias'] },
    repositories: [{ id: { source: 'provider', id: 'repo' }, label: scope }],
    runs: [
      {
        id: { source: 'provider', id: 'shared' },
        repository: { source: 'provider', id: 'repo' },
      },
    ],
  }));
  if (scenario === 'missing-owner' || scenario.endsWith('repository')) views[1].repositories = [];
  if (scenario === 'aliased-repository' || scenario === 'chained-repository') {
    views[1].runs[0].repository = { source: 'alias', id: 'old' };
    views[1].aliases = [
      {
        kind: 'repository',
        alias: { source: 'alias', id: 'old' },
        canonical: { source: 'provider', id: 'repo' },
      },
    ];
  }
  if (scenario === 'chained-repository') {
    views[1].aliases[0].canonical = { source: 'alias', id: 'middle' };
    views[1].aliases.push({
      kind: 'repository',
      alias: { source: 'alias', id: 'middle' },
      canonical: { source: 'provider', id: 'repo' },
    });
  }
  if (scenario === 'conflicting-run')
    views[1].runs.push({
      id: { source: 'provider', id: 'shared' },
      repository: { source: 'provider', id: 'missing' },
    });
  if (scenario === 'session-repository') {
    views[1].runs = [];
    views[1].sessions = [
      { id: { source: 'provider', id: 'claim' }, repository: { source: 'provider', id: 'repo' } },
    ];
  }
  if (scenario === 'execution-run') {
    views[1].runs = [];
    views[1].executions = [
      {
        id: { source: 'provider', id: 'claim' },
        run: { source: 'provider', id: 'shared' },
        node: 'worker',
      },
    ];
  }
  return views;
}

async function verifyIndependentAgentHistory() {
  mkdirSync(workspace, { recursive: true });
  const historyFeed = join(root, 'history-agents.json');
  const from = Date.parse('2026-12-08T10:00:00Z');
  const period = 30 * 60_000;
  const earlier = {
    id: 'independent',
    title: 'Earlier work',
    spans: [[from, from + period]],
    fileTrail: [[from + 1000, 'docs/guide.md']],
    workTrail: [[from + 1000, 'docs']],
  };
  writeFileSync(historyFeed, JSON.stringify({ version: 1, timeline: [earlier] }));
  const history = await launch(workspace, ['--agent-feed', historyFeed], [], 1);
  assert.equal(history.externalAgents.length, 0);
  assert.equal(history.externalAgentTimeline[0].startedMs, from);
  assert.equal(history.externalAgentTimeline[0].endedMs, from + period);
  const current = {
    id: 'independent',
    title: 'Current work',
    spans: [[from + period, from + 2 * period]],
    fileTrail: [[from + period + 1000, 'src/main.rs']],
    workTrail: [[from + period + 1000, 'src']],
  };
  writeFileSync(
    historyFeed,
    JSON.stringify({ version: 1, timeline: [earlier, earlier], agents: [current] })
  );
  const merged = await launch(workspace, ['--agent-feed', historyFeed], [], 1);
  for (const field of ['externalAgents', 'externalAgentTimeline']) {
    assert.deepEqual(merged[field][0].fileTrail, [...earlier.fileTrail, ...current.fileTrail]);
    assert.deepEqual(merged[field][0].workTrail, [...earlier.workTrail, ...current.workTrail]);
  }
}

async function verify() {
  await verifyIndependentAgentHistory();
  const first = checkout('alpha');
  const agentFeed = join(root, 'agents.json');
  const secondAgentFeed = join(root, 'other-agents.json');
  const ambientAgentFeed = join(root, 'ambient-agents.json');
  writeFileSync(
    agentFeed,
    JSON.stringify({
      version: 1,
      agents: [{ id: 'shared', title: 'Provider live', attachedTo: 'alpha' }],
      timeline: [{ id: 'shared', title: 'Provider history', attachedTo: 'alpha' }],
    })
  );
  writeFileSync(
    secondAgentFeed,
    JSON.stringify({
      version: 1,
      timeline: [
        { id: 'shared', title: 'Another provider', attachedTo: 'alpha' },
        { id: 'standalone', title: 'Standalone' },
      ],
    })
  );
  writeFileSync(
    ambientAgentFeed,
    JSON.stringify({ version: 1, timeline: [{ id: 'ambient', title: 'Environment provider' }] })
  );
  // Use Rust's canonical spelling, including Windows short-name expansion and namespace prefix.
  const baseline = await launch(first, [], ['alpha']);
  const transcriptRoot = baseline.factories[0].repoRoot;
  const privateArchive = join(
    home,
    '.claude',
    'projects',
    transcriptRoot.replace(/[^a-z0-9]/gi, '-')
  );
  mkdirSync(privateArchive, { recursive: true });
  writeFileSync(
    join(privateArchive, 'recording.jsonl'),
    JSON.stringify({
      type: 'user',
      cwd: transcriptRoot,
      timestamp: new Date().toISOString(),
      message: { content: 'Change the fixture' },
    }) + '\n'
  );
  await launch(first, ['--agent-feed', agentFeed, '--agent-feed', secondAgentFeed], ['alpha'], 3, {
    ZEROSHOT_WORLD_AGENT_FEED: ambientAgentFeed,
  });
  await launch(first, [], ['alpha'], 1, { ZEROSHOT_WORLD_AGENT_FEED: ambientAgentFeed });
  await launch(first, ['--include-agents', '--agent-feed', agentFeed], ['alpha'], 2);
  await launch(first, [], ['alpha']);
  const runFeed = join(root, 'remote-runs.json');
  const runAgentFeed = join(root, 'run-agents.json');
  writeFileSync(
    runFeed,
    JSON.stringify({
      version: 1,
      factories: [
        {
          name: 'remote',
          repoId: 'remote-repo',
          runTimeline: [{ id: 'remote-run', title: 'Remote run', state: 'running' }],
        },
      ],
      runs: [
        {
          runId: 'remote-run',
          attachedTo: 'remote',
          repoId: 'remote-repo',
          title: 'Remote run',
          status: { phase: 'running' },
        },
      ],
    })
  );
  const session = { id: 'agent', title: 'Remote session', attachedTo: 'remote-run' };
  writeFileSync(
    runAgentFeed,
    JSON.stringify({ version: 1, agents: [session], timeline: [session] })
  );
  const remote = await launch(
    workspace,
    ['--factory-feed', runFeed, '--agent-feed', runAgentFeed],
    ['remote'],
    1
  );
  assert.equal(remote.expeditionTimeline[0].origin.id, 'remote-run');
  assert.notEqual(remote.expeditionTimeline[0].run, 'remote-run');
  for (const field of ['externalAgents', 'externalAgentTimeline']) {
    assert.equal(remote[field].length, 1);
    assert.equal(remote[field][0].attachedTo, 'remote');
    assert.equal(remote[field][0].repoId, 'remote-repo');
    assert.equal(remote[field][0].checkoutRoot, null);
  }
  const nativeFeed = join(root, 'native-runs.json');
  const nativeAgentFeed = join(root, 'native-agents.json');
  writeFileSync(
    nativeFeed,
    JSON.stringify({
      version: 1,
      factories: [],
      workspaces: [
        {
          scope: { id: 'authorized', sources: ['provider', 'other'] },
          factories: [],
          eligibility: [],
          graphs: [],
          executions: [],
          sessions: [],
          artifacts: [],
          work: [],
          repositoryRelations: [],
          aliases: [],
          repositories: [
            { id: { source: 'provider', id: 'repo' }, label: 'Remote' },
            { id: { source: 'other', id: 'repo' }, label: 'Other' },
          ],
          runs: [
            {
              id: { source: 'provider', id: 'native-run' },
              repository: { source: 'provider', id: 'repo' },
            },
            {
              id: { source: 'provider', id: 'shared' },
              repository: { source: 'provider', id: 'repo' },
            },
            { id: { source: 'other', id: 'shared' }, repository: { source: 'other', id: 'repo' } },
          ],
        },
      ],
    })
  );
  const nativeSessions = [
    { id: 'unique', title: 'Native run alias', attachedTo: 'native-run' },
    { id: 'scoped', title: 'Scoped run', run: { source: 'provider', id: 'native-run' } },
    { id: 'ambiguous', title: 'Reused ID', attachedTo: 'shared' },
  ];
  writeFileSync(
    nativeAgentFeed,
    JSON.stringify({ version: 1, agents: nativeSessions, timeline: nativeSessions })
  );
  const native = await launch(
    workspace,
    ['--factory-feed', nativeFeed, '--agent-feed', nativeAgentFeed],
    null,
    3
  );
  assert.deepEqual(native.factories.map((r) => r.displayName).sort(), ['Other', 'Remote']);
  const nativeRepo = native.factories.find((r) => r.displayName === 'Remote');
  assert.ok(native.expeditionTimeline.every((r) => r.run !== 'native-run' && !r.origin));
  const verifyNativeSessions = (snapshot) => {
    for (const field of ['externalAgents', 'externalAgentTimeline']) {
      assert.equal(snapshot[field].length, 3);
      for (const row of snapshot[field]) {
        if (row.sessionId === 'ambiguous') {
          assert.equal(row.attachedTo, undefined);
          assert.equal(row.repoId, undefined);
        } else {
          assert.equal(row.attachedTo, nativeRepo.factory);
          assert.equal(row.repoId, nativeRepo.repoId);
        }
        assert.equal(row.checkoutRoot, null);
      }
    }
  };
  verifyNativeSessions(native);
  for (const scenario of ['missing-owner', 'conflicting-run']) {
    const partial = structuredClone(native.workspaces[0]);
    if (scenario === 'missing-owner') {
      partial.repositories = partial.repositories.filter((r) => r.id.source !== 'other');
    } else {
      const conflict = structuredClone(partial.runs.find((r) => r.id.source === 'other'));
      conflict.repository = { source: 'provider', id: 'repo' };
      partial.runs.push(conflict);
    }
    for (let order = 0; order < 2; order++) {
      writeFileSync(
        nativeFeed,
        JSON.stringify({ version: 1, factories: [], workspaces: [partial] })
      );
      verifyNativeSessions(
        await launch(
          workspace,
          ['--factory-feed', nativeFeed, '--agent-feed', nativeAgentFeed],
          null,
          3
        )
      );
      partial.runs.reverse();
      partial.repositories.reverse();
    }
  }
  const scopedSessions = [
    { id: 'unscoped', title: 'Unscoped run', run: { source: 'provider', id: 'shared' } },
    { id: 'one', title: 'Selected scope', scope: 'one', run: { source: 'provider', id: 'shared' } },
    { id: 'two', title: 'Other scope', scope: 'two', run: { source: 'provider', id: 'shared' } },
  ];
  for (const scenario of [
    'available',
    'missing-owner',
    'conflicting-run',
    'missing-repository',
    'aliased-repository',
    'chained-repository',
    'session-repository',
    'execution-run',
  ]) {
    const repositoryLink = scenario.endsWith('repository');
    const sessions = structuredClone(scopedSessions);
    if (repositoryLink) {
      for (const row of sessions) {
        delete row.run;
        row.repository = { source: 'provider', id: 'repo' };
      }
    }
    if (scenario === 'execution-run')
      sessions.push({ id: 'alias', title: 'Unscoped alias', attachedTo: 'shared' });
    writeFileSync(
      nativeAgentFeed,
      JSON.stringify({ version: 1, agents: sessions, timeline: sessions })
    );
    const views = scopedWorkspaces(native.workspaces[0], scenario);
    for (let order = 0; order < 2; order++) {
      writeFileSync(nativeFeed, JSON.stringify({ version: 1, factories: [], workspaces: views }));
      const snapshot = await launch(
        workspace,
        ['--factory-feed', nativeFeed, '--agent-feed', nativeAgentFeed],
        null,
        sessions.length + Number(scenario === 'session-repository')
      );
      for (const field of ['externalAgents', 'externalAgentTimeline']) {
        for (const row of snapshot[field]) {
          const owner =
            row.sessionId === 'one' || (row.sessionId === 'two' && scenario === 'available')
              ? snapshot.factories.find((r) => r.displayName === row.sessionId)
              : undefined;
          assert.equal(row.attachedTo, owner?.factory);
          assert.equal(row.repoId, owner?.repoId);
          assert.equal(row.checkoutRoot ?? null, null);
        }
      }
      views.reverse();
    }
  }
  if (process.argv[3] === '--smoke') {
    await launch(join(first, 'src'), [], ['alpha']);
    return;
  }
  const second = checkout('beta');
  await launch(join(first, 'src'), [], ['alpha']);
  await launch(first, [second], ['beta']);
  await launch(workspace, ['--all'], ['alpha', 'beta']);
  const config = join(home, '.config');
  mkdirSync(join(config, 'zeroshot-world'), { recursive: true });
  writeFileSync(join(config, 'zeroshot-world', 'targets'), second + '\n');
  await launch(first, ['--all'], ['alpha', 'beta']);
  writeFileSync(join(config, 'zeroshot-world', 'targets'), '# Explicitly cleared\n');
  await launch(first, ['--all'], ['alpha']);
  const feedPath = join(root, 'platform-factories.json');
  writeFileSync(
    feedPath,
    JSON.stringify({
      version: 1,
      runs: [],
      factories: [
        {
          name: 'hosted-demo',
          workSource: 'schedule',
          webUrl: 'https://github.com/acme/hosted-demo',
        },
      ],
    })
  );
  await launch(workspace, ['--factory-feed', feedPath], ['hosted-demo']);
  await launch(workspace, [], ['hosted-demo'], 0, { ZEROSHOT_WORLD_FACTORY_FEED: feedPath });
  verifyRender(first, second, feedPath);
  await launch(first, ['--include-agents'], ['alpha'], 1);
  await launch(first, [], ['alpha']);
  for (const args of [[], ['--all', first], ['missing']]) {
    const result = spawnSync(binary, ['world', ...args], {
      cwd: workspace,
      env,
      encoding: 'utf8',
      timeout: 5000,
    });
    assert.equal(result.status, 1, result.stderr);
    assert.match(result.stderr, /Git repository|cannot be used with/);
  }
}

try {
  await verify();
} finally {
  rmSync(root, { recursive: true, force: true });
}
