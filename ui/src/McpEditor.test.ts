import test from 'node:test';
import assert from 'node:assert/strict';
import { act, createElement, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { JSDOM } from 'jsdom';
import { createViteTestServer, installTestGlobals } from './test-support';
import type { Selection } from './mcp';

test('narrowing a server requires a selection and never broadens an empty list', async (t) => {
  const dom = new JSDOM('<div id="app"></div>');
  const { document } = dom.window;
  const restore = installTestGlobals({
    window: dom.window,
    document,
    IS_REACT_ACT_ENVIRONMENT: true,
  });
  const server = await createViteTestServer(t);
  const { McpCatalog, McpEditor } = await server.ssrLoadModule('/src/McpEditor.tsx');
  const { hasPendingEdits } = await server.ssrLoadModule('/src/pending-edits.ts');
  const root = createRoot(document.querySelector('#app')!);
  t.after(async () => {
    await act(async () => root.unmount());
    restore();
    dom.window.close();
  });
  const changes: Selection[] = [];
  function Fixture() {
    const [value, setValue] = useState<Selection>({ issues: '*' });
    return createElement(
      McpCatalog.Provider,
      { value: [{ key: 'issues', tools: ['read', 'write'] }] },
      createElement(McpEditor, {
        value,
        onChange: (next: Selection) => {
          changes.push(next);
          setValue(next);
        },
      })
    );
  }
  await act(async () => root.render(createElement(Fixture)));
  const choose = async (mode: string) =>
    act(async () => {
      const select = document.querySelector('select')!;
      select.value = mode;
      select.dispatchEvent(new dom.window.Event('change', { bubbles: true }));
    });
  const toggle = async (name: string) =>
    act(async () => {
      const label = [...document.querySelectorAll('label')].find(
        (l) => l.textContent?.trim() === name
      )!;
      label.querySelector('input')!.click();
    });
  await choose('selected');
  assert.equal(hasPendingEdits(), true);
  assert.deepEqual(changes, []);
  await toggle('read');
  assert.equal(hasPendingEdits(), false);
  await toggle('read');
  assert.deepEqual(changes, [{ issues: ['read'] }]);
  await toggle('write');
  await toggle('read');
  assert.deepEqual(changes.at(-1), { issues: ['write'] });
  await choose('all');
  assert.deepEqual(changes.at(-1), { issues: '*' });
  await toggle('issues');
  assert.deepEqual(changes.at(-1), {});
});
