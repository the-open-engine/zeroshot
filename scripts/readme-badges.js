#!/usr/bin/env node
'use strict';

/**
 * Render branded Zeroshot README badges (SVG) aligned with zeroshot.sh and ui/DESIGN.md.
 *
 * Hero focus badges (38px, hand-drawn sketch frames):
 *   - stars.svg   (GitHub stars — dynamic)
 *   - discord.svg (Discord community members — dynamic)
 *
 * Supporting metadata pills (26px, warm paper hairlines):
 *   - website.svg (zeroshot.sh — static)
 *   - docs.svg    (Docs — static)
 *   - npm.svg     (npm package version — dynamic)
 *   - pypi.svg    (PyPI package version — dynamic)
 *   - license.svg (MIT license — static)
 */

const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');

const REPO_SLUG = 'the-open-engine/zeroshot';
const BADGE_BRANCH = 'readme-badges';
const NPM_PACKAGE = '@the-open-engine-company/zeroshot';
const PYPI_PACKAGE = 'the-open-engine-zeroshot';

const SOURCES = {
  github: `https://api.github.com/repos/${REPO_SLUG}`,
  discord: 'https://theopenengine.com/api/discord/community',
  npm: `https://registry.npmjs.org/${NPM_PACKAGE}/latest`,
  pypi: `https://pypi.org/pypi/${PYPI_PACKAGE}/json`,
};

const FONT_SANS =
  "ui-sans-serif, -apple-system, BlinkMacSystemFont, 'Segoe UI', Helvetica, Arial, sans-serif";
const FONT_MONO =
  "ui-monospace, SFMono-Regular, 'SF Mono', Menlo, Consolas, 'Liberation Mono', monospace";

const PALETTE = {
  paper: '#FAF7F1',
  paperRustStub: '#F6EDE8',
  paperMetaStub: '#F3EFE6',
  discordStub: '#EFF1FC',
  ink: '#171411',
  inkSecondary: '#4A433A',
  muted: '#6A6053',
  hairline: '#D9D2C5',
  innerHairline: '#E4DED3',
  rust: '#C2240C',
  rustDeep: '#A81D08',
  discord: '#5865F2',
  discordDeep: '#4752C4',
};

const DYNAMIC_BADGES = ['stars', 'discord', 'npm', 'pypi'];
const STATIC_BADGES = ['website', 'docs', 'license'];

// Approximate proportional character advances (in ems) for system UI sans fonts.
// Deliberately slightly generous so badges never clip across macOS, Linux, or Windows fonts.
const SANS_CHAR_WIDTH = new Map([
  [' ', 0.28],
  ['.', 0.28],
  [',', 0.28],
  ['i', 0.26],
  ['l', 0.26],
  ['I', 0.28],
  ['j', 0.27],
  ['t', 0.36],
  ['r', 0.37],
  ['f', 0.35],
  ['J', 0.48],
  ['s', 0.52],
  ['c', 0.53],
  ['z', 0.52],
  ['a', 0.55],
  ['e', 0.55],
  ['o', 0.57],
  ['n', 0.57],
  ['u', 0.57],
  ['h', 0.57],
  ['d', 0.58],
  ['b', 0.58],
  ['p', 0.58],
  ['g', 0.57],
  ['y', 0.54],
  ['v', 0.53],
  ['k', 0.54],
  ['x', 0.53],
  ['w', 0.76],
  ['m', 0.84],
  ['W', 0.94],
  ['M', 0.86],
  ['G', 0.72],
  ['H', 0.72],
  ['D', 0.72],
  ['S', 0.64],
  ['P', 0.62],
  ['Y', 0.62],
  ['↗', 0.66],
]);

function escapeXml(value) {
  return String(value)
    .replaceAll('&', '&amp;')
    .replaceAll('<', '&lt;')
    .replaceAll('>', '&gt;')
    .replaceAll('"', '&quot;')
    .replaceAll("'", '&#39;');
}

