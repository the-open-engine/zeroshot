'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { execFile, spawnSync } = require('node:child_process');
const { createServer } = require('node:http');
const { gunzipSync } = require('node:zlib');
const { it } = require('node:test');
const yaml = require('js-yaml');
const { classifyPaths } = require('../../.github/ci-path-classifier');
const { parseReleaseCommit } = require('../../scripts/release-notes');

const root = path.resolve(__dirname, '..', '..');
const readWorkflow = (name) =>
  yaml.load(fs.readFileSync(path.join(root, '.github/workflows', name), 'utf8'));
const ci = readWorkflow('ci.yml');
const prPolicy = readWorkflow('pr-policy.yml');
const fullJobs = [
  'tooling-check',
  'npm-check',
  'python-check',
  'docs-check',
  'target-image',
  'hosted-runs-conformance',
  'hosted-runs-world-viewer',
  'world-check',
  'opcore-check',
];

it('audits production dependencies after the locked tooling install without suppressing failures', () => {
  const job = ci.jobs['tooling-check'];
  const install = job.steps.findIndex((step) => step.run === 'npm ci --ignore-scripts');
  const audit = job.steps[install + 1];
  assert.equal(audit?.name, 'Audit production dependencies');
  assert.equal(audit.run, 'npm audit --omit=dev');
  assert.equal(audit.if, undefined);
  for (const config of [job, audit]) {
    assert.equal(config['continue-on-error'], undefined);
    assert.equal(config['working-directory'], undefined);
    assert.equal(config.defaults?.run?.['working-directory'], undefined);
  }
  const setup = job.steps.findIndex((step) => step.uses?.startsWith('actions/setup-node@'));
  assert.ok(setup >= 0 && setup < install);
  assert.equal(job.steps[setup].with['node-version'], 24);
  assert.equal(ci.defaults?.run?.['working-directory'], undefined);
  assert.equal(ci.jobs.required.steps[0].env.TOOLING_RESULT, '${{ needs.tooling-check.result }}');
  for (const filename of ['package.json', 'package-lock.json', 'tests/tooling/ci-queue.test.js']) {
    assert.equal(classifyPaths([filename]).tooling, true, filename);
  }
});

