import test from 'node:test';
import assert from 'node:assert/strict';
import { act, createElement, useState } from 'react';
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
    requestAnimationFrame: (callback: () => void) => setImmediate(callback),
  });
  const server = await createViteTestServer(t);
  const { McpCatalog, McpEditor } = await server.ssrLoadModule('/src/McpEditor.tsx');
  const { McpDraftProvider } = await server.ssrLoadModule('/src/inspector-drafts.tsx');
  const { hasPendingEdits, flushPendingEdits } =
    await server.ssrLoadModule('/src/pending-edits.ts');
  const { createRoot } = await import('react-dom/client');
  const root = createRoot(document.querySelector('#app')!);
  t.after(async () => {
    await act(async () => root.unmount());
    restore();
    dom.window.close();
  });
  const changes: Selection[] = [];
  function Fixture({
    node,
    open = true,
    local = false,
  }: {
    node: string;
    open?: boolean;
    local?: boolean;
  }) {
    const [value, setValue] = useState<Selection>({ issues: '*' });
    const profile = {
      graph: {
        root: {
          kind: 'seq',
          name: 'root',
          children: [
            { kind: 'step', name: 'a' },
            { kind: 'step', name: 'b' },
          ],
        },
      },
      runtime: { nodes: { a: { kind: 'agent', mcp: value }, b: { kind: 'agent' } } },
    };
    return createElement(
      McpCatalog.Provider,
      { value: local ? undefined : [{ key: 'issues', tools: ['read', 'write'] }] },
      createElement(
        McpDraftProvider,
        { document: profile, node },
        open &&
          createElement(McpEditor, {
            key: node,
            value: node === 'a' ? value : {},
            onChange: (next: Selection) => {
              changes.push(next);
              setValue(next);
            },
          })
      )
    );
  }
  const show = (node: string, open = true, local = false, key = 1) =>
    act(async () => root.render(createElement(Fixture, { node, open, local, key })));
  await show('a');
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
  await show('b');
  assert.equal(document.querySelector('select'), null);
  await assert.rejects(flushPendingEdits(), /Finish or cancel/);
  await show('a', false);
  assert.equal(hasPendingEdits(), true);
  await show('a');
  assert.equal(document.querySelector('select')?.value, 'selected');
  assert.equal(document.querySelector('details')?.open, true);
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

  await show('a', true, true);
  const field = () => document.querySelector<HTMLInputElement>('input:not([type=checkbox])')!;
  const type = (value: string) =>
    act(async () => {
      Object.getOwnPropertyDescriptor(dom.window.HTMLInputElement.prototype, 'value')!.set!.call(
        field(),
        value
      );
      field().dispatchEvent(new dom.window.Event('input', { bubbles: true }));
    });
  await type('personal');
  await show('b', true, true);
  assert.equal(field().value, '');
  await show('a', true, true);
  assert.equal(field().value, 'personal');
  await act(async () => document.querySelector('button')!.click());
  await type('list_items');
  await show('a', false, true);
  await show('a', true, true);
  assert.equal(field().value, 'list_items');
  assert.equal(hasPendingEdits(), true);
  await show('a', true, true, 2);
  assert.equal(hasPendingEdits(), false);
  assert.equal(field().value, '');
  assert.equal(document.querySelector('select')?.value, 'all');
});
