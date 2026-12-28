'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { describe, it } = require('node:test');

const {
  PALETTE,
  escapeXml,
  fetchLiveMetrics,
  formatCount,
  gitBlobSha,
  normalizeVersion,
  parseArgs,
  publishToGithubBranch,
  renderDiscordBadge,
  renderDocsBadge,
  renderDynamicBadges,
  renderLicenseBadge,
  renderNpmBadge,
  renderPypiBadge,
  renderStarsBadge,
  renderStaticBadges,
  renderWebsiteBadge,
  resolveDynamicMetrics,
} = require('../../scripts/readme-badges');

const repoRoot = path.resolve(__dirname, '../..');

describe('readme-badges renderer', () => {
  it('renders hero stars badge with hand-drawn rust sketch frame and formatted count', () => {
    const svg = renderStarsBadge(2483);
    assert.match(svg, /^<svg xmlns="http:\/\/www\.w3\.org\/2000\/svg"/);
    assert.match(svg, /height="38"/);
    assert.ok(svg.includes(PALETTE.paper));
    assert.ok(svg.includes(PALETTE.rust));
    assert.ok(svg.includes('>Stars</text>'));
    assert.ok(svg.includes('2,483'));
    assert.ok(svg.includes('<title id="title">GitHub stars (2,483)</title>'));
  });

  it('renders hero Discord badge with zeroshot.sh blue sketch frame and member count', () => {
    const svg = renderDiscordBadge(259);
    assert.match(svg, /height="38"/);
    assert.ok(svg.includes(PALETTE.discord));
    assert.ok(svg.includes('Join Discord'));
    assert.ok(svg.includes('259 members'));
  });

  it('renders metadata badges with normalized version strings', () => {
    const npm = renderNpmBadge('19.0.0');
    const pypi = renderPypiBadge('19.0.0.post1');
    const license = renderLicenseBadge();

    assert.match(npm, /height="26"/);
    assert.ok(npm.includes('>npm</text>'));
    assert.ok(npm.includes('>v19.0.0</text>'));

    assert.ok(pypi.includes('>PyPI</text>'));
    assert.ok(pypi.includes('>v19.0.0.post1</text>'));

    assert.ok(license.includes('>license</text>'));
    assert.ok(license.includes('>MIT</text>'));
  });

  it('escapes XML entities and validates counts and versions', () => {
    assert.equal(escapeXml('<a & "b">'), '&lt;a &amp; &quot;b&quot;&gt;');
    assert.equal(formatCount(0), '0');
    assert.equal(formatCount(12345), '12,345');
    assert.throws(() => formatCount(-1));
    assert.throws(() => formatCount(1.5));

    assert.equal(normalizeVersion('v1.2.3'), 'v1.2.3');
    assert.equal(normalizeVersion('1.2.3'), 'v1.2.3');
    assert.throws(() => normalizeVersion(''));
    assert.throws(() => normalizeVersion('1.0 <script>'));
  });

  it('keeps checked-in static badges in docs/brand/badges/ in sync with generator', () => {
    const expected = renderStaticBadges();
    for (const [filename, svg] of Object.entries(expected)) {
      const diskPath = path.join(repoRoot, 'docs', 'brand', 'badges', filename);
      assert.equal(
        fs.readFileSync(diskPath, 'utf8'),
        svg,
        `${filename} is out of date; run: node scripts/readme-badges.js --mode static`
      );
    }
    assert.ok(renderWebsiteBadge().includes('zeroshot.sh'));
    assert.ok(renderDocsBadge().includes('Docs'));
  });
});

