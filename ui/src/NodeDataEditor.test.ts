import test, { type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { type Document, type GraphNode } from './domain';
import { createViteTestServer } from './test-support';
import { installTestGlobals } from './test-support';
import { JSDOM } from 'jsdom';
import { act } from 'react';
import { createRoot } from 'react-dom/client';

async function editor(t: TestContext) {
  const server = await createViteTestServer(t);
  return server.ssrLoadModule('/src/NodeDataEditor.tsx');
}

test('rapid data edits reject visibly while the first request owns the lock, then allow retry', async (t) => {
  const { withDataEditLock } = await editor(t);
  const pending = { current: false };
  const writes: string[] = [];
  let finish!: () => void;
  const response = new Promise<void>((resolve) => {
    finish = resolve;
  });
  const first = withDataEditLock(pending, async () => {
    await response;
    writes.push('kitPath');
  });
  const second = () =>
    withDataEditLock(pending, async () => {
      writes.push('checklistPath');
    });
  assert.equal(pending.current, true);
  await assert.rejects(second(), /still applying.*retry this edit/);
  assert.equal(pending.current, true, 'A rejected overlap must not unlock the first request');
  assert.deepEqual(writes, []);
  finish();
  await first;
  assert.equal(pending.current, false);
  await second();
  assert.deepEqual(writes, ['kitPath', 'checklistPath']);
});

test('failed data requests release the lock without swallowing their error', async (t) => {
  const { withDataEditLock } = await editor(t);
  const pending = { current: false };
  await assert.rejects(
    withDataEditLock(pending, async () => {
      throw new Error('Native source is unavailable');
    }),
    /Native source is unavailable/
  );
  assert.equal(pending.current, false);
  let retried = false;
  await withDataEditLock(pending, async () => {
    retried = true;
  });
  assert.equal(retried, true);
});

test('the saved-profile result picker resolves schemas and sends the reference-only connection', async (t) => {
  const dom = new JSDOM('<div id="root"></div>');
  const restore = installTestGlobals({
    window: dom.window,
    document: dom.window.document,
    HTMLElement: dom.window.HTMLElement,
    IS_REACT_ACT_ENVIRONMENT: true,
  });
  const server = await createViteTestServer(t);
  const { NodeDataEditor } = await server.ssrLoadModule('/src/NodeDataEditor.tsx');
  const { AuthoringProvider } = await server.ssrLoadModule('/src/AuthoringProvider.tsx');
  const schema = {
    kind: 'record',
    fields: { reply: { type: { kind: 'string' }, required: true } },
  };
  const consumer: GraphNode = {
    kind: 'step',
    name: 'summary',
    input: schema,
    output: { kind: 'null' },
    inputBindings: [],
    writeBindings: [],
  };
  const document: Document = {
    name: 'support',
    graph: {
      profile: 'test',
      policy: {},
      initialInput: { kind: 'null' },
      root: {
        kind: 'seq',
        name: 'root',
        state: { kind: 'record', fields: {} },
        children: [{ kind: 'profile', name: 'replies', profile: 'ticket-replies' }, consumer],
      },
    },
    runtime: { harness: '', provider: '', nodes: {} },
  };
  const before = structuredClone(document);
  const actions: unknown[] = [];
  const authoring = {
    profileOutputs: async () => ({
      replies: [{ path: ['data', 'text'], type: { kind: 'string' } }],
    }),
    data: async (content: Document, action: unknown) => {
      assert.deepEqual(content, before);
      actions.push(action);
      return content;
    },
  };
  const root = createRoot(dom.window.document.getElementById('root')!);
  try {
    await act(async () =>
      root.render(
        createElement(
          AuthoringProvider,
          { value: authoring },
          createElement(NodeDataEditor, {
            document,
            node: consumer,
            edit: () => {},
            openJson: () => {},
            selectNode: () => {},
          })
        )
      )
    );
    const select = dom.window.document.querySelector<HTMLSelectElement>(
      'select[aria-label="Source for reply"]'
    )!;
    const option = [...select.options].find(
      (option) => option.textContent === 'replies · data › text'
    );
    assert.ok(option);
    await act(async () => {
      select.value = option.value;
      select.dispatchEvent(new dom.window.Event('change', { bubbles: true }));
    });
    assert.deepEqual(actions, [
      {
        kind: 'connect',
        target: { node: 'summary', input: 'reply' },
        source: { kind: 'node_output', node: 'replies', channel: 'out', path: ['data', 'text'] },
      },
    ]);
    assert.deepEqual(document, before);
  } finally {
    await act(async () => root.unmount());
    restore();
    dom.window.close();
  }
});

test('a saved-profile step lists what later steps can read, and says so once the host answered', async (t) => {
  const dom = new JSDOM('<div id="root"></div>');
  const restore = installTestGlobals({
    window: dom.window,
    document: dom.window.document,
    HTMLElement: dom.window.HTMLElement,
    IS_REACT_ACT_ENVIRONMENT: true,
  });
  const server = await createViteTestServer(t);
  const { NodeDataEditor } = await server.ssrLoadModule('/src/NodeDataEditor.tsx');
  const { AuthoringProvider } = await server.ssrLoadModule('/src/AuthoringProvider.tsx');
  const call: GraphNode = { kind: 'profile', name: 'replies', profile: 'ticket-replies' };
  const document: Document = {
    name: 'support',
    graph: {
      profile: 'test',
      policy: {},
      initialInput: { kind: 'null' },
      root: { kind: 'seq', name: 'root', state: { kind: 'record', fields: {} }, children: [call] },
    },
    runtime: { harness: '', provider: '', nodes: {} },
  };
  const section = () =>
    dom.window.document.querySelector('section[aria-label="Outputs"]')!.textContent ?? '';
  const root = createRoot(dom.window.document.getElementById('root')!);
  // The host's answer is held back first: nothing is claimed about results before it arrives.
  let answer!: (outputs: Record<string, unknown[]>) => void;
  const show = (outputs: Promise<Record<string, unknown[]>>) =>
    act(async () =>
      root.render(
        createElement(
          AuthoringProvider,
          { value: { profileOutputs: () => outputs } },
          createElement(NodeDataEditor, {
            document: structuredClone(document),
            node: call,
            edit: () => {},
            openJson: () => {},
            selectNode: () => {},
          })
        )
      )
    );
  try {
    await show(new Promise((resolve) => (answer = resolve)));
    assert.equal(section(), 'Outputs');
    await act(async () => answer({ replies: [{ path: ['text'], type: { kind: 'string' } }] }));
    assert.match(section(), /What later steps can read of the saved profile’s result\./);
    assert.match(section(), /text · /);
    await show(Promise.resolve({ replies: [] }));
    assert.match(
      section(),
      /returns nothing later steps can read\. They see the files it changed\./
    );
  } finally {
    await act(async () => root.unmount());
    restore();
    dom.window.close();
  }
});

test('input and run-output source pickers explicitly disable every edit control while applying', async (t) => {
  const { BoundFields } = await editor(t);
  const schema = {
    kind: 'record',
    fields: {
      kitPath: { required: true, type: { kind: 'string' } },
      checklistPath: { required: true, type: { kind: 'string' } },
    },
  };
  for (const title of ['Inputs', 'Outputs']) {
    const node: GraphNode = {
      kind: title === 'Inputs' ? 'verifier' : 'succeed',
      name: 'review',
      input: schema,
      output: schema,
      inputBindings: [],
      bindings: [],
    };
    const document: Document = {
      name: 'launch',
      graph: {
        profile: 'test',
        policy: {},
        initialInput: schema,
        root: { kind: 'seq', name: 'run', state: schema, children: [node], promotedStatePaths: [] },
      },
      runtime: { harness: '', provider: '', size: 'small', nodes: {} },
    };
    const props = {
      title,
      document,
      node,
      change: async () => {},
      rename: () => {},
      raw: () => {},
    };
    const pending = renderToStaticMarkup(createElement(BoundFields, { ...props, busy: true }));
    const controls = pending.match(/<(?:select|input|button)\b[^>]*>/g)!;
    const sourceSelects = controls.filter((control) => control.startsWith('<select'));
    assert.equal(sourceSelects.length, 3);
    assert.ok(sourceSelects.every((control) => control.includes('disabled=""')));
    assert.ok(
      controls
        .filter((control) => /aria-label="(?:Remove|Input|Output) /.test(control))
        .every((control) => control.includes('disabled=""'))
    );
    const ready = renderToStaticMarkup(createElement(BoundFields, { ...props, busy: false }));
    assert.ok(
      (ready.match(/<select\b[^>]*>/g) ?? []).every((control) => !control.includes('disabled'))
    );
  }
});
