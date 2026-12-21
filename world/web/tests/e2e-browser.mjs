import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { appendFileSync, existsSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { checkCrossOriginEmbed } from './e2e-embed.mjs';
import { skinsFor } from './e2e-wait.mjs';

const CHROME_CANDIDATES = [
  process.env.CHROME_BIN,
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  '/usr/bin/google-chrome',
  '/usr/bin/google-chrome-stable',
  '/usr/bin/chromium',
  '/usr/bin/chromium-browser',
].filter(Boolean);

const CHROME = CHROME_CANDIDATES.find((candidate) => existsSync(candidate));
const BIN = process.argv[2];
const REPO = process.argv[3] || process.cwd();

assert.ok(BIN, 'usage: node web/tests/e2e-browser.mjs <zeroshot-world-bin> [repo]');
assert.ok(CHROME, `no Chrome or Chromium binary found (checked ${CHROME_CANDIDATES.join(', ')})`);

function waitLine(stream, re, timeoutMs = 15000, stderrBuf = () => '') {
  return new Promise((resolve, reject) => {
    let buf = '';
    const timer = setTimeout(
      () => reject(new Error(`timeout waiting for ${re}; stdout:\n${buf}\nstderr:\n${stderrBuf()}`)),
      timeoutMs,
    );
    const onData = (chunk) => {
      buf += chunk.toString('utf8');
      const m = buf.match(re);
      if (m) {
        clearTimeout(timer);
        stream.off('data', onData);
        resolve(m);
      }
    };
    stream.on('data', onData);
  });
}

class Cdp {
  constructor(ws) {
    this.ws = ws;
    this.id = 0;
    this.pending = new Map();
    this.errors = [];
    this.httpErrors = [];
    this.requests = [];
    ws.addEventListener('message', (ev) => {
      const msg = JSON.parse(ev.data);
      if (msg.id) {
        const p = this.pending.get(msg.id);
        if (p) {
          this.pending.delete(msg.id);
          if (msg.error) p.reject(new Error(JSON.stringify(msg.error)));
          else p.resolve(msg.result);
        }
        return;
      }
      if (msg.method === 'Runtime.exceptionThrown') {
        this.errors.push(`exception: ${JSON.stringify(msg.params.exceptionDetails)}`);
      } else if (msg.method === 'Runtime.consoleAPICalled' && msg.params.type === 'error') {
        this.errors.push(`console.error: ${msg.params.args.map((a) => a.value ?? a.description).join(' ')}`);
      } else if (msg.method === 'Log.entryAdded' && msg.params.entry.level === 'error') {
        this.errors.push(`log.error: ${msg.params.entry.text} (${msg.params.entry.url || ''})`);
      } else if (msg.method === 'Network.responseReceived') {
        const { url, status } = msg.params.response;
        this.requests.push({ url, status });
        if (status >= 400) this.httpErrors.push(`${status} ${url}`);
      }
    });
  }

  send(method, params = {}) {
    const id = ++this.id;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => { this.pending.delete(id); reject(new Error(`CDP timeout for ${method}`)); }, 15000);
      this.pending.set(id, { resolve: value => { clearTimeout(timer); resolve(value); }, reject: error => { clearTimeout(timer); reject(error); } });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }

  async eval(expression, contextId) {
    const res = await this.send('Runtime.evaluate', { expression, contextId, awaitPromise: true, returnByValue: true });
    if (res.exceptionDetails) throw new Error(`eval exception: ${JSON.stringify(res.exceptionDetails)}`);
    return res.result?.value;
  }
}

async function connectCdp(wsUrl) {
  const ws = new WebSocket(wsUrl);
  await new Promise((resolve, reject) => {
    ws.addEventListener('open', resolve, { once: true });
    ws.addEventListener('error', reject, { once: true });
  });
  const cdp = new Cdp(ws);
  await cdp.send('Page.enable');
  await cdp.send('Runtime.enable');
  await cdp.send('Log.enable');
  await cdp.send('Network.enable');
  return cdp;
}

async function stopChild(child) {
  if (!child) return;
  try {
    if (child.exitCode === null && child.signalCode === null) await new Promise((resolve, reject) => {
      const killTimer = setTimeout(() => child.kill('SIGKILL'), 2000);
      const deadline = setTimeout(() => reject(new Error(`child ${child.pid} did not exit during cleanup`)), 5000);
      child.once('exit', () => { clearTimeout(killTimer); clearTimeout(deadline); resolve(); });
      child.kill('SIGTERM');
    });
  } finally {
    child.stdout?.destroy();
    child.stderr?.destroy();
  }
}