for (const [outcome, expectedCode, diagnostic] of [
  ['clean', 0, /found 0 vulnerabilities/],
  ['vulnerable', 1, /Synthetic production advisory/],
  ['unavailable', 1, /503/],
  ['malformed', 1, /invalid json|Unexpected token/i],
]) {
  it(
    `runs the production audit shell against a ${outcome} registry result`,
    { skip: process.platform === 'win32' },
    async (t) => {
      const step = ci.jobs['tooling-check'].steps.find(
        (step) => step.name === 'Audit production dependencies'
      );
      assert.ok(step?.run, 'missing production audit step');
      const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'zeroshot-audit-'));
      t.after(() => fs.rmSync(directory, { recursive: true, force: true }));
      const originals = {};
      for (const filename of ['package.json', 'package-lock.json']) {
        originals[filename] = fs.readFileSync(path.join(root, filename), 'utf8');
        fs.writeFileSync(path.join(directory, filename), originals[filename]);
      }
      const lock = JSON.parse(originals['package-lock.json']);
      const production = {};
      const metadata = {};
      for (const [location, entry] of Object.entries(lock.packages)) {
        if (!location) continue;
        const name = location.split('node_modules/').at(-1);
        metadata[name] ??= { name, 'dist-tags': { latest: entry.version }, versions: {} };
        metadata[name].versions[entry.version] = { ...entry, name };
        if (!entry.dev) (production[name] ??= []).push(entry.version);
      }
      const submissions = [];
      const server = createServer(async (request, response) => {
        response.setHeader('Content-Type', 'application/json');
        if (request.method === 'GET') {
          response.end(JSON.stringify(metadata[decodeURIComponent(request.url.slice(1))]));
          return;
        }
        const chunks = [];
        for await (const chunk of request) chunks.push(chunk);
        const bytes = Buffer.concat(chunks);
        const body = request.headers['content-encoding'] === 'gzip' ? gunzipSync(bytes) : bytes;
        if (request.url === '/-/npm/v1/security/advisories/bulk') {
          submissions.push(JSON.parse(body.toString()));
        }
        response.statusCode = outcome === 'unavailable' ? 503 : 200;
        const advisory = {
          'js-yaml': [
            {
              id: 1000000,
              url: 'https://example.invalid/advisory',
              title: 'Synthetic production advisory',
              severity: 'high',
              vulnerable_versions: '*',
            },
          ],
        };
        response.end(
          outcome === 'malformed'
            ? 'not JSON'
            : JSON.stringify(outcome === 'vulnerable' ? advisory : {})
        );
      });
      await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
      t.after(() => new Promise((resolve) => server.close(resolve)));
      const result = await new Promise((resolve, reject) => {
        execFile(
          'bash',
          ['--noprofile', '--norc', '-e', '-o', 'pipefail', '-c', step.run],
          {
            cwd: directory,
            timeout: 20000,
            env: {
              ...process.env,
              npm_config_registry: `http://127.0.0.1:${server.address().port}`,
              npm_config_cache: path.join(directory, 'cache'),
              npm_config_fetch_retries: '0',
              npm_config_userconfig: path.join(directory, 'npmrc'),
              npm_config_globalconfig: path.join(directory, 'global-npmrc'),
            },
          },
          (error, stdout, stderr) => {
            if (error && !Number.isInteger(error.code)) return reject(error);
            resolve({ code: error?.code ?? 0, stdout, stderr });
          }
        );
      });
      const output = result.stdout + result.stderr;
      assert.equal(result.code, expectedCode, output);
      assert.match(output, diagnostic);
      if (expectedCode) assert.doesNotMatch(output, /found 0 vulnerabilities/);
      assert.equal(submissions.length, 1);
      assert.deepEqual(submissions[0], production, 'exclude development packages from audit');
      for (const [filename, original] of Object.entries(originals)) {
        assert.equal(fs.readFileSync(path.join(directory, filename), 'utf8'), original);
      }
    }
  );
}

for (const [ecosystem, directory, manifest, lockfile] of [
  ['npm', '/', 'package.json', 'package-lock.json'],
  ['cargo', '/', 'Cargo.toml', 'Cargo.lock'],
  ['cargo', '/world', 'Cargo.toml', 'Cargo.lock'],
  ['npm', '/ui', 'package.json', 'package-lock.json'],
  ['npm', '/world/web', 'package.json', 'package-lock.json'],
]) {
  it(`keeps Dependabot enabled for ${ecosystem}:${directory}`, () => {
    const dependabot = yaml.load(
      fs.readFileSync(path.join(root, '.github/dependabot.yml'), 'utf8')
    );
    assert.equal(dependabot.version, 2);
    const entries = dependabot.updates.filter(
      (entry) => entry['package-ecosystem'] === ecosystem && entry.directory === directory
    );
    assert.equal(entries.length, 1, `expected one updater for ${ecosystem}:${directory}`);
    const [entry] = entries;
    assert.deepEqual(entry.schedule, {
      interval: 'weekly',
      day: 'monday',
      time: '09:00',
      timezone: 'Europe/Oslo',
    });
    assert.ok((entry['open-pull-requests-limit'] ?? 5) > 0, 'version updates must be enabled');
    for (const filename of [manifest, lockfile]) {
      assert.ok(fs.statSync(path.join(root, directory.slice(1), filename)).isFile(), filename);
    }
    if (ecosystem === 'cargo') {
      assert.ok(
        [undefined, 'auto', 'increase', 'increase-if-necessary'].includes(
          entry['versioning-strategy']
        ),
        'Cargo updates must permit manifest requirement changes'
      );
      for (const group of Object.values(entry.groups ?? {})) {
        assert.equal(group['dependency-type'], undefined, 'unsupported Cargo group filter');
      }
    }
  });
}