function measureSans(text, fontSize, weight = 500) {
  const weightScale = weight >= 600 ? 1.03 : 1.0;
  let units = 0;
  for (const ch of String(text)) {
    units += SANS_CHAR_WIDTH.get(ch) ?? 0.6;
  }
  return Math.ceil(units * fontSize * weightScale);
}

function measureMono(text, fontSize) {
  return Math.ceil(String(text).length * fontSize * 0.62);
}

function formatCount(count) {
  if (!Number.isSafeInteger(count) || count < 0) {
    throw new Error(`Invalid count: ${count}`);
  }
  return count.toLocaleString('en-US');
}

function normalizeVersion(raw, { prefixV = true } = {}) {
  const trimmed = String(raw || '').trim();
  if (!trimmed || trimmed.length > 40 || !/^[0-9A-Za-z.+_-]+$/.test(trimmed)) {
    throw new Error(`Invalid version: ${raw}`);
  }
  if (!prefixV) return trimmed;
  return trimmed.startsWith('v') ? trimmed : `v${trimmed}`;
}

/**
 * Hand-drawn sketch box path matching zeroshot.sh's .sketch-frame proportions:
 * subtle organic curve on all four edges plus a faint second pen pass beneath.
 */
function sketchFramePaths(width, height) {
  const midX = +(width / 2).toFixed(1);
  const midY = +((height - 3) / 2).toFixed(1);
  const left = 3.2;
  const right = +(width - 3.2).toFixed(1);
  const top = 3.0;
  const bottom = +(height - 4.4).toFixed(1);
  const underY = +(height - 1.4).toFixed(1);
  const underMid = +(height - 0.6).toFixed(1);

  const outer = [
    `M ${left + 0.5} ${top + 0.3}`,
    `Q ${midX} ${+(top - 1.4).toFixed(1)} ${right} ${top}`,
    `Q ${+(right + 1.0).toFixed(1)} ${midY} ${+(right - 0.3).toFixed(1)} ${bottom}`,
    `Q ${midX} ${+(bottom + 1.4).toFixed(1)} ${+(left - 0.2).toFixed(1)} ${+(bottom + 0.2).toFixed(1)}`,
    `Q ${+(left - 0.9).toFixed(1)} ${midY} ${left + 0.5} ${top + 0.3} Z`,
  ].join(' ');
  const accent = `M 9 ${underY} Q ${midX} ${underMid} ${+(width - 9.5).toFixed(1)} ${+(underY - 0.3).toFixed(1)}`;
  return { outer, accent };
}

function renderHeroBadge({
  id,
  title,
  description,
  iconSvg,
  iconWidth,
  label,
  value,
  frameColor,
  labelColor,
  valueColor,
  stubFill,
  dividerColor,
  dividerOpacity = 1,
}) {
  const height = 38;
  const fontSizeLabel = 13;
  const fontSizeValue = 12.5;
  const padLeft = 14;
  const iconGap = 8;
  const midPadLeft = 14;
  const stubPadX = 14;

  const labelWidth = measureSans(label, fontSizeLabel, 600);
  const valueWidth = measureMono(value, fontSizeValue);

  const labelCenterX = +(padLeft + iconWidth + iconGap + labelWidth / 2).toFixed(1);
  const dividerX = Math.round(padLeft + iconWidth + iconGap + labelWidth + midPadLeft);
  const stubWidth = valueWidth + stubPadX * 2;
  const width = dividerX + stubWidth;
  const valueCenterX = +(dividerX + stubWidth / 2).toFixed(1);

  const { outer, accent } = sketchFramePaths(width, height);
  const clipId = `clip-${id}`;

  return [
    `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}" role="img" aria-labelledby="title desc">`,
    `  <title id="title">${escapeXml(title)}</title>`,
    `  <desc id="desc">${escapeXml(description)}</desc>`,
    '  <defs>',
    `    <clipPath id="${clipId}">`,
    `      <path d="${outer}"/>`,
    '    </clipPath>',
    '  </defs>',
    `  <g clip-path="url(#${clipId})">`,
    `    <rect x="0" y="0" width="${width}" height="${height}" fill="${PALETTE.paper}"/>`,
    `    <rect x="${dividerX}" y="0" width="${width - dividerX}" height="${height}" fill="${stubFill}"/>`,
    '  </g>',
    `  <path d="${outer}" fill="none" stroke="${frameColor}" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>`,
    `  <path d="${accent}" fill="none" stroke="${frameColor}" stroke-width="1.15" stroke-linecap="round" opacity="0.28"/>`,
    `  <line x1="${dividerX}" y1="7.5" x2="${dividerX}" y2="29.5" stroke="${dividerColor}" stroke-width="1" stroke-opacity="${dividerOpacity}"/>`,
    `  <g transform="translate(${padLeft}, 0)">${iconSvg}</g>`,
    `  <text x="${labelCenterX}" y="23.1" text-anchor="middle" fill="${labelColor}" font-family="${FONT_SANS}" font-size="${fontSizeLabel}" font-weight="600" letter-spacing="-0.01em">${escapeXml(label)}</text>`,
    `  <text x="${valueCenterX}" y="23.0" text-anchor="middle" fill="${valueColor}" font-family="${FONT_MONO}" font-size="${fontSizeValue}" font-weight="600">${escapeXml(value)}</text>`,
    '</svg>',
    '',
  ].join('\n');
}

