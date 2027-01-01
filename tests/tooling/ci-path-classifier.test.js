'use strict';

const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { it } = require('node:test');
const yaml = require('js-yaml');

const { classifyPath, classifyPaths } = require('../../.github/ci-path-classifier');

const projectRoot = path.resolve(__dirname, '..', '..');
const classifierPath = path.join(projectRoot, '.github', 'ci-path-classifier.js');
const selections = (result) => {
  const { native, python, tooling, npm, docs } = result;
  return { native, python, tooling, npm, docs };
};

it('selects only lightweight checks for the root README', () => {
  const result = classifyPaths(['./README.md']);
  assert.equal(classifyPath('README.md'), 'readme');
  assert.deepEqual(selections(result), {
    native: false,
    python: false,
    tooling: false,
    npm: false,
    docs: false,
  });
  assert.equal(result.readme, true);
  assert.equal(result.readmeOnly, true);
});

it('never treats mixed changes or another README as root-README-only', () => {
  for (const pathname of [
    'zeroshot/src/main.rs',
    'tests/tooling/release-contract.test.js',
    'docs/concepts/targets.md',
    'npm/zeroshot/README.md',
    'sdks/python/README.md',
    'package-lock.json',
    '.opcore.json',
    '.github/workflows/opcore.yml',
    'unknown.file',
  ]) {
    const result = classifyPaths(['README.md', pathname]);
    assert.equal(result.readmeOnly, false, pathname);
    assert.equal(result.readme, true, pathname);
    const expected = classifyPaths([pathname]);
    assert.deepEqual(selections(result), selections(expected), pathname);
  }
  assert.equal(classifyPaths(['npm/zeroshot/README.md']).readmeOnly, false);
});

it('selects native checks and their established dependent lanes', () => {
  for (const pathname of [
    'zeroshot/src/main.rs',
    'crates/openengine-cluster-protocol/src/lib.rs',
    'Cargo.toml',
    'Cargo.lock',
    'rust-toolchain.toml',
    'clippy.toml',
    'ui/src/App.tsx',
    'ui/package-lock.json',
    '.dockerignore',
    'tests/tooling/smoke-ui.js',
    'tests/mcp/probe.sh',
    'scripts/test-hosted-runs-v5.py',
  ]) {
    assert.equal(classifyPath(pathname), 'native');
  }
  assert.deepEqual(selections(classifyPaths(['zeroshot/src/main.rs'])), {
    native: true,
    python: true,
    tooling: true,
    npm: false,
    docs: false,
  });
});

it('isolates World web changes and checks shared Rust inputs on every platform', () => {
  const metadata = classifyPaths(['world/README.md']);
  assert.equal(metadata.worldOnly, true);
  assert.equal(metadata.world, false);
  assert.equal(metadata.native, false);
  const web = ['world/web/src/app.ts', './world/web/src/map.css', 'world/web/tests/labels.test.ts'];
  for (const [paths, rust] of [
    [web, false],
    [['world/cli/src/main.rs'], true],
    [[...web, 'world/core/src/world/store.rs'], true],
    [['world/Cargo.lock'], true],
    [['world/docs/snapshot-v1.schema.json'], true],
    [['world/web/tests/fixtures/connection-rollup.json'], true],
    [['world/web/src/generated/snapshot.ts'], true],
    [['world/web/tests/e2e-zeroshot.mjs'], true],
  ]) {
    const result = classifyPaths(paths);
    assert.equal(result.world, true);
    assert.equal(result.worldRust, rust);
    assert.equal(result.worldOnly, true);
    assert.deepEqual(selections(result), {
      native: false,
      python: false,
      tooling: false,
      npm: false,
      docs: false,
    });
  }
});