describe('readme-badges live fetch', () => {
  it('fetches all four dynamic sources and tolerates partial upstream failures', async () => {
    const warnings = [];
    const fetchImpl = async (url) => {
      if (url.includes('api.github.com')) {
        return { ok: true, status: 200, json: async () => ({ stargazers_count: 2501 }) };
      }
      if (url.includes('theopenengine.com')) {
        return { ok: true, status: 200, json: async () => ({ members: 264, online: 31 }) };
      }
      if (url.includes('registry.npmjs.org')) {
        return { ok: true, status: 200, json: async () => ({ version: '19.1.0' }) };
      }
      return { ok: false, status: 503, json: async () => ({}) };
    };

    const { metrics, errors } = await fetchLiveMetrics({
      fetchImpl,
      env: {},
      warn: (msg) => warnings.push(msg),
    });

    assert.deepEqual(metrics, { stars: 2501, discord: 264, npm: 'v19.1.0' });
    assert.ok(errors.pypi);
    assert.equal(warnings.length, 1);

    const rendered = renderDynamicBadges(metrics);
    assert.deepEqual(Object.keys(rendered).sort(), ['discord.svg', 'npm.svg', 'stars.svg']);
  });

  it('skips fetching overridden metrics so partial overrides succeed under --strict', async () => {
    const requestedUrls = [];
    const fetchImpl = async (url) => {
      requestedUrls.push(url);
      if (url.includes('theopenengine.com')) {
        throw new Error('Discord endpoint should not be fetched when overridden');
      }
      if (url.includes('api.github.com')) {
        return { ok: true, status: 200, json: async () => ({ stargazers_count: 2501 }) };
      }
      if (url.includes('registry.npmjs.org')) {
        return { ok: true, status: 200, json: async () => ({ version: '19.1.0' }) };
      }
      return { ok: true, status: 200, json: async () => ({ info: { version: '19.1.0' } }) };
    };

    const { metrics, errors } = await resolveDynamicMetrics(
      { discord: 264 },
      { fetchImpl, env: {} }
    );

    assert.deepEqual(metrics, { stars: 2501, discord: 264, npm: 'v19.1.0', pypi: 'v19.1.0' });
    assert.deepEqual(errors, {});
    assert.equal(requestedUrls.length, 3);
  });

  it('rejects value-taking CLI flags with missing or empty values', () => {
    assert.throws(() => parseArgs(['--publish', '--repo']), /Missing value for --repo/);
    assert.throws(() => parseArgs(['--branch', '']), /Missing value for --branch/);
    assert.throws(() => parseArgs(['--repo', '--strict']), /Missing value for --repo/);
    assert.equal(parseArgs(['--repo', 'org/repo', '--branch', 'badges']).repo, 'org/repo');
  });
});