function renderStarsBadge(stars) {
  const formatted = formatCount(stars);
  const starIcon = `<path d="M8 11.4l2.06 4.18 4.61.67-3.34 3.25.79 4.59L8 21.92l-4.12 2.17.79-4.59-3.34-3.25 4.61-.67Z" fill="${PALETTE.rust}"/>`;
  return renderHeroBadge({
    id: 'stars',
    title: `GitHub stars (${formatted})`,
    description: `zeroshot has ${formatted} stars on GitHub.`,
    iconSvg: starIcon,
    iconWidth: 16,
    label: 'Stars',
    value: formatted,
    frameColor: PALETTE.rust,
    labelColor: PALETTE.ink,
    valueColor: PALETTE.rustDeep,
    stubFill: PALETTE.paperRustStub,
    dividerColor: PALETTE.rust,
    dividerOpacity: 0.24,
  });
}

const DISCORD_ICON_PATH = [
  'M20.317 4.37a19.79 19.79 0 0 0-4.885-1.515.074.074 0 0 0-.079.037',
  'c-.211.375-.445.865-.608 1.25a18.27 18.27 0 0 0-5.487 0',
  ' 12.64 12.64 0 0 0-.618-1.25.077.077 0 0 0-.078-.037',
  ' 19.74 19.74 0 0 0-4.885 1.515.07.07 0 0 0-.032.028',
  'C.533 9.046-.32 13.58.099 18.058a.082.082 0 0 0 .031.056',
  'c2.053 1.508 4.041 2.423 5.993 3.029a.078.078 0 0 0 .084-.028',
  'c.462-.63.873-1.295 1.226-1.994a.076.076 0 0 0-.042-.106',
  ' 13.11 13.11 0 0 1-1.872-.892.077.077 0 0 1-.008-.128',
  'c.126-.094.252-.192.372-.291a.074.074 0 0 1 .078-.011',
  'c3.928 1.793 8.18 1.793 12.061 0a.074.074 0 0 1 .079.01',
  'c.12.099.246.198.373.292a.077.077 0 0 1-.007.128',
  ' 12.3 12.3 0 0 1-1.873.891.077.077 0 0 0-.041.107',
  'c.36.698.772 1.363 1.225 1.993a.076.076 0 0 0 .084.029',
  'c1.961-.607 3.95-1.522 6.002-3.029a.077.077 0 0 0 .031-.055',
  'c.5-5.177-.838-9.674-3.549-13.66a.061.061 0 0 0-.031-.029Z',
  'M8.02 15.331c-1.183 0-2.157-1.086-2.157-2.419',
  ' 0-1.333.956-2.419 2.157-2.419 1.211 0 2.176 1.095 2.157 2.419',
  ' 0 1.333-.956 2.419-2.157 2.419Z',
  'm7.975 0c-1.183 0-2.157-1.086-2.157-2.419',
  ' 0-1.333.955-2.419 2.157-2.419 1.211 0 2.176 1.095 2.157 2.419',
  ' 0 1.333-.946 2.419-2.157 2.419Z',
].join('');

