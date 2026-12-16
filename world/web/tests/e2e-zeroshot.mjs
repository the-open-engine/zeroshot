// Verify the public command against real Git checkouts, without a global World installation.
import assert from 'node:assert/strict';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve, toNamespacedPath } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';

// Run discovery and adapter regressions before both full replay and platform smoke paths.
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
    '--lib',
    '--',
    'render::remote::forge::tests',
    'world::entries::tests',
    'traces::factory::tests',
    'traces::operations::tests',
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
  GIT_CONFIG_NOSYSTEM: '1',
  GIT_CONFIG_GLOBAL: join(home, '.gitconfig'),
};

function checkout(name, base = workspace) {
  const cwd = join(base, name);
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

function transcriptHome(name, cwd, file) {
  cwd = toNamespacedPath(cwd);
  const home = join(root, name);
  const transcripts = join(home, '.claude', 'projects', cwd.replace(/[^a-zA-Z0-9]/g, '-'));
  mkdirSync(transcripts, { recursive: true });
  const timestamp = new Date(Date.now() - 3600000).toISOString();
  const rows = [{ type: 'user', cwd, timestamp, message: { content: 'Inspect repository' } }];
  if (file) {
    rows.push({
      type: 'assistant',
      cwd,
      timestamp,
      message: {
        content: [
          {
            type: 'tool_use',
            name: 'Edit',
            input: { file_path: file, old_string: '1', new_string: '2' },
          },
        ],
      },
    });
  }
  writeFileSync(
    join(transcripts, 'session.jsonl'),
    rows.map((r) => JSON.stringify(r)).join('\n') + '\n'
  );
  return {
    HOME: home,
    USERPROFILE: home,
    XDG_CONFIG_HOME: join(home, '.config'),
    XDG_CACHE_HOME: join(home, '.cache'),
    ZEROSHOT_HOME: join(home, '.zeroshot'),
    PI_CODING_AGENT_SESSION_DIR: '',
  };
}

function verifySettlements(factories) {
  for (const entry of factories) {
    if (entry.kind === 'factory' && !entry.settlement) continue;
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
          assert.equal(
            snapshot.runDiscovery.state,
            'ready',
            'Local runs must be read with ZEROSHOT_BIN unavailable'
          );
          assert.deepEqual(snapshot.factories.map((f) => f.factory).sort(), expected);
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
          if (process.platform === 'win32') {
            const id = encodeURIComponent(snapshot.factories[0].repoId);
            const imports = await (await fetch(url + '/api/imports?repoId=' + id)).json();
            assert.match(imports.unavailable, /folders/i);
          }
          assert.equal(snapshot.externalAgentTimeline?.length ?? 0, sessions);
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

async function verify() {
  const first = checkout('alpha');
  // Exercise both launchers' shared feed resolution through the embedded command
  // on every platform, including the smoke path.
  const agentFeed = join(root, 'agents.json');
  writeFileSync(
    agentFeed,
    JSON.stringify({
      version: 1,
      harnesses: [
        {
          harness: 'custom',
          label: 'Custom agent',
          harnessStyle: {
            name: 'Custom',
            color: '#123456',
            cloak: '#234567',
            glow: '#345678',
          },
        },
        { harness: 'label-only', label: 'Named provider' },
      ],
      agents: [
        {
          id: 'remote:one',
          title: 'Remote work',
          harness: 'custom',
          attachedTo: 'alpha',
          cwd: '/no/local/checkout',
          state: 'working',
          providerAgent: true,
        },
        { id: 'remote:two', title: 'Named work', harness: 'label-only', attachedTo: 'alpha' },
      ],
    })
  );
  const supplied = await launch(first, ['--agent-feed', agentFeed], ['alpha']);
  assert.equal(supplied.externalAgents[0].attachedTo, 'alpha');
  assert.equal(supplied.externalAgents[0].cwd, '/no/local/checkout');
  assert.equal(supplied.externalAgents[0].providerAgent, true);
  assert.equal(supplied.externalAgents[0].harnessStyle.color, '#123456');
  assert.equal(supplied.externalAgents[1].label, 'Named provider');
  assert.equal(supplied.harnesses.find((h) => h.id === 'label-only').style.color, '#5f7285');
  const ambient = await launch(first, [], ['alpha'], 0, { ZEROSHOT_WORLD_AGENT_FEED: agentFeed });
  assert.deepEqual(ambient.externalAgents, supplied.externalAgents);
  const promotionHome = join(root, 'promotion-home');
  const emptyWorkspace = join(root, 'empty-workspace');
  mkdirSync(emptyWorkspace);
  for (const [parent, days] of [
    ['a', 2],
    ['b', 1],
  ]) {
    const cwd = checkout(parent + '/app');
    const transcripts = join(promotionHome, '.claude', 'projects', parent);
    mkdirSync(transcripts, { recursive: true });
    writeFileSync(
      join(transcripts, 'session-' + parent + '.jsonl'),
      JSON.stringify({
        type: 'user',
        cwd,
        timestamp: new Date(Date.now() - days * 86400000).toISOString(),
        message: { content: parent },
      }) + '\n'
    );
  }
  const promoted = await launch(
    emptyWorkspace,
    ['--all', '--include-agents'],
    ['app', 'b/app'],
    2,
    {
      HOME: promotionHome,
      USERPROFILE: promotionHome,
      XDG_CONFIG_HOME: join(promotionHome, '.config'),
      XDG_CACHE_HOME: join(promotionHome, '.cache'),
      ZEROSHOT_HOME: join(promotionHome, '.zeroshot'),
    }
  );
  assert.notEqual(
    promoted.externalAgentTimeline[0].attachedTo,
    promoted.externalAgentTimeline[1].attachedTo
  );
  for (const session of promoted.externalAgentTimeline) {
    const town = promoted.factories.find((t) => t.repoRoot === session.repoRoot);
    assert.equal(session.attachedTo, town.factory);
  }
  const routingWorkspace = join(root, 'routing-fixtures');
  const ranked = checkout('ranked', routingWorkspace);
  rmSync(join(ranked, 'src'), { recursive: true });
  for (const name of [
    ...Array.from({ length: 12 }, (_, i) => 'a' + String(i).padStart(2, '0')),
    'z_active',
  ]) {
    mkdirSync(join(ranked, name));
    writeFileSync(
      join(ranked, name, 'demo.js'),
      'console.log(1);\n'.repeat(name === 'z_active' ? 200 : 1)
    );
  }
  execFileSync('git', ['add', '-A'], { cwd: ranked, env });
  execFileSync(
    'git',
    [
      '-c',
      'user.name=Fixture',
      '-c',
      'user.email=fixture@example.invalid',
      'commit',
      '--amend',
      '--no-edit',
      '-q',
    ],
    { cwd: ranked, env }
  );
  const rankingEnv = transcriptHome('ranking-home', ranked, join(ranked, 'z_active', 'demo.js'));
  for (let read = 0; read < 2; read++) {
    const snapshot = await launch(ranked, ['--include-agents'], ['ranked'], 1, rankingEnv);
    assert.ok(snapshot.factories[0].folders.some((f) => f.name === 'z_active'));
    assert.equal(snapshot.externalAgentTimeline[0].attachedTo, snapshot.factories[0].factory);
    // The existing transcript file-path matcher supports POSIX paths.
    if (process.platform !== 'win32') {
      assert.equal(snapshot.externalAgentTimeline[0].folder, 'z_active');
      assert.ok(snapshot.externalAgentTimeline[0].workTrail.some((span) => span[1] === 'z_active'));
    }
  }
  const bare = join(routingWorkspace, 'archive.git');
  execFileSync('git', ['clone', '--bare', ranked, bare], { env, stdio: 'pipe' });
  const bareEnv = transcriptHome('bare-home', bare);
  let bareTown;
  for (let read = 0; read < 2; read++) {
    const snapshot = await launch(
      emptyWorkspace,
      ['--all', '--include-agents'],
      ['archive.git'],
      1,
      bareEnv
    );
    bareTown = snapshot.factories[0];
    assert.equal(bareTown.checkoutRoot, null);
    assert.ok(bareTown.folders.length > 0);
    assert.equal(snapshot.externalAgentTimeline[0].attachedTo, bareTown.factory);
  }
  const selected = await launch(bare, ['--include-agents'], ['archive.git'], 1, bareEnv);
  assert.deepEqual(bareTown.settlement, selected.factories[0].settlement);
  assert.deepEqual(bareTown.folders, selected.factories[0].folders);
  if (process.argv[3] === '--smoke') {
    await launch(join(first, 'src'), [], ['alpha']);
    return;
  }
  const second = checkout('beta');
  const archive = join(home, '.claude', 'projects', first.replace(/[^a-z0-9]/gi, '-'));
  mkdirSync(archive, { recursive: true });
  writeFileSync(
    join(archive, 'recording.jsonl'),
    JSON.stringify({
      type: 'user',
      cwd: first,
      timestamp: new Date().toISOString(),
      message: { content: 'Change the fixture' },
    }) + '\n'
  );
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