it('keeps every other owner when the queue combines World with unrelated paths', () => {
  for (const other of [
    'Cargo.lock',
    'zeroshot/src/main.rs',
    'docs/index.md',
    'README.md',
    'sdks/python/README.md',
    'unknown.file',
  ]) {
    const mixed = classifyPaths(['world/web/src/map.css', other]);
    assert.equal(mixed.worldOnly, false, other);
    assert.equal(mixed.world, true, other);
    assert.equal(mixed.readmeOnly, false, other);
    assert.deepEqual(selections(mixed), selections(classifyPaths([other])), other);
  }
});

it('runs the stack manifest tooling test when the stack validator changes', () => {
  for (const pathname of [
    'zeroshot/src/native_v2_cli/execution/stacks.rs',
    'crates/openengine-cluster-protocol/src/native_v2_hosted/stack.rs',
  ]) {
    assert.equal(classifyPath(pathname), 'native', pathname);
    assert.equal(classifyPaths([pathname]).tooling, true, pathname);
  }
});

it('keeps npm-only changes out of native, Python, and docs checks', () => {
  assert.equal(classifyPath('npm/zeroshot/install.js'), 'npm');
  assert.deepEqual(selections(classifyPaths(['npm/zeroshot/install.js'])), {
    native: false,
    python: false,
    tooling: false,
    npm: true,
    docs: false,
  });
});

it('runs package generation checks for canonical remote skills and both client catalogs', () => {
  for (const name of ['zeroshot', 'zeroshot-plan', 'zeroshot-graph-design']) {
    assert.deepEqual(selections(classifyPaths([`npm/zeroshot/skills/${name}/SKILL.md`])), {
      native: false,
      python: false,
      tooling: true,
      npm: true,
      docs: false,
    });
  }
  for (const filename of [
    'plugins/metadata.json',
    'plugins/zeroshot-openai/.codex-plugin/plugin.json',
    'plugins/zeroshot-claude/.mcp.json',
    '.agents/plugins/marketplace.json',
    '.claude-plugin/marketplace.json',
  ]) {
    assert.deepEqual(
      selections(classifyPaths([filename])),
      {
        native: false,
        python: false,
        tooling: true,
        npm: false,
        docs: false,
      },
      filename
    );
  }
  const workflow = yaml.load(
    fs.readFileSync(path.join(projectRoot, '.github/workflows/ci.yml'), 'utf8')
  );
  const quick = workflow.jobs['quick-check'].steps;
  assert.equal(
    quick.find((step) => step.uses?.startsWith('actions/checkout@')).with['fetch-depth'],
    0
  );
  const gate = quick.find((step) => step.name === 'Check generated plugins and content versions');
  assert.equal(gate.env.PLUGIN_BASE_SHA, '${{ github.event.pull_request.base.sha }}');
  assert.equal(gate.run, 'node scripts/plugins.js check --base "$PLUGIN_BASE_SHA"');
  assert.ok(quick.some((step) => step.run?.includes('tests/tooling/plugins.test.js')));
});

it('keeps ordinary documentation changes in the strict docs lane', () => {
  for (const pathname of [
    'docs/concepts/targets.md',
    'tests/docs/check_built_seo.py',
    'tests/docs/render_metadata.py',
  ]) {
    assert.equal(classifyPath(pathname), 'docs', pathname);
    assert.deepEqual(
      selections(classifyPaths([pathname])),
      {
        native: false,
        python: false,
        tooling: false,
        npm: false,
        docs: true,
      },
      pathname
    );
  }
});

it('runs strict docs alongside direct Python SDK changes', () => {
  assert.equal(classifyPath('sdks/python/src/zeroshot/client.py'), 'python');
  assert.deepEqual(selections(classifyPaths(['sdks/python/src/zeroshot/client.py'])), {
    native: false,
    python: true,
    tooling: false,
    npm: false,
    docs: true,
  });
});