function renderDiscordBadge(members) {
  const formatted = `${formatCount(members)} members`;
  // Discord mark scaled cleanly to 17x13, vertically centered around y=18.6.
  const discordIcon =
    '<g transform="translate(0, 12.1) scale(0.71)">' +
    `<path d="${DISCORD_ICON_PATH}" fill="${PALETTE.discord}"/>` +
    '</g>';
  return renderHeroBadge({
    id: 'discord',
    title: `Join zeroshot on Discord (${formatted})`,
    description: `The Open Engine Discord community has ${formatted}.`,
    iconSvg: discordIcon,
    iconWidth: 17,
    label: 'Join Discord',
    value: formatted,
    frameColor: PALETTE.discord,
    labelColor: PALETTE.discord,
    valueColor: PALETTE.discordDeep,
    stubFill: PALETTE.discordStub,
    dividerColor: PALETTE.discord,
    dividerOpacity: 0.25,
  });
}

function renderMetadataBadge({ id, title, description, label, value }) {
  const height = 26;
  const fontSizeLabel = 11.2;
  const fontSizeValue = 11.2;
  const labelPadX = 9.5;
  const valuePadX = 9.5;

  const labelWidth = measureSans(label, fontSizeLabel, 500);
  const valueWidth = measureMono(value, fontSizeValue);

  const dividerX = Math.round(labelWidth + labelPadX * 2);
  const valueStubWidth = Math.round(valueWidth + valuePadX * 2);
  const width = dividerX + valueStubWidth;
  const labelCenterX = +(dividerX / 2).toFixed(1);
  const valueCenterX = +(dividerX + valueStubWidth / 2).toFixed(1);
  const clipId = `clip-${id}`;

  return [
    `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}" role="img" aria-labelledby="title desc">`,
    `  <title id="title">${escapeXml(title)}</title>`,
    `  <desc id="desc">${escapeXml(description)}</desc>`,
    '  <defs>',
    `    <clipPath id="${clipId}">`,
    `      <rect x="0.5" y="0.5" width="${width - 1}" height="${height - 1}" rx="5"/>`,
    '    </clipPath>',
    '  </defs>',
    `  <g clip-path="url(#${clipId})">`,
    `    <rect x="0" y="0" width="${width}" height="${height}" fill="${PALETTE.paper}"/>`,
    `    <rect x="${dividerX}" y="0" width="${width - dividerX}" height="${height}" fill="${PALETTE.paperMetaStub}"/>`,
    '  </g>',
    `  <rect x="0.5" y="0.5" width="${width - 1}" height="${height - 1}" rx="5" fill="none" stroke="${PALETTE.hairline}" stroke-width="1"/>`,
    `  <line x1="${dividerX}" y1="5" x2="${dividerX}" y2="${height - 5}" stroke="${PALETTE.innerHairline}" stroke-width="1"/>`,
    `  <text x="${labelCenterX}" y="16.8" text-anchor="middle" fill="${PALETTE.muted}" font-family="${FONT_SANS}" font-size="${fontSizeLabel}" font-weight="500">${escapeXml(label)}</text>`,
    `  <text x="${valueCenterX}" y="16.8" text-anchor="middle" fill="${PALETTE.ink}" font-family="${FONT_MONO}" font-size="${fontSizeValue}" font-weight="600">${escapeXml(value)}</text>`,
    '</svg>',
    '',
  ].join('\n');
}

