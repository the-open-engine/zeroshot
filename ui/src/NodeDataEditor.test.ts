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

test('request inputs allow structured selections while preserving the required text field', async (t) => {
  const server = await createViteTestServer(t);
  const { NodeDataEditor } = await server.ssrLoadModule('/src/NodeDataEditor.tsx');
  const { AuthoringProvider } = await server.ssrLoadModule('/src/AuthoringProvider.tsx');
  const node: GraphNode = {
    kind: 'verifier',
    name: 'ask',
    worker: 'builtin.request.ask@1',
    input: {
      kind: 'record',
      fields: {
        text: { required: true, type: { kind: 'string' } },
        issues: { required: true, type: { kind: 'array', items: { kind: 'string' } } },
      },
    },
    output: { kind: 'null' },
    inputBindings: [],
    writeBindings: [],
  };
  const document: Document = {
    name: 'approval',
    graph: {
      profile: 'approval',
      policy: {},
      initialInput: { kind: 'null' },
      root: { kind: 'seq', name: 'root', state: { kind: 'record', fields: {} }, children: [node] },
    },
    runtime: { harness: '', provider: '', nodes: { ask: { kind: 'request' } } },
  };
  const html = renderToStaticMarkup(
    createElement(
      AuthoringProvider,
      { value: {} },
      createElement(NodeDataEditor, {
        document,
        node,
        edit: () => {},
        openJson: () => {},
        selectNode: () => {},
      })
    )
  );
  const dom = new JSDOM(html);
  try {
    const page = dom.window.document;
    assert.equal(
      page.querySelector<HTMLInputElement>('[aria-label="Input text name"]')?.disabled,
      true
    );
    assert.equal(page.querySelector('[aria-label="Remove input text"]'), null);
    assert.equal(
      page.querySelector<HTMLInputElement>('[aria-label="Input issues name"]')?.disabled,
      false
    );
    assert.ok(page.querySelector('[aria-label="Remove input issues"]'));
    assert.ok(page.querySelector('[aria-label="Add input from"]'));
  } finally {
    dom.window.close();
  }
});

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
    assert.match(
      section(),
      /What later steps can read: the results the saved profile returns every time/
    );
    assert.match(section(), /text · /);
    await show(Promise.resolve({ replies: [] }));
    assert.match(
      section(),
      /Later steps can read no result of the saved profile.* They see the files it changed\./
    );
  } finally {
    await act(async () => root.unmount());
    restore();
    dom.window.close();
  }
});