it('keeps squash validation in semantic and reruns it on PR body edits', () => {
  assert.equal(prPolicy.jobs.semantic.name, 'semantic');
  assert.equal(prPolicy.jobs.semantic.if, undefined);
  assert.ok(prPolicy.on.pull_request.types.includes('edited'));
  const step = prPolicy.jobs.semantic.steps.find(
    (step) => step.name === 'Validate pull request body and squash commit'
  );
  assert.equal(step.if, "${{ github.event_name == 'pull_request' }}");
});

function validateSquash(pullRequest) {
  const step = prPolicy.jobs.semantic.steps.find(
    (step) => step.name === 'Validate pull request body and squash commit'
  );
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'zeroshot-pr-summary-'));
  const eventPath = path.join(directory, 'event.json');
  try {
    fs.writeFileSync(eventPath, JSON.stringify({ pull_request: pullRequest }));
    const result = spawnSync('bash', ['-c', step.run], {
      cwd: root,
      encoding: 'utf8',
      env: { ...process.env, GITHUB_EVENT_PATH: eventPath },
    });
    assert.ifError(result.error);
    assert.equal(result.signal, null);
    return result;
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
}

const releaseSummary = 'Describe the release summary policy.';
for (const [name, body, expectedSummary] of [
  ['null body', null, ''],
  ['blank body', ' \n\t', ''],
  ['missing heading', 'Describe the release summary policy.', ''],
  ['plain heading', 'Summary\n\nDescribe the release summary policy.', ''],
  ['empty summary', '## Summary', ''],
  ['whitespace-only summary', '## Summary\n\n \t\n', ''],
  ['empty summary before testing', '## Summary\n\n## Testing\n\nPassed.', ''],
  ['valid summary', `## Summary\n\n${releaseSummary}`, releaseSummary],
  [
    'summary after another heading',
    `## Context\n\nRelease metadata.\n\n## Summary\n\n${releaseSummary}\n\n## Testing\n\nPassed.`,
    releaseSummary,
  ],
  [
    'case and CRLF',
    `## summary\r\n\r\n${releaseSummary}\r\n\r\n## Testing\r\nPassed.`,
    releaseSummary,
  ],
]) {
  it(
    `matches release parsing for a PR with ${name}`,
    { skip: process.platform === 'win32' },
    () => {
      const title = 'docs: describe release summaries';
      const commit = {
        hash: 'a'.repeat(40), // A new commit, outside historical recovery exceptions.
        subject: `${title} (#1721)`,
        body: body || '',
      };
      if (expectedSummary) {
        assert.equal(parseReleaseCommit(commit).summary, expectedSummary);
      } else {
        assert.throws(() => parseReleaseCommit(commit), /has no release summary/);
      }
      const result = validateSquash({ title, body });
      assert.equal(result.status === 0, Boolean(expectedSummary), result.stderr);
      if (!expectedSummary) assert.match(result.stderr, /nonempty.*## Summary/);
    }
  );
}

it('still lints the proposed squash title', { skip: process.platform === 'win32' }, () => {
  const result = validateSquash({
    title: 'Invalid title',
    body: `## Summary\n\n${releaseSummary}`,
  });
  assert.notEqual(result.status, 0);
  assert.match(result.stdout, /type-empty/);
});

for (const [name, source, rule] of [
  ['valid tooling', 'module.exports = 1;', null],
  ['unused variables', 'const unused = 1;', 'no-unused-vars'],
  ['loose equality', 'module.exports = (left, right) => left == right;', 'eqeqeq'],
]) {
  it(`preserves ESLint enforcement for ${name}`, () => {
    const result = spawnSync(
      process.execPath,
      [
        path.join(root, 'node_modules/eslint/bin/eslint.js'),
        '--stdin',
        '--stdin-filename',
        'scripts/lint-probe.js',
        '--format',
        'json',
      ],
      { cwd: root, encoding: 'utf8', input: source }
    );
    assert.ifError(result.error);
    assert.equal(result.status, rule ? 1 : 0, result.stderr);
    const messages = JSON.parse(result.stdout).flatMap((file) => file.messages);
    assert.deepEqual(
      messages.map((message) => message.ruleId),
      rule ? [rule] : []
    );
  });
}

it('executes hosted platform coverage on each applicable OS and rejects empty selections', () => {
  const venvPython = path.join(
    root,
    '.venv',
    process.platform === 'win32' ? 'Scripts/python.exe' : 'bin/python'
  );
  const python = fs.existsSync(venvPython)
    ? venvPython
    : process.platform === 'win32'
      ? 'python'
      : 'python3';
  const result = spawnSync(
    python,
    [
      '-c',
      `import importlib.util, subprocess, types
from unittest.mock import patch
spec = importlib.util.spec_from_file_location('hosted_checks', 'scripts/test-hosted-runs-v5.py')
runner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(runner)
run_compiled = runner.run_compiled
hosting = 'native_v2_hosting::tests::'
identity = 'execution::process::tests::coverage_contract_hosted_identity_boundaries_fail_closed_without_launching_processes'
unix_fixtures = [
    'native_v2_delivery::tests::conversations::feedback_filter::',
    'source_code_provider::adapters::core::github::feedback::tests::',
    'native_v2_local::token_file::tests::delivery_validator_capture_removes_the_control_and_selects_a_fresh_private_executable',
    'native_v2_claude::tests::failure::',
    'source_code_provider::adapters::core::github::target::tests::',
    'native_v2_hosting::repository::tests::',
    'native_v2_cli::local::local_contract_tests::',
    'native_v2_delivery::transport::chaos_tests::cancelled_git_',
]
for platform, name in [('linux', 'posix'), ('darwin', 'posix'), ('win32', 'nt')]:
    selected = []
    runner.os = types.SimpleNamespace(name=name)
    runner.run = lambda *args: None
    runner.build_test_executable = lambda *args: 'prepared-tests'
    runner.run_compiled = lambda executable, selection, *args: selected.append(selection)
    with patch.object(runner.subprocess, 'run'):
        runner.run_cluster_and_lib()
    assert [s for s in selected if s.startswith(hosting)] == ([hosting] if name != 'nt' else []), (platform, selected)
    assert selected.count(identity) == 1, (platform, selected)
    assert selected.count('native_v2_pi::') == 1, (platform, selected)
    for selection in ['harnesses::adapters::core::antigravity::conversation::tests::', 'native_v2_runner::conversations::tests::']:
        assert selected.count(selection) == 1, (platform, selection, selected)
    for selection in unix_fixtures:
        assert selected.count(selection) == (0 if name == 'nt' else 1), (platform, selection, selected)
    for selection in ['native_v2_cli::update::tests::', 'native_v2_target_authority::tests::history::', 'native_v2_target_authority::tests::http_fixture::', 'native_v2_portable_controller::tests::token_file_bootstrap_keeps_credentials_out_of_submission_and_consumes_private_path']:
        assert selected.count(selection) == 1, (platform, selection, selected)
    commands = []
    runner.run = lambda *args: commands.append(args)
    try:
        runner.run_integration_local()
    except RuntimeError:
        assert name == 'nt', platform
    else:
        assert name != 'nt', platform
        assert any(('--test', 'streaming_process_runner') == command[i:i+2]
                   for command in commands for i in range(len(command)-1)), commands
for count in [0, 1]:
    output = f'test result: ok. {count} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out'
    with patch.object(runner.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0, output)):
        try:
            run_compiled('prepared-tests', hosting)
        except RuntimeError as error:
            assert count == 0 and 'No regressions selected' in str(error), error
        else:
            assert count == 1, 'zero-test selections must fail'
`,
    ],
    { cwd: root, encoding: 'utf8' }
  );
  assert.ifError(result.error);
  assert.equal(result.status, 0, result.stdout + result.stderr);
});

it('runs bounded v5 conformance on all native OSes and preserves owned prefixes', () => {
  for (const job of ['native-check', 'macos-check', 'coverage-check']) {
    assert.equal(Object.hasOwn(ci.jobs, job), false, job);
  }
  assert.equal(ci.jobs['target-image'].name, 'Target image');
  assert.deepEqual(ci.jobs['hosted-runs-conformance'].strategy.matrix.os, [
    'ubuntu-latest',
    'macos-latest',
    'windows-latest',
  ]);
  const expectedSuites = ['cluster-and-lib', 'integration-portable', 'integration-local'];
  assert.deepEqual(ci.jobs['hosted-runs-conformance'].strategy.matrix.suite, expectedSuites);
  assert.deepEqual(ci.jobs['hosted-runs-conformance'].strategy.matrix.exclude, [
    { os: 'windows-latest', suite: 'integration-local' },
  ]);
  const v5RunnerSource = fs.readFileSync(
    path.join(root, 'scripts', 'test-hosted-runs-v5.py'),
    'utf8'
  );
  const suitesMatch = v5RunnerSource.match(/SUITES\s*=\s*\(([^)]+)\)/);
  assert.ok(suitesMatch, 'scripts/test-hosted-runs-v5.py must declare SUITES');
  const scriptSuites = [...suitesMatch[1].matchAll(/['"]([^'"]+)['"]/g)]
    .map((match) => match[1])
    .filter((suite) => suite !== 'all');
  assert.deepEqual(scriptSuites, expectedSuites);
  assert.ok(
    ci.jobs['hosted-runs-conformance'].steps.some(
      (step) => step.run === 'python scripts/test-hosted-runs-v5.py --suite ${{ matrix.suite }}'
    )
  );
  const sdkStep = ci.jobs['hosted-runs-conformance'].steps.find(
    (step) => step.name === 'Test SDK request and stream boundaries'
  );
  assert.equal(sdkStep?.if, "matrix.suite == 'cluster-and-lib'");
  assert.match(sdkStep.run, /\brequest_selected_values\b/);
  assert.deepEqual(ci.jobs['hosted-runs-world-viewer'].strategy.matrix.os, [
    'ubuntu-latest',
    'macos-latest',
    'windows-latest',
  ]);
  for (const stepName of [
    'Build shared standalone and embedded viewer',
    'Build and test the World player',
    'Test the World Rust workspace',
    'Build the combined CLI',
    'Exercise the embedded World player',
    'Test repository viewer',
    'Test viewer lifecycle handoffs',
  ]) {
    assert.ok(
      ci.jobs['hosted-runs-world-viewer'].steps.some((step) => step.name === stepName),
      `hosted-runs-world-viewer should include ${stepName}`
    );
  }
  const steps = ci.jobs['hosted-runs-conformance'].steps;
  const sidecar = steps.findIndex((step) => step.run?.includes('build-restic.sh'));
  const go = steps.findIndex((step) => step.uses?.startsWith('actions/setup-go@'));
  assert.ok(go >= 0 && go < sidecar, 'install Go before building Restic on every OS');
  assert.equal(steps[go].if, undefined);
  assert.match(steps[go].uses, /@[0-9a-f]{40}$/);
  assert.equal(`go${steps[go].with['go-version']}`, steps[sidecar].env.GOTOOLCHAIN);
  for (const jobName of ['hosted-runs-conformance', 'hosted-runs-world-viewer', 'world-check']) {
    assert.equal(
      ci.jobs[jobName].strategy['fail-fast'],
      "${{ github.event_name == 'merge_group' }}",
      jobName
    );
    const caches = ci.jobs[jobName].steps.filter((step) => step.uses?.startsWith('actions/cache'));
    assert.ok(caches.length >= 1, `${jobName} should restore pinned caches from main`);
    for (const cache of caches) {
      assert.match(cache.uses, /^actions\/cache\/restore@[0-9a-f]{40}$/);
    }
  }
  const cacheWarm = readWorkflow('ci-cache-warm.yml');
  assert.deepEqual(cacheWarm.on.push.branches, ['main']);
  assert.deepEqual(cacheWarm.jobs.warm.strategy.matrix.os, [
    'ubuntu-latest',
    'macos-latest',
    'windows-latest',
  ]);
  for (const step of cacheWarm.jobs.warm.steps) {
    if (step.uses) {
      assert.match(step.uses, /@[0-9a-f]{40}$/, step.uses);
    }
  }
  for (const prefix of ['crates/', 'docker/zeroshot-target/', 'protocol/', 'ui/', 'zeroshot/']) {
    assert.equal(classifyPaths([prefix + 'regression']).native, true, prefix);
  }
});