function renderLinkBadge({ title, description, label, iconSvg, iconWidth, trailingArrow = false }) {
  const height = 26;
  const fontSize = 11.5;
  const padLeft = 9;
  const iconGap = 6;
  const padRight = trailingArrow ? 9 : 10;
  const arrowGap = trailingArrow ? 6 : 0;
  const arrowWidth = trailingArrow ? 8 : 0;

  const labelWidth = measureSans(label, fontSize, 500);
  const labelCenterX = +(padLeft + iconWidth + iconGap + labelWidth / 2).toFixed(1);
  const arrowX = Math.round(padLeft + iconWidth + iconGap + labelWidth + arrowGap);
  const width = arrowX + arrowWidth + padRight;

  const arrowSvg = trailingArrow
    ? `  <path d="M${arrowX + 1.5} 15.6L${arrowX + 6.5} 10.6M${arrowX + 2.7} 10.6h3.8v3.8" fill="none" stroke="${PALETTE.muted}" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round"/>`
    : null;

  return [
    `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}" role="img" aria-labelledby="title desc">`,
    `  <title id="title">${escapeXml(title)}</title>`,
    `  <desc id="desc">${escapeXml(description)}</desc>`,
    `  <rect x="0.5" y="0.5" width="${width - 1}" height="${height - 1}" rx="5" fill="${PALETTE.paper}" stroke="${PALETTE.hairline}" stroke-width="1"/>`,
    `  <g transform="translate(${padLeft}, 0)">${iconSvg}</g>`,
    `  <text x="${labelCenterX}" y="16.9" text-anchor="middle" fill="${PALETTE.ink}" font-family="${FONT_SANS}" font-size="${fontSize}" font-weight="500">${escapeXml(label)}</text>`,
    arrowSvg,
    '</svg>',
    '',
  ]
    .filter((line) => line !== null)
    .join('\n');
}

function renderWebsiteBadge() {
  const globeIcon =
    `<g fill="none" stroke="${PALETTE.rust}" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round">` +
    '<circle cx="6.5" cy="13" r="5.25"/>' +
    '<ellipse cx="6.5" cy="13" rx="2.35" ry="5.25"/>' +
    '<line x1="1.5" y1="13" x2="11.5" y2="13"/>' +
    '</g>';
  return renderLinkBadge({
    title: 'zeroshot.sh',
    description: 'Visit the zeroshot website at zeroshot.sh.',
    label: 'zeroshot.sh',
    iconSvg: globeIcon,
    iconWidth: 13,
    trailingArrow: true,
  });
}

function renderDocsBadge() {
  const docIcon =
    `<g transform="translate(0, 6.2) scale(0.56)">` +
    `<path d="M14 2H6c-1.1 0-2 .9-2 2v16c0 1.1.9 2 2 2h12c1.1 0 2-.9 2-2V8l-6-6zm2 16H8v-2h8v2zm0-4H8v-2h8v2zm-3-5V3.5L18.5 9H13z" fill="${PALETTE.inkSecondary}"/>` +
    '</g>';
  return renderLinkBadge({
    title: 'zeroshot documentation',
    description: 'Read the zeroshot documentation at zeroshot.sh/docs.',
    label: 'Docs',
    iconSvg: docIcon,
    iconWidth: 12,
  });
}

function renderNpmBadge(version) {
  const normalized = normalizeVersion(version, { prefixV: true });
  return renderMetadataBadge({
    id: 'npm',
    title: `npm ${normalized}`,
    description: `Latest @the-open-engine-company/zeroshot version on npm is ${normalized}.`,
    label: 'npm',
    value: normalized,
  });
}

function renderPypiBadge(version) {
  const normalized = normalizeVersion(version, { prefixV: true });
  return renderMetadataBadge({
    id: 'pypi',
    title: `PyPI ${normalized}`,
    description: `Latest the-open-engine-zeroshot version on PyPI is ${normalized}.`,
    label: 'PyPI',
    value: normalized,
  });
}

function renderLicenseBadge() {
  return renderMetadataBadge({
    id: 'license',
    title: 'License: MIT',
    description: 'zeroshot is released under the MIT license.',
    label: 'license',
    value: 'MIT',
  });
}

async function fetchJson(url, { headers = {}, fetchImpl = fetch, timeoutMs = 8000 } = {}) {
  const response = await fetchImpl(url, {
    headers: {
      accept: 'application/json',
      'user-agent': 'zeroshot-readme-badges',
      ...headers,
    },
    signal: AbortSignal.timeout(timeoutMs),
  });
  if (!response.ok) {
    throw new Error(`${url} returned HTTP ${response.status}`);
  }
  return response.json();
}