test('a draft the host cannot read yet raises nothing and keeps what was read of a saved profile', async (t) => {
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
  const { hasPendingEdits } = await server.ssrLoadModule('/src/pending-edits.ts');
  const state = { kind: 'record', fields: {} };
  const consumer: GraphNode = {
    kind: 'step',
    name: 'summary',
    input: { kind: 'record', fields: { reply: { type: { kind: 'string' }, required: true } } },
    output: { kind: 'null' },
    inputBindings: [],
    writeBindings: [],
  };
  const draft = (profile: string, ...more: GraphNode[]): Document => ({
    name: 'support',
    graph: {
      profile: 'test',
      policy: {},
      initialInput: { kind: 'null' },
      root: {
        kind: 'seq',
        name: 'root',
        state,
        children: [{ kind: 'profile', name: 'replies', profile }, consumer, ...more],
      },
    },
    runtime: { harness: '', provider: '', nodes: {} },
  });
  const page = dom.window.document;
  const root = createRoot(page.getElementById('root')!);
  // Edits the editor sends to the host.
  const sent: unknown[] = [];
  const data = async (document: Document, action: unknown) => {
    sent.push(action);
    return document;
  };
  const show = (document: Document, node: GraphNode, profileOutputs: () => Promise<unknown>) =>
    act(async () =>
      root.render(
        createElement(
          AuthoringProvider,
          { value: { profileOutputs, data } },
          // As in the inspector: another step opens a new panel.
          createElement(NodeDataEditor, {
            key: node.name,
            document,
            node,
            edit: () => {},
            openJson: () => {},
            selectNode: () => {},
          })
        )
      )
    );
  const offered = () =>
    [...page.querySelectorAll<HTMLOptionElement>('select[aria-label="Source for reply"] option')]
      .map((option) => option.textContent)
      .filter((label) => label?.startsWith('replies'));
  const unreadable = async () => {
    throw new Error('Invalid profile JSON: a non-empty list is empty');
  };
  try {
    await show(draft('ticket-replies'), consumer, async () => ({
      replies: [{ path: ['text'], type: { kind: 'string' } }],
    }));
    assert.deepEqual(offered(), ['replies · text']);
    // The saved profile's results are something to receive: a step that takes nothing yet is
    // told to add an input, not sent to the run inputs.
    const idle = { ...consumer, name: 'idle', input: state } as GraphNode;
    await show(draft('ticket-replies', idle), idle, async () => ({
      replies: [{ path: ['text'], type: { kind: 'string' } }],
    }));
    const notes = [...page.querySelectorAll('[role="note"]')].map((note) => note.textContent);
    assert.equal(notes.length, 1);
    assert.match(notes[0]!, /This step receives nothing yet\. Add an input/);

    // A group still without steps: the host cannot read the draft. Nobody did anything wrong.
    const group = { kind: 'choice', name: 'route', state, branches: [] } as GraphNode;
    await show(draft('ticket-replies', group), consumer, unreadable);
    assert.equal(page.querySelector('[role="alert"]')?.textContent, undefined);
    assert.deepEqual(offered(), ['replies · text']);
    // Connecting it needs the same reading of the draft: the editor says what to do first.
    const select = page.querySelector<HTMLSelectElement>('select[aria-label="Source for reply"]')!;
    await act(async () => {
      select.value = [...select.options].find(
        (option) => option.textContent === 'replies · text'
      )!.value;
      select.dispatchEvent(new dom.window.Event('change', { bubbles: true }));
    });
    assert.match(
      page.querySelector('[role="alert"]')?.textContent ?? '',
      /can be connected once the profile is complete\. Give every group a step first/
    );
    await show(draft('ticket-replies', group), group, unreadable);
    assert.equal(page.querySelector('[role="alert"]')?.textContent, undefined);

    // Before the host answered, the editor waits for its reading of the draft as it is now.
    const choose = (label: string, picker = 'Source for reply') =>
      act(async () => {
        const select = page.querySelector<HTMLSelectElement>(`select[aria-label="${picker}"]`)!;
        select.value = [...select.options].find((option) => option.textContent === label)!.value;
        select.dispatchEvent(new dom.window.Event('change', { bubbles: true }));
      });
    const later = () => {
      const answer = {} as { resolve: (value: unknown) => void; reject: (error: Error) => void };
      const promise = new Promise((resolve, reject) => Object.assign(answer, { resolve, reject }));
      return { ...answer, read: () => promise };
    };
    const refused = later();
    await show(draft('ticket-replies', group), consumer, refused.read);
    await choose('replies · text');
    assert.equal(page.querySelector('[role="alert"]')?.textContent, undefined);
    // Meanwhile the edit is pending, so saving waits for it instead of leaving it out.
    assert.equal(hasPendingEdits(), true);
    await act(async () => refused.reject(new Error('Invalid profile JSON')));
    assert.match(page.querySelector('[role="alert"]')?.textContent ?? '', /once the profile is/);
    assert.deepEqual(sent, []);
    assert.equal(hasPendingEdits(), false);
    const answered = later();
    await show(draft('ticket-replies'), consumer, answered.read);
    await choose('replies · text');
    assert.deepEqual(sent, []);
    await act(async () =>
      answered.resolve({ replies: [{ path: ['text'], type: { kind: 'string' } }] })
    );
    assert.equal(sent.length, 1);
    sent.length = 0;

    // A list the saved profile returns, chosen as what a "for each" group works through, needs
    // the same reading.
    const each = {
      kind: 'map',
      name: 'each',
      state,
      maxItems: 4,
      body: { kind: 'seq', name: 'each_body', state, children: [{ ...consumer, name: 'item' }] },
    } as unknown as GraphNode;
    await show(draft('ticket-replies', each), each, async () => ({
      replies: [{ path: ['texts'], type: { kind: 'array', items: { kind: 'string' } } }],
    }));
    await show(draft('ticket-replies', each, group), each, unreadable);
    await choose('replies · texts', 'Collection');
    assert.match(page.querySelector('[role="alert"]')?.textContent ?? '', /once the profile is/);
    assert.deepEqual(sent, []);

    // The step now calls another saved profile: what was read of the first one says nothing.
    await show(draft('ticket-notes', group), consumer, unreadable);
    assert.deepEqual(offered(), []);
    const call = draft('ticket-notes', group).graph.root.children[0];
    await show(draft('ticket-notes', group), call, unreadable);
    assert.equal(page.querySelector('section[aria-label="Outputs"]')!.textContent, 'Outputs');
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