it('preserves explicit cross-lane ownership', () => {
  const cases = new Map([
    [
      '.github/workflows/release-python.yml',
      { native: false, python: true, tooling: true, npm: false, docs: true },
    ],
    [
      'distribution/zeroshot-targets.json',
      { native: true, python: true, tooling: true, npm: true, docs: false },
    ],
    [
      'scripts/distribution/artifacts.js',
      { native: true, python: true, tooling: true, npm: true, docs: false },
    ],
    ['docs/zeroshot-cli.md', { native: true, python: true, tooling: true, npm: false, docs: true }],
    [
      'docs/getting-started/install.md',
      { native: false, python: false, tooling: false, npm: false, docs: true },
    ],
    ['package-lock.json', { native: false, python: false, tooling: true, npm: true, docs: false }],
    [
      'npm/zeroshot/package.json',
      { native: false, python: false, tooling: false, npm: true, docs: true },
    ],
    [
      'npm/zeroshot/README.md',
      { native: false, python: false, tooling: false, npm: true, docs: true },
    ],
    [
      'npm/zeroshot/skills/zeroshot-plan/SKILL.md',
      { native: false, python: false, tooling: true, npm: true, docs: false },
    ],
    [
      'docs/guides/stacks.md',
      { native: false, python: false, tooling: true, npm: false, docs: true },
    ],
  ]);
  for (const [pathname, expected] of cases) {
    assert.deepEqual(selections(classifyPaths([pathname])), expected, pathname);
  }
});

it('runs every lane for release, CI, unknown, or unresolvable changes', () => {
  for (const paths of [
    ['.github/workflows/ci.yml'],
    ['.github/workflows/opcore.yml'],
    ['.github/select-ci-lanes.sh'],
    ['.github/workflows/release.yml'],
    ['new-surface/file'],
    [],
  ]) {
    assert.deepEqual(selections(classifyPaths(paths)), {
      native: true,
      python: true,
      tooling: true,
      npm: true,
      docs: true,
    });
    assert.equal(classifyPaths(paths).readme, true);
    assert.equal(classifyPaths(paths).readmeOnly, false);
  }
});

it('emits every GitHub output from null-delimited paths', () => {
  const result = spawnSync(process.execPath, [classifierPath], {
    cwd: projectRoot,
    encoding: 'utf8',
    input: 'npm/zeroshot/install.js\0docs/concepts/targets.md\0',
  });
  assert.equal(result.status, 0, result.stderr);
  assert.equal(
    result.stdout,
    'native=false\npython=false\ntooling=false\nworld=false\nworld_rust=false\nworld_only=false\nnpm=true\ndocs=true\nreadme=false\nreadme_only=false\n'
  );
});