async function fetchLiveMetrics({
  fetchImpl = fetch,
  env = process.env,
  warn = console.warn,
  skip = [],
} = {}) {
  const skipped = new Set(skip);
  const token = env.GH_TOKEN || env.GITHUB_TOKEN || '';
  const githubHeaders = token
    ? { accept: 'application/vnd.github+json', authorization: `Bearer ${token}` }
    : { accept: 'application/vnd.github+json' };

  const tasks = [
    [
      'stars',
      async () => {
        const data = await fetchJson(SOURCES.github, { headers: githubHeaders, fetchImpl });
        if (!Number.isSafeInteger(data.stargazers_count) || data.stargazers_count < 0) {
          throw new Error('Invalid stargazers_count');
        }
        return data.stargazers_count;
      },
    ],
    [
      'discord',
      async () => {
        const data = await fetchJson(SOURCES.discord, { fetchImpl });
        if (!Number.isSafeInteger(data.members) || data.members <= 0) {
          throw new Error('Invalid Discord member count');
        }
        return data.members;
      },
    ],
    [
      'npm',
      async () => {
        const data = await fetchJson(SOURCES.npm, { fetchImpl });
        return normalizeVersion(data.version, { prefixV: true });
      },
    ],
    [
      'pypi',
      async () => {
        const data = await fetchJson(SOURCES.pypi, { fetchImpl });
        return normalizeVersion(data?.info?.version, { prefixV: true });
      },
    ],
  ].filter(([name]) => !skipped.has(name));

  const metrics = {};
  const errors = {};
  await Promise.all(
    tasks.map(async ([name, fn]) => {
      try {
        metrics[name] = await fn();
      } catch (error) {
        errors[name] = error.message;
        warn(`[readme-badges] Failed to fetch ${name}: ${error.message}`);
      }
    })
  );
  return { metrics, errors };
}

function renderDynamicBadges(metrics) {
  const rendered = {};
  if (metrics.stars !== undefined) rendered['stars.svg'] = renderStarsBadge(metrics.stars);
  if (metrics.discord !== undefined) rendered['discord.svg'] = renderDiscordBadge(metrics.discord);
  if (metrics.npm !== undefined) rendered['npm.svg'] = renderNpmBadge(metrics.npm);
  if (metrics.pypi !== undefined) rendered['pypi.svg'] = renderPypiBadge(metrics.pypi);
  return rendered;
}

function renderStaticBadges() {
  return {
    'website.svg': renderWebsiteBadge(),
    'docs.svg': renderDocsBadge(),
    'license.svg': renderLicenseBadge(),
  };
}

function writeBadges(outputDir, files) {
  fs.mkdirSync(outputDir, { recursive: true });
  const written = [];
  for (const [filename, content] of Object.entries(files)) {
    const filePath = path.join(outputDir, filename);
    fs.writeFileSync(filePath, content, 'utf8');
    written.push(filePath);
  }
  return written;
}

function gitBlobSha(content) {
  const bytes = Buffer.from(content, 'utf8');
  return crypto.createHash('sha1').update(`blob ${bytes.length}\0`).update(bytes).digest('hex');
}

async function githubApi(endpoint, { token, method = 'GET', body, fetchImpl = fetch } = {}) {
  if (!token) throw new Error('GH_TOKEN or GITHUB_TOKEN is required to publish badges');
  const headers = {
    accept: 'application/vnd.github+json',
    authorization: `Bearer ${token}`,
    'user-agent': 'zeroshot-readme-badges',
    'x-github-api-version': '2022-11-28',
  };
  const init = { method, headers, signal: AbortSignal.timeout(15000) };
  if (body !== undefined) {
    headers['content-type'] = 'application/json';
    init.body = JSON.stringify(body);
  }
  const response = await fetchImpl(`https://api.github.com${endpoint}`, init);
  const text = await response.text();
  const parsed = text ? JSON.parse(text) : null;
  return { status: response.status, ok: response.ok, data: parsed };
}

