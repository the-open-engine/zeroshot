#!/usr/bin/env node
'use strict';

const childProcess = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');

const REPOSITORY_URL = 'https://github.com/the-open-engine/zeroshot';
const CANONICAL_TAG = /^v(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)$/;
const RELEASE_VERSION = /^(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)$/;
const RELEASE_COMMIT = /^[0-9a-f]{40}$/;
const RELEASE_SUBJECT =
  /^(?<type>[a-z]+)(?:\((?<scope>[^()\r\n]+)\))?(?<breaking>!)?: (?<title>.+) \(#(?<pull>[1-9][0-9]*)\)$/;
const PLAIN_SUMMARY_COMMIT_EXCEPTIONS = new Set(['78b7baa2d88dcd6a7640d8cf06d6fbce94d91f42']);
const RECOVERED_COMMIT_SUMMARIES = new Map([
  [
    '7c49e94ae4ad3959821b2646f47d776b50689c64',
    'Document timed waits with a working graph example and link the guide from the graph reference.',
  ],
  [
    'e8046799af57b6fa47139bb214ceed97bcc46cb3',
    'Add an overview of graph steps and structure, and link it from the Zeroshot and graph-design skills.',
  ],
  [
    'e6faeb5a9c41061da7e820e2e6bc394a0c8ca606',
    'Write the README name as zeroshot and introduce its customizable QA graph with existing coding agents.',
  ],
  [
    '0d688ae5773febd2e6c81def59790b04c9e8fd58',
    'Update the development formatter Prettier from 3.9.6 to 3.9.8.',
  ],
  [
    '7b098aab235f9cb1ee047470f886a73ff4d95bf3',
    'Update the development formatter Prettier from 3.9.9 to 3.9.10.',
  ],
  [
    '6da880abae8fd454c60f80d2b23d94939c194859',
    "Clarify that Zeroshot runs the user's existing coding agent as workers and reviewers.",
  ],
  [
    '101ec9d9f50d6f7a5d871e5bc655dc03bfc54a99',
    "Clarify that the README's custom bugfinder/E2E topology is an example and only the review loop is built in.",
  ],
  [
    'ed424368780b4c052fa8ad2fe8b1462036c3aa9b',
    'Rewrite the README around installing Zeroshot and using its graph-design, planning and run skills through a coding agent.',
  ],
  [
    '968ec77faa73b70dc69cd1f4837224a17bb9131c',
    'Add the README blog link and starred-by banner, and explain local, branch, PR and merge delivery.',
  ],
  [
    'd99ac445cd8fc14441e2d90adc59edb3bb02efbc',
    'Address individual developers in the README introduction and keep shared Platform workflows in a separate team section.',
  ],
  [
    '6a8cf31f0e404131683a0ead9ac5a992bdb5de5a',
    'Explain independent reviews in the README, including fresh reviewer sessions and enforced repair cycles.',
  ],
  [
    '40a6d49b6521bbb6f1ef36eb9bcc18f9928106b3',
    "Clarify in the README that graphs customize workflow steps and select each step's tool and model.",
  ],
  [
    '305ab185ab0a5193e494f0601103b24816ab21a1',
    "Explain why independent reviewers check single-agent work and return failed checks through the graph's repair loop.",
  ],
  [
    '516447fc32004bce940439dbc355030aca22d22a',
    'Document the four installed skills, add an architecture diagram, and list common CLI commands in the README.',
  ],
  [
    '8523568a8b4cca268e4302500ab8cacb088f62ae',
    "Replace the README's boxed architecture diagram with a compact flow through admission, execution, adapters, durable state and delivery.",
  ],
  [
    '667904ddac8926802fbbd74569b755d2499907ee',
    'Add the README tagline that local runs use your existing agent subscription.',
  ],
  [
    '57a713a48c8cf3d8ba5ff754b086a5859b4ee04c',
    'Remove the duplicate subscription sentence from the README tagline and describe the graph as your process for solo users too.',
  ],
]);
const CATEGORIES = Object.freeze([
  ['breaking', 'Breaking changes'],
  ['feat', 'Features'],
  ['fix', 'Fixes'],
  ['perf', 'Performance'],
  ['docs', 'Documentation'],
  ['maintenance', 'Maintenance'],
]);
const CATEGORY_KEYS = new Set(CATEGORIES.map(([key]) => key));

function parseArguments(argv) {
  const values = new Map();
  for (let index = 0; index < argv.length; index += 2) {
    const flag = argv[index];
    const value = argv[index + 1];
    if (!['--repo', '--version', '--commit', '--output'].includes(flag) || !value) {
      throw new Error(
        'usage: release-notes.js --repo <path> --version <X.Y.Z> ' +
          '--commit <sha> --output <path>'
      );
    }
    if (values.has(flag)) throw new Error(`duplicate argument: ${flag}`);
    values.set(flag, value);
  }
  for (const flag of ['--repo', '--version', '--commit', '--output']) {
    if (!values.has(flag)) throw new Error(`missing ${flag}`);
  }
  return {
    repository: path.resolve(values.get('--repo')),
    version: values.get('--version'),
    commit: values.get('--commit'),
    output: path.resolve(values.get('--output')),
  };
}

function runGit(repository, arguments_) {
  const result = childProcess.spawnSync('git', arguments_, {
    cwd: repository,
    encoding: 'utf8',
    maxBuffer: 16 * 1024 * 1024,
  });
  if (result.error) throw result.error;
  if (result.signal || result.status !== 0) {
    throw new Error(
      `git ${arguments_.join(' ')} failed: status=${result.status} ` +
        `signal=${result.signal || 'none'} stderr=${result.stderr.trim()}`
    );
  }
  return result.stdout.trimEnd();
}

function previousCanonicalTag(repository, releaseCommit, releaseTag) {
  const firstParentCommits = runGit(repository, [
    'rev-list',
    '--first-parent',
    releaseCommit,
  ]).split('\n');
  const tagsByCommit = new Map();
  const tags = runGit(repository, ['tag', '--list', 'v[0-9]*', '--merged', releaseCommit])
    .split('\n')
    .filter((tag) => CANONICAL_TAG.test(tag) && tag !== releaseTag);
  for (const tag of tags) {
    const tagCommit = runGit(repository, ['rev-list', '-n', '1', tag]);
    const commitTags = tagsByCommit.get(tagCommit) || [];
    commitTags.push(tag);
    tagsByCommit.set(tagCommit, commitTags);
  }
  for (const commit of firstParentCommits.slice(1)) {
    const commitTags = tagsByCommit.get(commit) || [];
    if (commitTags.length === 1) return commitTags[0];
    if (commitTags.length > 1) {
      throw new Error(
        `multiple canonical tags mark preceding commit ${commit}: ${commitTags.join(', ')}`
      );
    }
  }
  throw new Error(`no preceding canonical tag is reachable from ${releaseCommit}`);
}

function releaseCommits(repository, previousTag, releaseCommit) {
  const revisionList = runGit(repository, [
    'rev-list',
    '--first-parent',
    '--reverse',
    `${previousTag}..${releaseCommit}`,
  ]);
  const hashes = revisionList ? revisionList.split('\n') : [];
  if (hashes.length === 0) {
    throw new Error(`release range ${previousTag}..${releaseCommit} contains no commits`);
  }
  return hashes.map((hash) => {
    const fields = runGit(repository, ['show', '-s', '--format=%H%x00%s%x00%b', hash]).split('\0');
    if (fields.length !== 3 || fields[0] !== hash) {
      throw new Error(`cannot read immutable release metadata for ${hash}`);
    }
    return { hash: fields[0], subject: fields[1], body: fields[2] };
  });
}

function sectionFromBody(body, headingPattern, nextHeadingPattern) {
  const lines = body.replace(/\r\n/g, '\n').split('\n');
  const summaryHeading = lines.findIndex((line) => headingPattern.test(line));
  if (summaryHeading === -1) return '';
  const start = summaryHeading + 1;
  let end = lines.length;
  for (let index = start; index < lines.length; index += 1) {
    if (nextHeadingPattern.test(lines[index])) {
      end = index;
      break;
    }
  }
  return lines.slice(start, end).join('\n').trim();
}

function summaryFromBody(body) {
  return sectionFromBody(body, /^## Summary\s*$/i, /^##\s+/);
}

function plainSummaryFromBody(body) {
  return sectionFromBody(body, /^Summary\s*$/i, /^(?:Validation\s*$|##\s+)/i);
}

function hasBreakingFooter(body) {
  const footerToken = /^(?:BREAKING(?: CHANGE|-CHANGE)|[A-Za-z][A-Za-z0-9-]*)(?::[ \t]+| #[0-9])/;
  const blocks = body
    .replace(/\r\n/g, '\n')
    .trimEnd()
    .split(/\n[ \t]*\n/);
  let foundFooter = false;

  for (let index = blocks.length - 1; index >= 0; index -= 1) {
    const lines = blocks[index].split('\n');
    if (foundFooter && lines.every((line) => /^-{3,}$/.test(line.trim()))) continue;
    if (!footerToken.test(lines[0])) break;
    foundFooter = true;
    if (lines.some((line) => /^BREAKING(?: CHANGE|-CHANGE):[ \t]+/.test(line))) return true;
  }
  return false;
}

function parseReleaseCommit(commit) {
  const match = RELEASE_SUBJECT.exec(commit.subject);
  if (!match) {
    throw new Error(
      `${commit.hash} is not a Conventional Commit squash title with a pull request number: ` +
        commit.subject
    );
  }
  let summary = summaryFromBody(commit.body);
  // This immutable squash commit predates enforcement of the Markdown heading.
  // Keep the recovery exception bound to its exact object so later commits stay strict.
  if (!summary && PLAIN_SUMMARY_COMMIT_EXCEPTIONS.has(commit.hash)) {
    summary = plainSummaryFromBody(commit.body);
  }
  // Recover summaries only for the recorded immutable objects; other commits stay strict.
  if (!summary) summary = RECOVERED_COMMIT_SUMMARIES.get(commit.hash);
  if (!summary) throw new Error(`${commit.hash} has no release summary`);
  const breakingFooter = hasBreakingFooter(commit.body);
  const category =
    match.groups.breaking || breakingFooter
      ? 'breaking'
      : CATEGORY_KEYS.has(match.groups.type)
        ? match.groups.type
        : 'maintenance';
  return {
    category,
    pull: match.groups.pull,
    summary,
    title: match.groups.title,
  };
}

function sentenceTitle(value) {
  return `${value.charAt(0).toUpperCase()}${value.slice(1)}`;
}

function renderReleaseNotes({ version, previousTag, commits }) {
  const releaseTag = `v${version}`;
  const groups = new Map(CATEGORIES.map(([key]) => [key, []]));
  for (const commit of commits) {
    const entry = parseReleaseCommit(commit);
    groups.get(entry.category).push(entry);
  }
  const lines = [
    `Changes since [${previousTag}](${REPOSITORY_URL}/compare/${previousTag}...${releaseTag}).`,
    '',
  ];
  // This immutable commit changed a public graph control without a breaking-change footer.
  // Include its upgrade guidance only when the commit belongs to this release's range.
  if (commits.some(({ hash }) => hash === '7353598ff2025de12acd60f1be15223317fa918b')) {
    lines.push(
      '## Compatibility notes',
      '',
      `### Map overflow control ([#1504](${REPOSITORY_URL}/pull/1504))`,
      '',
      'Maps no longer expose the `overflow` group control or its `ok|overflow` labels. ' +
        'Update custom graphs that read this control before upgrading.',
      '',
      '`maxItems` now limits active complete item bodies, rather than input length. ' +
        'Maps process the full input unless authored control flow stops them. ' +
        'For example, three input items with `maxItems: 2` now run with up to two item bodies active; ' +
        'previously the map ran no items and reported `overflow`. ' +
        'Graphs that need an input-size limit must check it explicitly before entering the map.',
      ''
    );
  }
  if (commits.some(({ hash }) => hash === '181d3de29f6e4e5cff6af911b93cdd406c01687d')) {
    lines.push(
      '## Upgrading from v19.0.0',
      '',
      '**Provider keys in your shell or CI job.** When a target advertises deferred',
      'provider access, the CLI forwards provider keys from your environment only',
      'for connections declared in the runtime. Selecting OpenAI or Anthropic alone',
      'no longer forwards `OPENAI_API_KEY` or `ANTHROPIC_API_KEY`. This also affects',
      'hosted runs. The target may use a different saved account or reject the run',
      'if it cannot find credentials.',
      '',
      'To keep using your shell key, add the matching field to your existing',
      '`--uniform-runtime-config` file or agent binding. For OpenAI, use',
      '`"connections": {"openai": ["OPENAI_API_KEY"]}`. For Anthropic, use',
      '`"connections": {"anthropic": ["ANTHROPIC_API_KEY"]}`. Keep the secret',
      'value in your environment. Platform authentication via `ZEROSHOT_API_KEY`',
      'and runner-local subscription logins are unchanged.',
      '',
      '**Sharing a target registry with v19.0.0.** If you add a direct target with',
      '`--allow-offline`, v19.0.0 can no longer read that registry, including',
      'its Platform entry. Upgrade clients sharing the registry before opting in,',
      'or use a separate `ZEROSHOT_CONFIG_DIR` for the new client.',
      ''
    );
  }
  for (const [category, heading] of CATEGORIES) {
    const entries = groups.get(category);
    if (entries.length === 0) continue;
    lines.push(`## ${heading}`, '');
    for (const entry of entries) {
      lines.push(
        `### ${sentenceTitle(entry.title)} ` +
          `([#${entry.pull}](${REPOSITORY_URL}/pull/${entry.pull}))`,
        '',
        entry.summary,
        ''
      );
    }
  }
  // The 10.4.0-10.8.0 updaters predate the Restic sidecar and reject every later archive.
  lines.push(
    '## Upgrade',
    '',
    '```bash',
    `npm install -g @the-open-engine-company/zeroshot@${version}`,
    '```',
    '',
    'Versions 10.4.0 through 10.8.0 cannot update themselves: `zeroshot update` fails with ' +
      '`release archive contains unexpected entry restic` (`restic.exe` on Windows). ' +
      'Upgrade those installations once with the npm command above.',
    ''
  );
  return lines.join('\n');
}

function generateReleaseNotes({ repository, version, commit }) {
  if (!RELEASE_VERSION.test(version)) throw new Error(`invalid release version: ${version}`);
  if (!RELEASE_COMMIT.test(commit)) throw new Error(`invalid release commit: ${commit}`);
  const resolvedCommit = runGit(repository, ['rev-parse', `${commit}^{commit}`]);
  if (resolvedCommit !== commit)
    throw new Error(`release commit did not resolve exactly: ${commit}`);
  const releaseTag = `v${version}`;
  const previousTag = previousCanonicalTag(repository, commit, releaseTag);
  const commits = releaseCommits(repository, previousTag, commit);
  return {
    commits: commits.length,
    notes: renderReleaseNotes({ version, previousTag, commits }),
    previousTag,
  };
}

function run() {
  const options = parseArguments(process.argv.slice(2));
  const generated = generateReleaseNotes(options);
  fs.mkdirSync(path.dirname(options.output), { recursive: true });
  fs.writeFileSync(options.output, generated.notes, { encoding: 'utf8', flag: 'wx' });
  process.stdout.write(
    `generated release notes for ${generated.commits} merged pull requests ` +
      `since ${generated.previousTag}\n`
  );
}

function fail(error) {
  process.stderr.write(`${error.message}\n`);
  process.exitCode = 1;
}

if (require.main === module) {
  try {
    run();
  } catch (error) {
    fail(error);
  }
}

module.exports = {
  generateReleaseNotes,
  parseReleaseCommit,
  renderReleaseNotes,
  summaryFromBody,
};