it('lints the default native workspace once in Linux cluster-and-lib conformance', () => {
  const job = ci.jobs['hosted-runs-conformance'];
  assert.equal(
    job.if,
    "github.event_name != 'pull_request' && needs.classify.outputs.native == 'true'"
  );
  assert.equal(job['continue-on-error'], undefined);
  const steps = job.steps;
  const lintSteps = steps.filter((step) => step.run?.includes('cargo clippy'));
  assert.equal(lintSteps.length, 1, 'native conformance must run Clippy exactly once');
  const [lint] = lintSteps;
  assert.equal(lint.if, "runner.os == 'Linux' && matrix.suite == 'cluster-and-lib'");
  assert.equal(lint.run, 'cargo clippy --locked --workspace --all-targets -- -D warnings');
  assert.equal(lint.shell, 'bash');
  assert.equal(lint['continue-on-error'], undefined);
  assert.equal(lint['working-directory'], undefined);
  assert.equal(job.defaults?.run?.['working-directory'], undefined);
  assert.equal(ci.defaults?.run?.['working-directory'], undefined);
  const toolchain = steps.find((step) => step.uses?.startsWith('dtolnay/rust-toolchain@'));
  assert.match(toolchain.uses, /@[0-9a-f]{40}$/);
  assert.equal(toolchain.if, undefined);
  const pinnedToolchain = fs
    .readFileSync(path.join(root, 'rust-toolchain.toml'), 'utf8')
    .match(/^channel = "([^"]+)"$/m)[1];
  assert.equal(toolchain.with.toolchain, pinnedToolchain);
  assert.ok(
    toolchain.with.components
      .split(',')
      .map((name) => name.trim())
      .includes('clippy')
  );
  assert.ok(steps.indexOf(toolchain) < steps.indexOf(lint));
  assert.ok(ci.jobs.required.needs.includes('hosted-runs-conformance'));
  assert.equal(
    ci.jobs.required.steps[0].env.HOSTED_CONFORMANCE_RESULT,
    '${{ needs.hosted-runs-conformance.result }}'
  );
  assert.match(fs.readFileSync(path.join(root, 'Cargo.toml'), 'utf8'), /exclude = \["world"\]/);
});