it(
  'classifies real Git history and falls back to full checks when history is unavailable',
  {
    skip: process.platform === 'win32',
  },
  (t) => {
    const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'zeroshot-ci-paths-'));
    t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
    // Git hooks export checkout/index locations. Never carry those into the fixture.
    const environment = gitFixtureEnvironment();
    fs.mkdirSync(path.join(repo, '.github'));
    fs.copyFileSync(classifierPath, path.join(repo, '.github/ci-path-classifier.js'));
    const git = (...args) => {
      const result = spawnSync('git', args, { cwd: repo, encoding: 'utf8', env: environment });
      assert.equal(result.status, 0, result.stderr);
      return result.stdout.trim();
    };
    git('init');
    git('config', 'user.name', 'CI fixture');
    git('config', 'user.email', 'ci@example.invalid');
    git('config', 'core.hooksPath', '/dev/null');
    fs.writeFileSync(path.join(repo, 'README.md'), 'Before\n');
    git('add', 'README.md', '.github/ci-path-classifier.js');
    git('commit', '-m', 'initial');
    const base = git('rev-parse', 'HEAD');
    fs.writeFileSync(path.join(repo, 'README.md'), 'After\n');
    git('commit', '-am', 'readme');
    const head = git('rev-parse', 'HEAD');
    const select = (overrides = {}) => {
      const result = spawnSync('bash', [path.join(projectRoot, '.github/select-ci-lanes.sh')], {
        cwd: repo,
        encoding: 'utf8',
        env: {
          ...environment,
          EVENT_NAME: 'pull_request',
          BASE_SHA: base,
          HEAD_SHA: head,
          ...overrides,
        },
      });
      assert.equal(result.status, 0, result.stderr);
      return Object.fromEntries(
        result.stdout
          .trim()
          .split('\n')
          .map((line) => line.split('='))
      );
    };
    for (const event of ['pull_request', 'push', 'merge_group']) {
      assert.equal(select({ EVENT_NAME: event }).readme_only, 'true');
    }
    for (const overrides of [
      { EVENT_NAME: 'workflow_dispatch' },
      { BASE_SHA: '' },
      { BASE_SHA: '0'.repeat(40) },
      { BASE_SHA: 'missing' },
      { HEAD_SHA: 'missing' },
      { HEAD_SHA: base },
    ]) {
      const result = select(overrides);
      assert.equal(result.readme_only, 'false');
      assert.equal(result.world_only, 'false');
      for (const lane of [
        'native',
        'world',
        'world_rust',
        'python',
        'tooling',
        'npm',
        'docs',
        'readme',
      ]) {
        assert.equal(result[lane], 'true', JSON.stringify(overrides));
      }
    }
    fs.mkdirSync(path.join(repo, 'world/web'), { recursive: true });
    git('mv', 'README.md', 'world/web/index.html');
    git('commit', '-m', 'move into World');
    const moved = select({ BASE_SHA: head, HEAD_SHA: git('rev-parse', 'HEAD') });
    assert.equal(moved.world, 'true');
    assert.equal(moved.readme, 'true');
    assert.equal(moved.world_only, 'false');
    git('mv', 'world/web/index.html', 'unknown.file');
    git('commit', '-m', 'rename');
    const renamed = select({ BASE_SHA: head, HEAD_SHA: git('rev-parse', 'HEAD') });
    assert.equal(renamed.readme_only, 'false');
    assert.equal(renamed.native, 'true');
  }
);

it('makes README checks mandatory and gates heavy Opcore steps with the shared classifier', () => {
  const readWorkflow = (name) =>
    yaml.load(fs.readFileSync(path.join(projectRoot, '.github/workflows', name), 'utf8'));
  const ci = readWorkflow('ci.yml');
  const opcore = readWorkflow('opcore.yml');
  const readme = ci.jobs['readme-check'];
  assert.equal(readme.if, "needs.classify.outputs.readme == 'true'");
  assert.ok(ci.jobs.required.needs.includes('readme-check'));
  assert.equal(ci.jobs.required.steps[0].env.README_RESULT, '${{ needs.readme-check.result }}');
  const commands = readme.steps.map((step) => step.run ?? '').join('\n');
  assert.match(commands, /prettier --check README\.md/);
  assert.match(commands, /node --test tests\/tooling\/docs-agent-contract\.test\.js/);
  assert.doesNotMatch(commands, /cargo|protocol:check|distribution:check|npm test/);
  const select = (steps) => steps.find((step) => step.name === 'Select CI lanes');
  assert.deepEqual(select(opcore.jobs.check.steps), select(ci.jobs.classify.steps));
  const heavy = opcore.jobs.check.steps.filter(
    (step) => step.uses?.startsWith('dtolnay/') || /opcore|cargo/.test(step.run ?? '')
  );
  assert.equal(heavy.length, 5);
  for (const step of heavy) {
    const rust = step.uses?.startsWith('dtolnay/') || step.run?.startsWith('cargo ');
    const guard = "steps.paths.outputs.readme_only != 'true'";
    assert.equal(step.if, rust ? guard + " && steps.paths.outputs.world_only != 'true'" : guard);
  }

  const prSteps = ci.jobs['quick-check'].steps;
  const fullInstall = opcore.jobs.check.steps.find((step) => step.name === 'Install Opcore');
  const fullFast = opcore.jobs.check.steps.find(
    (step) => step.name === 'Check all supported source'
  );
  const prInstall = prSteps.find((step) => step.name === fullInstall.name);
  const prFast = prSteps.find((step) => step.run === fullFast.run);
  const rustSetup = prSteps.find((step) => step.uses?.startsWith('dtolnay/'));
  assert.ok(prInstall, 'PR checks must install the pinned checker');
  assert.ok(prFast, 'PR checks must run the same Fast command as full CI');
  assert.ok(rustSetup, 'Native PR checks must retain Rust setup');
  const prGuard = fullFast.if.replace('steps.paths.outputs', 'needs.classify.outputs');
  assert.equal(prInstall.if, prGuard);
  assert.equal(prFast.if, prGuard);
  assert.equal(prInstall.run, fullInstall.run);
  assert.equal(ci.jobs.classify.outputs.readme_only, '${{ steps.paths.outputs.readme_only }}');
  assert.ok(prSteps.indexOf(prInstall) < prSteps.indexOf(prFast));
  assert.ok(prSteps.indexOf(prFast) < prSteps.indexOf(rustSetup));
});