describe('readme-badges GitHub branch publisher', () => {
  it('bootstraps an orphan readme-badges branch when ref does not exist', async () => {
    const requests = [];
    const fetchImpl = async (url, init = {}) => {
      requests.push({
        method: init.method || 'GET',
        url,
        body: init.body ? JSON.parse(init.body) : null,
      });
      if (url.endsWith('/git/ref/heads/readme-badges')) {
        return {
          ok: false,
          status: 404,
          text: async () => JSON.stringify({ message: 'Not Found' }),
        };
      }
      if (url.endsWith('/git/trees')) {
        return { ok: true, status: 201, text: async () => JSON.stringify({ sha: 'tree-1' }) };
      }
      if (url.endsWith('/git/commits')) {
        return { ok: true, status: 201, text: async () => JSON.stringify({ sha: 'commit-1' }) };
      }
      if (url.endsWith('/git/refs')) {
        return {
          ok: true,
          status: 201,
          text: async () => JSON.stringify({ ref: 'refs/heads/readme-badges' }),
        };
      }
      throw new Error(`Unexpected request: ${url}`);
    };

    const files = { 'stars.svg': renderStarsBadge(2483) };
    const result = await publishToGithubBranch(files, {
      repo: 'the-open-engine/zeroshot',
      branch: 'readme-badges',
      token: 'test-token',
      fetchImpl,
    });

    assert.deepEqual(result, { updated: true, changedFiles: ['stars.svg'], commitSha: 'commit-1' });
    const commitReq = requests.find((r) => r.url.endsWith('/git/commits'));
    assert.deepEqual(commitReq.body.parents, []);
    const treeReq = requests.find((r) => r.url.endsWith('/git/trees'));
    assert.equal(treeReq.body.base_tree, undefined);
  });

  it('skips publishing when every badge matches the existing blob sha', async () => {
    const svg = renderStarsBadge(2483);
    const sha = gitBlobSha(svg);
    const requests = [];

    const fetchImpl = async (url, init = {}) => {
      requests.push({ method: init.method || 'GET', url });
      if (url.endsWith('/git/ref/heads/readme-badges')) {
        return {
          ok: true,
          status: 200,
          text: async () => JSON.stringify({ object: { sha: 'commit-0' } }),
        };
      }
      if (url.endsWith('/git/commits/commit-0')) {
        return {
          ok: true,
          status: 200,
          text: async () => JSON.stringify({ tree: { sha: 'tree-0' } }),
        };
      }
      if (url.endsWith('/git/trees/tree-0')) {
        return {
          ok: true,
          status: 200,
          text: async () => JSON.stringify({ tree: [{ path: 'stars.svg', type: 'blob', sha }] }),
        };
      }
      throw new Error(`Unexpected write: ${url}`);
    };

    const result = await publishToGithubBranch(
      { 'stars.svg': svg },
      { repo: 'the-open-engine/zeroshot', branch: 'readme-badges', token: 'test-token', fetchImpl }
    );

    assert.deepEqual(result, { updated: false, changedFiles: [], commitSha: 'commit-0' });
    assert.equal(requests.length, 3);
  });

  it('preserves untouched badges via base_tree when only a subset changes', async () => {
    const oldStars = renderStarsBadge(2483);
    const newStars = renderStarsBadge(2490);
    const oldDiscord = renderDiscordBadge(259);
    const requests = [];

    const fetchImpl = async (url, init = {}) => {
      requests.push({
        method: init.method || 'GET',
        url,
        body: init.body ? JSON.parse(init.body) : null,
      });
      if (url.endsWith('/git/ref/heads/readme-badges')) {
        return {
          ok: true,
          status: 200,
          text: async () => JSON.stringify({ object: { sha: 'commit-0' } }),
        };
      }
      if (url.endsWith('/git/commits/commit-0')) {
        return {
          ok: true,
          status: 200,
          text: async () => JSON.stringify({ tree: { sha: 'tree-0' } }),
        };
      }
      if (url.endsWith('/git/trees/tree-0')) {
        return {
          ok: true,
          status: 200,
          text: async () =>
            JSON.stringify({
              tree: [
                { path: 'stars.svg', type: 'blob', sha: gitBlobSha(oldStars) },
                { path: 'discord.svg', type: 'blob', sha: gitBlobSha(oldDiscord) },
              ],
            }),
        };
      }
      if (url.endsWith('/git/trees')) {
        return { ok: true, status: 201, text: async () => JSON.stringify({ sha: 'tree-1' }) };
      }
      if (url.endsWith('/git/commits')) {
        return { ok: true, status: 201, text: async () => JSON.stringify({ sha: 'commit-1' }) };
      }
      if (url.endsWith('/git/refs/heads/readme-badges')) {
        return {
          ok: true,
          status: 200,
          text: async () => JSON.stringify({ object: { sha: 'commit-1' } }),
        };
      }
      throw new Error(`Unexpected request: ${url}`);
    };

    const result = await publishToGithubBranch(
      { 'stars.svg': newStars, 'discord.svg': oldDiscord },
      { repo: 'the-open-engine/zeroshot', branch: 'readme-badges', token: 'test-token', fetchImpl }
    );

    assert.deepEqual(result, { updated: true, changedFiles: ['stars.svg'], commitSha: 'commit-1' });
    const treeReq = requests.find((r) => r.method === 'POST' && r.url.endsWith('/git/trees'));
    assert.equal(treeReq.body.base_tree, 'tree-0');
    assert.equal(treeReq.body.tree.length, 1);
    assert.equal(treeReq.body.tree[0].path, 'stars.svg');
    const commitReq = requests.find((r) => r.method === 'POST' && r.url.endsWith('/git/commits'));
    assert.deepEqual(commitReq.body.parents, ['commit-0']);
  });
});