for (const status of [0, 37]) {
  it(
    `propagates native Clippy exit ${status} through the required gate`,
    { skip: process.platform === 'win32' },
    () => {
      const step = ci.jobs['hosted-runs-conformance'].steps.find((step) =>
        step.run?.includes('cargo clippy')
      );
      assert.ok(step, 'native Clippy step is required');
      const result = spawnSync(
        'bash',
        [
          '--noprofile',
          '--norc',
          '-e',
          '-o',
          'pipefail',
          '-c',
          `cargo() { printf '%s\\n' "$*"; return ${status}; }\n${step.run}`,
        ],
        { cwd: root, encoding: 'utf8' }
      );
      assert.ifError(result.error);
      assert.equal(result.status, status, result.stderr);
      assert.equal(
        result.stdout.trim(),
        'clippy --locked --workspace --all-targets -- -D warnings'
      );
      for (const event of ['merge_group', 'workflow_dispatch']) {
        assert.equal(
          accepted({
            ...environment(event),
            HOSTED_CONFORMANCE_RESULT: result.status === 0 ? 'success' : 'failure',
          }),
          status === 0,
          event
        );
      }
    }
  );
}

it('runs full CI once in the merge queue and preserves manual full validation', () => {
  assert.equal(Object.hasOwn(ci.on, 'push'), false);
  assert.deepEqual(ci.on.merge_group.types, ['checks_requested']);
  assert.equal(Object.hasOwn(ci.on, 'workflow_dispatch'), true);
  assert.equal(ci.jobs['quick-check'].if, "github.event_name == 'pull_request'");
  assert.equal(
    ci.jobs['pr-cross-os'].if,
    "github.event_name == 'pull_request' && (needs.classify.outputs.native == 'true' || needs.classify.outputs.world_rust == 'true')"
  );
  assert.equal(ci.jobs['pr-cross-os'].strategy['fail-fast'], false);
  assert.deepEqual(ci.jobs['pr-cross-os'].strategy.matrix.os, ['windows-latest', 'macos-latest']);
  const prCrossOsCaches = ci.jobs['pr-cross-os'].steps.filter((step) =>
    step.uses?.startsWith('actions/cache')
  );
  assert.ok(prCrossOsCaches.length >= 1, 'pr-cross-os should restore pinned Cargo cache from main');
  for (const cache of prCrossOsCaches) {
    assert.match(cache.uses, /^actions\/cache\/restore@[0-9a-f]{40}$/);
  }
  assert.equal(ci.jobs.required.name, 'required');
  assert.equal(ci.jobs.required.if, 'always()');
  for (const job of fullJobs) {
    assert.match(ci.jobs[job].if, /^github\.event_name != 'pull_request'/, job);
    assert.ok(ci.jobs.required.needs.includes(job), job);
  }
  assert.ok(ci.jobs.required.needs.includes('quick-check'));
  assert.ok(ci.jobs.required.needs.includes('pr-cross-os'));
  for (const [job, filename] of [['opcore-check', 'opcore.yml']]) {
    assert.equal(ci.jobs[job].uses, `./.github/workflows/${filename}`);
    assert.deepEqual(Object.keys(readWorkflow(filename).on).sort(), [
      'workflow_call',
      'workflow_dispatch',
    ]);
  }
});