const versionOut = execFileSync(BIN, ['--version'], { encoding: 'utf8' }).trim();
assert.match(versionOut, /^zeroshot-world \d+\.\d+\.\d+/, `unexpected --version output: ${versionOut}`);
console.log(`CLI version: ${versionOut}`);

const FIRST_MAP_PROBE = `
  function firstMap() {
    const labels = document.getElementById('labels');
    const loading = document.getElementById('loading-banner');
    if (labels?.textContent?.trim() && loading && getComputedStyle(loading).display === 'none') {
      performance.mark('zeroshot-first-map');
    } else requestAnimationFrame(firstMap);
  }
  requestAnimationFrame(firstMap);
`;

async function startChrome() {
  const profileDir = mkdtempSync(join(tmpdir(), 'zsw-chrome-'));
  const chromeArgs = [
    '--headless=new',
    '--remote-debugging-port=0',
    `--user-data-dir=${profileDir}`,
    '--no-first-run',
    '--no-default-browser-check',
    '--window-size=1440,900',
    '--disable-background-timer-throttling',
    '--disable-renderer-backgrounding',
    '--disable-backgrounding-occluded-windows',
  ];
  if (process.platform === 'darwin') chromeArgs.push('--use-mock-keychain');
  if (process.env.E2E_SOFTWARE_GL) chromeArgs.push('--disable-gpu', '--use-angle=swiftshader', '--enable-unsafe-swiftshader');
  if (process.platform === 'linux') chromeArgs.push('--no-sandbox', '--disable-gpu', '--disable-dev-shm-usage');
  chromeArgs.push('about:blank');
  const chrome = spawn(CHROME, chromeArgs, { stdio: ['ignore', 'pipe', 'pipe'] });
  const exited = new Promise((_, reject) => chrome.once('exit', (code, signal) => reject(new Error(`Chrome exited during startup (${code ?? signal})`))));
  try {
    const cm = await Promise.race([waitLine(chrome.stderr, /DevTools listening on (ws:\/\/\S+)/, 15000), exited]);
    return { profileDir, chrome, debugOrigin: cm[1].replace(/^ws:/, 'http:').split('/devtools')[0] };
  } catch (error) {
    await stopChild(chrome).catch(() => {});
    rmSync(profileDir, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
    throw error;
  }
}

async function launchBrowser() {
  let browser;
  for (let attempt = 1; !browser; attempt++) {
    try { browser = await startChrome(); }
    catch (error) {
      if (attempt === 3) throw error;
      console.log(`Chrome start attempt ${attempt} failed, retrying: ${error.message.split('\n')[0]}`);
    }
  }
  let page;
  for (let attempt = 0; attempt < 50 && !page; attempt++) {
    const targets = await (await fetch(`${browser.debugOrigin}/json/list`)).json();
    page = targets.find((t) => t.type === 'page');
    if (!page) await new Promise(r => setTimeout(r, 100));
  }
  assert.ok(page?.webSocketDebuggerUrl, 'no CDP page target');
  browser.cdp = await connectCdp(page.webSocketDebuggerUrl);
  await browser.cdp.send('Page.addScriptToEvaluateOnNewDocument', { source: FIRST_MAP_PROBE });
  return browser;
}

async function closeBrowser(browser) {
  const { cdp } = browser;
  if (cdp) await Promise.race([cdp.send('Browser.close').catch(() => {}), new Promise(resolve => setTimeout(resolve, 1000))]);
  cdp?.ws?.close();
  for (const pending of cdp?.pending.values() || []) pending.reject(new Error('CDP closed during cleanup'));
  cdp?.pending.clear();
  try { await stopChild(browser.chrome); } finally {
    rmSync(browser.profileDir, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  }
}

const canvasMetrics = `(() => {
  const c = document.getElementById('scene');
  if (!c || !c.width || !c.height) return { ok: false };
  const ctx = c.getContext('2d');
  const data = ctx.getImageData(0, 0, Math.min(c.width, 600), Math.min(c.height, 400)).data;
  const colors = new Set();
  for (let i = 0; i < data.length; i += 64) {
    colors.add((data[i] << 16) | (data[i + 1] << 8) | data[i + 2]);
    if (colors.size > 120) break;
  }
  const labels = document.getElementById('labels')?.textContent?.trim() || '';
  return {
    ok: true, w: c.width, h: c.height, distinctColors: colors.size,
    hasLabels: labels.length > 0, skinId: document.documentElement.dataset.skin,
    ground: document.documentElement.dataset.ground,
    firstMapMs: performance.getEntriesByName('zeroshot-first-map')[0]?.startTime,
  };
})()`;

async function checkStandalone({ cdp, baseUrl }) {
  for (const skin of skinsFor('world')) {
    cdp.errors.length = 0;
    cdp.httpErrors.length = 0;
    cdp.requests.length = 0;
    await cdp.send('Page.navigate', { url: `${baseUrl}/?skin=${skin}` });
    let stats = { ok: false };
    for (const deadline = Date.now() + 30000; Date.now() < deadline;) {
      stats = await cdp.eval(canvasMetrics);
      if (stats.ok && stats.skinId === skin && Number.isFinite(stats.firstMapMs) && stats.distinctColors >= 12) break;
      await new Promise(r => setTimeout(r, 150));
    }
    console.log(`Standalone ?skin=${skin}:`, stats);
    assert.deepEqual(cdp.errors, [], `JS/console errors on ${skin}`);
    assert.deepEqual(cdp.httpErrors, [], `HTTP errors on ${skin}`);
    assert.equal(stats.ok, true, `canvas missing for ${skin}`);
    assert.equal(stats.skinId, skin, 'requested skin rendered');
    assert.ok(Number.isFinite(stats.firstMapMs), `interactive map did not appear for ${skin}`);
    assert.ok(stats.distinctColors >= 12, `canvas appears blank for ${skin}`);
  }
}

async function checkEmbed({ cdp, baseUrl, snapshot }) {
  cdp.errors.length = 0;
  cdp.httpErrors.length = 0;
  cdp.requests.length = 0;
  await checkCrossOriginEmbed(cdp, baseUrl, snapshot, canvasMetrics);
  assert.deepEqual(cdp.errors, [], 'JS/console errors on embed.html');
  assert.deepEqual(cdp.httpErrors, [], 'HTTP errors on embed.html');
}

const STEPS = [
  ['standalone', checkStandalone],
  ['embed', checkEmbed],
];

const STEP_BUDGET_S = 20;
const only = process.env.E2E_ONLY?.split(',');
const steps = only ? STEPS.filter(([name]) => only.includes(name)) : STEPS;

const suiteStarted = Date.now();
const server = spawn(BIN, ['--port', '0', '--ready-json', REPO], { stdio: ['ignore', 'pipe', 'pipe'] });
let serverErr = '';
server.stderr.on('data', chunk => { serverErr += chunk.toString('utf8'); });
const browserReady = launchBrowser();
const timings = [];

try {
  const line = await waitLine(server.stdout, /^([^\n]+)\n/, 15000, () => serverErr);
  const ready = JSON.parse(line[1]);
  assert.equal(ready.type, 'zeroshot-world:ready');
  assert.equal(ready.schemaVersion, 1);
  const baseUrl = new URL(ready.url).origin;
  console.log(`Server listening: ${baseUrl}`);

  const fav = await fetch(`${baseUrl}/favicon.ico`);
  assert.equal(fav.status, 204, `expected /favicon.ico 204, got ${fav.status}`);

  let snapshot;
  for (let i = 0; i < 1200; i++) {
    const r = await fetch(`${baseUrl}/status.json`);
    assert.equal(r.status, 200, `expected /status.json 200, got ${r.status}`);
    snapshot = await r.json();
    if (!snapshot.loading && !snapshot.hydrating) break;
    await new Promise(r => setTimeout(r, 50));
  }
  assert.equal(snapshot.loading, undefined, 'status.json should finish loading');
  assert.equal(snapshot.hydrating, undefined, 'status.json should finish reading history');
  assert.ok(snapshot.factories.length >= 1, 'expected at least 1 factory/repo');

  const browser = await browserReady;
  const ctx = { baseUrl, snapshot, cdp: browser.cdp };
  for (const [name, run] of steps) {
    const started = Date.now();
    await ctx.cdp.send('Page.navigate', { url: 'about:blank' });
    await ctx.cdp.send('Storage.clearDataForOrigin', { origin: baseUrl, storageTypes: 'local_storage' });
    await run(ctx);
    const seconds = (Date.now() - started) / 1000;
    timings.push({ name, seconds });
    console.log(`[e2e] ${name} ${seconds.toFixed(1)}s`);
  }

  console.log(`Browser checks took ${((Date.now() - suiteStarted) / 1000).toFixed(1)}s`);
  if (process.env.CI && process.env.GITHUB_STEP_SUMMARY) {
    const table = ['| Browser step | Seconds |', '| --- | ---: |', ...timings.map(r => `| ${r.name}${r.seconds > STEP_BUDGET_S ? ' (over budget)' : ''} | ${r.seconds.toFixed(1)} |`)];
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${table.join('\n')}\n`);
  }
} finally {
  const browser = await browserReady.catch(() => null);
  await Promise.allSettled([browser ? closeBrowser(browser) : null, stopChild(server)]);
}
