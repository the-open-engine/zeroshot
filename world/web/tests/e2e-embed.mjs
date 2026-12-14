// Exercise a real parent and iframe on distinct loopback origins.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { once } from 'node:events';
import { readFileSync } from 'node:fs';

async function waitFor(read, description) {
  const deadline = Date.now() + 10000;
  while (Date.now() < deadline) {
    const result = await read();
    if (result) return result;
    await new Promise(resolve => setTimeout(resolve, 50));
  }
  throw new Error(`Timed out waiting for ${description}`);
}

export async function checkCrossOriginEmbed(cdp, mapOrigin, snapshot, canvasMetrics) {
  const repo = snapshot.factories[0];
  const parent = createServer((req, res) => {
    if (/^\/[a-z]+\.js$/.test(req.url)) {
      res.setHeader('Content-Type', 'text/javascript');
      return res.end(readFileSync(new URL('../dist/sdk/host' + req.url, import.meta.url)));
    }
    res.setHeader('Content-Type', 'text/html');
    res.end(`<!doctype html><link rel="icon" href="data:,">
      <div id="map" style="width:1200px;height:680px"></div>
      <script type="module">
      import { createWorld } from '/index.js';
      const repo = ${JSON.stringify({ id: repo.repoId, name: repo.factory }).replaceAll('<', '\\u003c')};
      const at = new Date().toISOString();
      const run = { id: 'q1', title: 'Review scope', phase: 'finished',
        repositoryId: repo.id, startedAt: new Date(Date.parse(at)-3600000).toISOString(), endedAt: at, result: 'succeeded' };
      window.viewer = createWorld(document.getElementById('map'), {
        url: '${mapOrigin}/embed.html', toolbarLink: { label: 'Connect a machine', href: '/sync/setup' },
        source(publish) {
          publish({ at, revision: 1, repositories: [repo], runs: [run] });
          return () => { window.disposed = true; };
        },
        onError: error => { throw error; },
      });
      </script>`);
  });
  parent.listen(0, '127.0.0.1');
  await once(parent, 'listening');
  try {
    await cdp.send('Page.navigate', { url: `http://127.0.0.1:${parent.address().port}/` });
    const frameId = await waitFor(async () => {
      const { frameTree } = await cdp.send('Page.getFrameTree');
      const child = frameTree.childFrames?.[0]?.frame;
      return child?.url === mapOrigin + '/embed.html' && child.id;
    }, 'SDK mount');
    const { executionContextId } = await cdp.send('Page.createIsolatedWorld', { frameId, worldName: 'world-test' });
    const inFrame = expression => cdp.eval(expression, executionContextId);
    await waitFor(() => inFrame("document.querySelector('#host-link a')?.pathname === '/sync/setup'"), 'shared toolbar link');
    await waitFor(async () => {
      const metrics = await inFrame(canvasMetrics);
      return metrics.ok && metrics.distinctColors >= 12;
    }, 'embedded canvas to paint');
    await inFrame(`document.querySelector('#scope-btn').click();`);
    await waitFor(() => inFrame(`[...document.querySelectorAll('#scope-list .pop-item')].some(row => row.querySelector('.label')?.textContent === ${JSON.stringify(repo.factory)})`), 'scope item');
    await inFrame(`[...document.querySelectorAll('#scope-list .pop-item')].find(row => row.querySelector('.label')?.textContent === ${JSON.stringify(repo.factory)}).click();`);
    await waitFor(() => inFrame(`document.querySelector('#scope-btn').textContent.includes(${JSON.stringify(repo.factory)})`), 'focus selected repository');
    assert.equal(await inFrame("document.querySelector('#drawer, [data-world-action]') === null"), true);
    assert.equal(await cdp.eval('viewer.destroy(); disposed && !frames.length'), true);
    const polls = cdp.requests.filter(r => r.url.includes('/status.json') || r.url.includes('/operations.json'));
    assert.deepEqual(polls, [], 'embedded map uses host data');
  } finally {
    parent.closeAllConnections();
    await new Promise(resolve => parent.close(resolve));
  }
}