function environment(event) {
  const gate = ci.jobs.required.steps[0];
  const env = Object.fromEntries(
    Object.keys(gate.env).map((key) => [key, key.endsWith('_SELECTED') ? 'true' : 'success'])
  );
  env.EVENT_NAME = event;
  env.WORLD_RESULT = 'skipped'; // The native matrix covers World on full runs.
  env.QUICK_RESULT = event === 'pull_request' ? 'success' : 'skipped';
  env.PR_CROSS_OS_RESULT = event === 'pull_request' ? 'success' : 'skipped';
  if (event === 'pull_request') {
    for (const key of Object.keys(env)) {
      if (
        key.endsWith('_RESULT') &&
        !['CLASSIFY_RESULT', 'QUICK_RESULT', 'PR_CROSS_OS_RESULT', 'README_RESULT'].includes(key)
      ) {
        env[key] = 'skipped';
      }
    }
  }
  return env;
}

function accepted(env) {
  const result = spawnSync('bash', ['-c', ci.jobs.required.steps[0].run], {
    encoding: 'utf8',
    env: { ...process.env, ...env },
  });
  assert.ifError(result.error);
  return result.status === 0;
}

it(
  'requires the real PR checks and forbids full jobs on a pull request',
  { skip: process.platform === 'win32' },
  () => {
    const env = environment('pull_request');
    assert.equal(accepted(env), true);
    for (const key of ['CLASSIFY_RESULT', 'QUICK_RESULT', 'PR_CROSS_OS_RESULT', 'README_RESULT']) {
      for (const result of ['failure', 'cancelled', 'skipped', '']) {
        assert.equal(accepted({ ...env, [key]: result }), false, `${key}: ${result}`);
      }
    }
    assert.equal(
      accepted({
        ...env,
        NATIVE_SELECTED: 'false',
        WORLD_RUST_SELECTED: 'false',
        PR_CROSS_OS_RESULT: 'skipped',
      }),
      true
    );
    assert.equal(
      accepted({
        ...env,
        NATIVE_SELECTED: 'false',
        WORLD_RUST_SELECTED: 'false',
        PR_CROSS_OS_RESULT: 'success',
      }),
      false
    );
    assert.equal(
      accepted({
        ...env,
        NATIVE_SELECTED: 'false',
        WORLD_RUST_SELECTED: 'true',
        PR_CROSS_OS_RESULT: 'success',
      }),
      true
    );
    for (const key of ['IMAGE_RESULT', 'OPCORE_RESULT']) {
      assert.equal(accepted({ ...env, [key]: 'success' }), false, key);
    }
    assert.equal(accepted({ ...env, NATIVE_SELECTED: '' }), false);
  }
);