it(
  'fails the required gate when a selected README check fails or is missing',
  {
    skip: process.platform === 'win32',
  },
  () => {
    const ci = yaml.load(
      fs.readFileSync(path.join(projectRoot, '.github/workflows/ci.yml'), 'utf8')
    );
    const gate = ci.jobs.required.steps[0];
    const environment = Object.fromEntries(
      Object.keys(gate.env).map((key) => [key, key.endsWith('_SELECTED') ? 'false' : 'skipped'])
    );
    Object.assign(environment, {
      CLASSIFY_RESULT: 'success',
      README_SELECTED: 'true',
      EVENT_NAME: 'merge_group',
      OPCORE_RESULT: 'success',
    });
    for (const status of ['success', 'failure', 'cancelled', 'skipped', '']) {
      const result = spawnSync('bash', ['-c', gate.run], {
        encoding: 'utf8',
        env: { ...process.env, ...environment, README_RESULT: status },
      });
      assert.equal(result.status === 0, status === 'success', result.stderr);
    }
  }
);

function gitFixtureEnvironment() {
  return Object.fromEntries(
    Object.entries(process.env).filter(([name]) => !name.startsWith('GIT_'))
  );
}

const zero = '0'.repeat(40);
const readmeCheck = 'npx --no-install prettier --check README.md';
const fullCommit = 'cargo fmt --all -- --check\nnpm run lint\nnpm test';
const unixOnly = { skip: process.platform === 'win32' };

function fixture(t) {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), 'zeroshot-git-hooks-'));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  const environment = gitFixtureEnvironment();
  const bin = path.join(repo, 'bin');
  fs.mkdirSync(bin);
  for (const command of ['cargo', 'npm', 'npx']) {
    fs.writeFileSync(
      path.join(bin, command),
      `#!/bin/sh\nprintf '%s' '${command}'\nprintf ' %s' "$@"\nprintf '\\n'\n`,
      { mode: 0o755 }
    );
  }
  const env = { ...environment, PATH: `${bin}${path.delimiter}${environment.PATH}`, CI: '' };
  const git = (...args) => {
    const result = spawnSync('git', args, { cwd: repo, encoding: 'utf8', env });
    assert.equal(result.status, 0, result.stderr);
    return result.stdout.trim();
  };
  git('init');
  git('config', 'user.name', 'Hook fixture');
  git('config', 'user.email', 'hooks@example.invalid');
  git('config', 'core.hooksPath', '/dev/null');
  fs.mkdirSync(path.join(repo, '.github'));
  fs.copyFileSync(
    path.join(projectRoot, '.github/ci-path-classifier.js'),
    path.join(repo, '.github/ci-path-classifier.js')
  );
  fs.writeFileSync(path.join(repo, 'README.md'), 'Before\n');
  fs.writeFileSync(path.join(repo, 'runtime.rs'), '// Original code\n');
  git('add', '.github', 'README.md', 'runtime.rs');
  git('commit', '-m', 'Initial source');
  const original = git('rev-parse', 'HEAD');
  fs.writeFileSync(path.join(repo, 'runtime.rs'), '// Changed code\n');
  git('commit', '-am', 'Change code');
  const main = git('rev-parse', 'HEAD');
  git('update-ref', 'refs/remotes/origin/main', main);
  fs.writeFileSync(path.join(repo, 'README.md'), 'After\n');
  git('commit', '-am', 'Change README');
  const head = git('rev-parse', 'HEAD');
  return {
    repo,
    git,
    original,
    main,
    head,
    push: (remote, localRef = 'refs/heads/topic', remoteRef = 'refs/heads/topic') =>
      `${localRef} ${head} ${remoteRef} ${remote}\n`,
    run: (hook, input = '') =>
      spawnSync('sh', [path.join(projectRoot, '.husky', hook)], {
        cwd: repo,
        encoding: 'utf8',
        env,
        input,
      }),
  };
}