async function readExistingBadgeTree({ repo, branch, token, fetchImpl = fetch }) {
  const ref = await githubApi(`/repos/${repo}/git/ref/heads/${encodeURIComponent(branch)}`, {
    token,
    fetchImpl,
  });
  if (ref.status === 404) {
    return { parentSha: null, baseTreeSha: null, existingBlobs: {} };
  }
  if (!ref.ok) {
    throw new Error(`Failed to read ${branch} ref (HTTP ${ref.status})`);
  }
  const parentSha = ref.data.object.sha;
  const commit = await githubApi(`/repos/${repo}/git/commits/${parentSha}`, { token, fetchImpl });
  if (!commit.ok) {
    throw new Error(`Failed to read ${branch} commit (HTTP ${commit.status})`);
  }
  const baseTreeSha = commit.data.tree.sha;
  const tree = await githubApi(`/repos/${repo}/git/trees/${baseTreeSha}`, { token, fetchImpl });
  if (!tree.ok) {
    throw new Error(`Failed to read ${branch} tree (HTTP ${tree.status})`);
  }
  const existingBlobs = {};
  for (const entry of tree.data.tree || []) {
    if (entry.type === 'blob' && entry.path) existingBlobs[entry.path] = entry.sha;
  }
  return { parentSha, baseTreeSha, existingBlobs };
}

async function publishToGithubBranch(
  files,
  {
    repo = REPO_SLUG,
    branch = BADGE_BRANCH,
    token = process.env.GH_TOKEN || process.env.GITHUB_TOKEN || '',
    message = 'chore(badges): update README badges',
    fetchImpl = fetch,
  } = {}
) {
  const { parentSha, baseTreeSha, existingBlobs } = await readExistingBadgeTree({
    repo,
    branch,
    token,
    fetchImpl,
  });

  const changedEntries = [];
  for (const [filename, content] of Object.entries(files)) {
    if (existingBlobs[filename] !== gitBlobSha(content)) {
      changedEntries.push({ path: filename, mode: '100644', type: 'blob', content });
    }
  }
  if (changedEntries.length === 0) {
    return { updated: false, changedFiles: [], commitSha: parentSha };
  }

  const treeBody = baseTreeSha
    ? { base_tree: baseTreeSha, tree: changedEntries }
    : { tree: changedEntries };
  const newTree = await githubApi(`/repos/${repo}/git/trees`, {
    token,
    method: 'POST',
    body: treeBody,
    fetchImpl,
  });
  if (!newTree.ok) throw new Error(`Failed to create badge tree (HTTP ${newTree.status})`);

  const newCommit = await githubApi(`/repos/${repo}/git/commits`, {
    token,
    method: 'POST',
    body: { message, tree: newTree.data.sha, parents: parentSha ? [parentSha] : [] },
    fetchImpl,
  });
  if (!newCommit.ok) throw new Error(`Failed to create badge commit (HTTP ${newCommit.status})`);

  const refUpdate = parentSha
    ? await githubApi(`/repos/${repo}/git/refs/heads/${encodeURIComponent(branch)}`, {
        token,
        method: 'PATCH',
        body: { sha: newCommit.data.sha, force: false },
        fetchImpl,
      })
    : await githubApi(`/repos/${repo}/git/refs`, {
        token,
        method: 'POST',
        body: { ref: `refs/heads/${branch}`, sha: newCommit.data.sha },
        fetchImpl,
      });
  if (!refUpdate.ok) {
    throw new Error(`Failed to update ${branch} ref (HTTP ${refUpdate.status})`);
  }

  return {
    updated: true,
    changedFiles: changedEntries.map((entry) => entry.path),
    commitSha: newCommit.data.sha,
  };
}

function requireFlagValue(argv, index, flag) {
  const value = argv[index + 1];
  if (value === undefined || value.trim() === '' || value.startsWith('--')) {
    throw new Error(`Missing value for ${flag}`);
  }
  return value;
}