it(
  'fails the queue gate for every missing, failed or unexpectedly skipped full check',
  { skip: process.platform === 'win32' },
  () => {
    for (const event of ['merge_group', 'workflow_dispatch']) {
      const env = environment(event);
      assert.equal(accepted(env), true, event);
      for (const key of Object.keys(env).filter(
        (name) =>
          name.endsWith('_RESULT') &&
          !['QUICK_RESULT', 'PR_CROSS_OS_RESULT', 'WORLD_RESULT'].includes(name)
      )) {
        for (const result of ['failure', 'cancelled', 'skipped', '']) {
          assert.equal(accepted({ ...env, [key]: result }), false, `${event}: ${key}: ${result}`);
        }
      }
      assert.equal(accepted({ ...env, QUICK_RESULT: 'success' }), false);
      assert.equal(accepted({ ...env, PR_CROSS_OS_RESULT: 'success' }), false);
      assert.equal(accepted({ ...env, NATIVE_SELECTED: 'unknown' }), false);
      assert.equal(accepted({ ...env, NATIVE_SELECTED: 'false' }), false);
      assert.equal(accepted({ ...env, EVENT_NAME: 'push' }), false);
    }
  }
);

it(
  'requires World replay exactly once on web, Rust and mixed queue candidates',
  { skip: process.platform === 'win32' },
  () => {
    const gate = ci.jobs.required.steps[0];
    for (const [paths, standalone] of [
      [['world/web/src/labels.ts'], true],
      [['world/core/src/lib.rs', 'README.md'], true],
      [['world/cli/src/lib.rs', 'Cargo.lock'], false],
      [['world/web/src/labels.ts', 'zeroshot/src/main.rs'], false],
      [['docs/index.md'], false],
    ]) {
      const selected = classifyPaths(paths);
      const env = environment('merge_group');
      for (const [name, value] of Object.entries(gate.env)) {
        const output = value.match(/needs\.classify\.outputs\.(\w+)/)?.[1];
        if (output) env[name] = String(selected[output === 'world_rust' ? 'worldRust' : output]);
      }
      for (const lane of [
        'IMAGE',
        'HOSTED_CONFORMANCE',
        'HOSTED_WORLD_VIEWER',
        'TOOLING',
        'NPM',
        'DOCS',
        'PYTHON',
        'README',
      ]) {
        const owner = ['IMAGE', 'HOSTED_CONFORMANCE', 'HOSTED_WORLD_VIEWER'].includes(lane)
          ? 'NATIVE'
          : lane;
        env[lane + '_RESULT'] = env[owner + '_SELECTED'] === 'true' ? 'success' : 'skipped';
      }
      for (const status of ['success', 'failure', 'cancelled', 'skipped', '']) {
        assert.equal(
          accepted({ ...env, WORLD_RESULT: status }),
          status === (standalone ? 'success' : 'skipped'),
          paths.join(', ') + ' ' + status
        );
      }
      assert.equal(
        accepted({
          ...env,
          WORLD_RUST_SELECTED: '',
          WORLD_RESULT: standalone ? 'success' : 'skipped',
        }),
        false
      );
    }
  }
);