function assertChecks(result, expected) {
  assert.equal(result.status, 0, result.stderr);
  assert.equal(result.stdout.trim(), expected);
}

it('runs all push checks when an existing remote commit is unavailable', unixOnly, (t) => {
  const f = fixture(t);
  const missingRemote = 'f'.repeat(40);
  assertChecks(f.run('pre-push', f.push(missingRemote)), 'npm test');
  assertChecks(f.run('pre-push', f.push(f.main) + f.push(missingRemote)), 'npm test');
});

it('uses known remote history and limits merge-base fallback to new branches', unixOnly, (t) => {
  const f = fixture(t);
  assertChecks(f.run('pre-push', f.push(f.main)), readmeCheck);
  assertChecks(f.run('pre-push', f.push(f.original)), 'npm test');
  assertChecks(f.run('pre-push', f.push(zero)), readmeCheck);
});

it('runs all push checks for empty or unresolvable history', unixOnly, (t) => {
  const f = fixture(t);
  assertChecks(f.run('pre-push', f.push(f.head)), 'npm test');
  assertChecks(f.run('pre-push'), 'npm test');
  f.git('update-ref', '-d', 'refs/remotes/origin/main');
  assertChecks(f.run('pre-push', f.push(zero)), 'npm test');
});

it('keeps direct main pushes and release tags blocked', unixOnly, (t) => {
  const f = fixture(t);
  for (const [localRef, remoteRef, error] of [
    ['refs/heads/topic', 'refs/heads/main', /Direct pushes to main are blocked/],
    ['refs/tags/v8.1.0', 'refs/tags/v8.1.0', /Version tags are created only/],
    [
      'refs/tags/zeroshot-python-v8.1.0.post1',
      'refs/tags/zeroshot-python-v8.1.0.post1',
      /Version tags are created only/,
    ],
  ]) {
    const result = f.run('pre-push', f.push(zero, localRef, remoteRef));
    assert.equal(result.status, 1);
    assert.match(result.stderr, error);
    assert.equal(result.stdout, '');
  }
});

it('uses the README shortcut only for staged root-README-only commits', unixOnly, (t) => {
  const f = fixture(t);
  fs.writeFileSync(path.join(f.repo, 'README.md'), 'Staged README\n');
  f.git('add', 'README.md');
  assertChecks(f.run('pre-commit'), readmeCheck);
  fs.writeFileSync(path.join(f.repo, 'runtime.rs'), '// Staged code\n');
  f.git('add', 'runtime.rs');
  assertChecks(f.run('pre-commit'), fullCommit);
});

it('runs all commit checks when the staged diff is empty', unixOnly, (t) => {
  const f = fixture(t);
  assertChecks(f.run('pre-commit'), fullCommit);
});