function parseArgs(argv) {
  const args = {
    mode: 'dynamic',
    outDir: null,
    strict: false,
    publish: false,
    repo: process.env.GITHUB_REPOSITORY || REPO_SLUG,
    branch: BADGE_BRANCH,
    stars: null,
    discord: null,
    npm: null,
    pypi: null,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const token = argv[i];
    if (token === '--mode') args.mode = requireFlagValue(argv, i++, token);
    else if (token === '--out') args.outDir = requireFlagValue(argv, i++, token);
    else if (token === '--strict') args.strict = true;
    else if (token === '--publish') args.publish = true;
    else if (token === '--repo') args.repo = requireFlagValue(argv, i++, token);
    else if (token === '--branch') args.branch = requireFlagValue(argv, i++, token);
    else if (token === '--stars') args.stars = Number(requireFlagValue(argv, i++, token));
    else if (token === '--discord') args.discord = Number(requireFlagValue(argv, i++, token));
    else if (token === '--npm') args.npm = requireFlagValue(argv, i++, token);
    else if (token === '--pypi') args.pypi = requireFlagValue(argv, i++, token);
    else throw new Error(`Unknown argument: ${token}`);
  }
  return args;
}

async function resolveDynamicMetrics(overrides, options = {}) {
  const overriddenKeys = Object.keys(overrides);
  if (DYNAMIC_BADGES.every((name) => overrides[name] !== undefined)) {
    return { metrics: { ...overrides }, errors: {} };
  }
  const fetched = await fetchLiveMetrics({ ...options, skip: overriddenKeys });
  return {
    metrics: { ...fetched.metrics, ...overrides },
    errors: fetched.errors,
  };
}

async function main(argv = process.argv.slice(2)) {
  const args = parseArgs(argv);
  const repoRoot = path.resolve(__dirname, '..');

  if (args.mode === 'static') {
    const outDir = args.outDir || path.join(repoRoot, 'docs', 'brand', 'badges');
    const files = renderStaticBadges();
    const written = writeBadges(outDir, files);
    console.log(`Wrote ${written.length} static badges to ${outDir}`);
    return;
  }

  if (args.mode !== 'dynamic' && args.mode !== 'all') {
    throw new Error(`Unsupported mode: ${args.mode} (expected static, dynamic, or all)`);
  }

  const outDir = args.outDir || path.join(repoRoot, 'docs', 'brand', 'badges');
  const overrides = {};
  if (args.stars !== null) overrides.stars = args.stars;
  if (args.discord !== null) overrides.discord = args.discord;
  if (args.npm !== null) overrides.npm = args.npm;
  if (args.pypi !== null) overrides.pypi = args.pypi;

  const { metrics, errors } = await resolveDynamicMetrics(overrides);

  const files = {
    ...(args.mode === 'all' ? renderStaticBadges() : {}),
    ...renderDynamicBadges(metrics),
  };

  if (Object.keys(files).length === 0) {
    throw new Error('No badges could be rendered.');
  }
  if (args.strict && Object.keys(errors).length > 0) {
    throw new Error(`Strict mode failed for: ${Object.keys(errors).join(', ')}`);
  }

  if (args.outDir || !args.publish) {
    const written = writeBadges(outDir, files);
    console.log(`Wrote ${written.length} badge(s) to ${outDir}`);
  }

  if (args.publish) {
    const result = await publishToGithubBranch(files, {
      repo: args.repo,
      branch: args.branch,
    });
    if (result.updated) {
      console.log(
        `Published ${result.changedFiles.join(', ')} to ${args.repo}@${args.branch} (${result.commitSha.slice(0, 12)})`
      );
    } else {
      console.log(`Badges on ${args.repo}@${args.branch} are already up to date.`);
    }
  }
}

if (require.main === module) {
  main().catch((error) => {
    console.error(error.message || error);
    process.exitCode = 1;
  });
}

module.exports = {
  BADGE_BRANCH,
  DYNAMIC_BADGES,
  PALETTE,
  SOURCES,
  STATIC_BADGES,
  escapeXml,
  fetchLiveMetrics,
  formatCount,
  gitBlobSha,
  measureMono,
  measureSans,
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
  sketchFramePaths,
};
