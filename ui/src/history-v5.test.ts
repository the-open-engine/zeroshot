import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { Answerer, PersonRequestView, RunsPath } from './PersonRequestView';
import { RecordedValue } from './RecordedValue';
import { RECORDED_TEXT_PAGE_SIZE } from './recorded-value';
import { readV5Detail, readV5Page, appendV5History } from './history-v5';
import { parseLosslessJson, ExactInteger } from './lossless-json';
import { position, v5Detail, v5Page, v5Event } from './v5-test-support';

test('v5 history follows opaque positions and rejects old selectors and foreign identities', () => {
  const detail = v5Detail('original-run');
  assert.equal(readV5Detail(detail, detail.runId), detail);
  for (const field of ['partId', 'currentPartId', 'ledgerRanges', 'parts'])
    assert.throws(() => readV5Detail({ ...detail, [field]: 'private-child' }, detail.runId));
  assert.throws(() => readV5Detail(detail, 'foreign-run'));
  const first = v5Event(50, { kind: 'run_started' });
  const second = v5Event(2, { kind: 'safe_log', line: 'next occurrence' });
  const page = v5Page(detail.runId, [second], first.cursor);
  assert.deepEqual(appendV5History([first], page, first.cursor), [first, second]);
  assert.throws(() => readV5Page({ ...page, afterCursor: 'v2:50' }, detail.runId));
  assert.throws(() => appendV5History([first], page, position(49)));
  assert.throws(() => readV5Page({ ...page, events: [second, second] }, detail.runId));
  assert.throws(() =>
    readV5Page({ ...page, complete: false, headCursor: page.nextCursor }, detail.runId)
  );
});

test('accepted JSON retains empty and false values, nesting, Unicode and integer precision', () => {
  const text =
    '{"signals":{"decision":"approve"},"output":{"number":18446744073709551615,"false":false,"null":null,"array":[],"object":{},"nested":[{"text":"判断 ✓"}]}}';
  const decoded = parseLosslessJson(text) as any;
  assert.ok(decoded.output.number instanceof ExactInteger);
  assert.equal(String(decoded.output.number), '18446744073709551615');
  assert.equal(JSON.stringify(decoded), text);
});

test('structured recorded scalars render exact integers from the shared JSON decoder', () => {
  for (const integer of ['9007199254740993', '18446744073709551615', '-9223372036854775808']) {
    for (const text of [integer, `{"count":${integer}}`, `[${integer},false,null]`]) {
      const html = renderToStaticMarkup(
        createElement(RecordedValue, { value: parseLosslessJson(text) })
      );
      assert.ok(html.includes(`<code class="recorded-scalar">${integer}</code>`), html);
      assert.ok(!html.includes('Unsupported value'));
    }
  }
});

test('v5 answer history requires the receipt while explicit legacy attribution remains readable', () => {
  const vector = {
    kind: 'answer',
    runId: 'original-run',
    id: 'answer',
    requestId: 'question',
    createdAt: 1500,
    answer: { signals: {}, output: false },
    answeredBy: { kind: 'person', displayName: 'Alex Rivera' },
    answeredAt: 1500,
  };
  const read = (value: unknown) =>
    readV5Page(
      v5Page('original-run', [v5Event(1, { kind: 'vector', vector: value } as any)]),
      'original-run'
    );
  assert.doesNotThrow(() => read(vector));
  const supervisor = { kind: 'run', id: 'parent', displayName: 'Review' };
  assert.doesNotThrow(() => read({ ...vector, answeredBy: supervisor }));
  assert.doesNotThrow(() => read({ ...vector, answeredBy: { ...supervisor, kind: 'future' } }));
  assert.throws(() => read({ ...vector, answeredBy: { ...supervisor, id: undefined } }));
  for (const field of ['answer', 'answeredBy', 'answeredAt']) {
    const missing = { ...vector } as Record<string, unknown>;
    delete missing[field];
    assert.throws(() => read(missing));
  }
  for (const answer of [false, {}, { signals: {} }, { signals: [], output: false }])
    assert.throws(() => read({ ...vector, answer }));
  assert.doesNotThrow(() =>
    read({
      ...vector,
      answeredBy: { kind: 'unknown', displayName: 'Answerer unknown' },
      answeredAt: undefined,
    })
  );
});

test('run answers link to the logical supervisor and other kinds stay text', () => {
  const actor = (kind: string) =>
    createElement(Answerer, { actor: { kind, id: 'parent', displayName: 'Review' } });
  const embedded = (value?: string) =>
    renderToStaticMarkup(createElement(RunsPath.Provider, { value }, actor('run')));
  assert.equal(
    embedded('/orgs/org/runs'),
    '<a href="/orgs/org/runs/parent" target="_top">Review</a>'
  );
  assert.equal(embedded(), 'Review');
  assert.equal(renderToStaticMarkup(actor('run')), '<a href="#runs/local/parent">Review</a>');
  assert.equal(renderToStaticMarkup(actor('future')), 'Review');
});

test('legacy file history explicitly omits the unavailable original value', () => {
  const vector = {
    kind: 'answer',
    runId: 'original-run',
    id: 'answer',
    requestId: 'question',
    createdAt: 1500,
    answerUnavailable: true,
    answeredBy: { kind: 'unknown', displayName: 'Answerer unknown' },
  };
  const read = (value: unknown) =>
    readV5Page(
      v5Page('original-run', [v5Event(1, { kind: 'vector', vector: value } as any)]),
      'original-run'
    );
  assert.doesNotThrow(() => read(vector));
  for (const fields of [
    { answerUnavailable: false },
    { answerUnavailable: 'true' },
    { answerUnavailable: null, answer: { signals: {}, output: false } },
    { answer: { signals: {}, output: '/private/hydrated/path' } },
    { answeredBy: { kind: 'person', displayName: 'Alex Rivera' } },
  ])
    assert.throws(() => read({ ...vector, ...fields }));
  const html = renderToStaticMarkup(
    createElement(PersonRequestView, {
      runId: 'original-run',
      context: { waiting: false },
      request: {
        id: 'question',
        node: 'approval',
        text: 'Choose a file',
        signals: {},
        output: { kind: 'filepath' },
        expiresAt: 2000,
        resolution: { kind: 'unavailable' },
      },
    })
  );
  assert.ok(html.includes('Historical answer unavailable'));
  assert.ok(html.includes('Answered by Answerer unknown'));
  assert.ok(!html.includes('zeroshot answer'));
});

test('v5 typed execution envelopes reject private routing identities without touching user JSON', () => {
  const runId = 'original-run';
  const reference = {
    runId,
    node: 'worker',
    nodeInstance: '1',
    execution: `nv2-${'a'.repeat(64)}`,
  };
  const record = v5Event(1, {
    kind: 'node_started',
    reference,
    input: { partId: 'authored-value' },
  } as any);
  assert.doesNotThrow(() => readV5Page(v5Page(runId, [record]), runId));
  for (const changed of [
    { runId: 'private-child' },
    { execution: '1' },
    { originRunId: 'private-child' },
  ]) {
    const invalid = {
      ...record,
      event: { ...record.event, reference: { ...reference, ...changed } },
    };
    assert.throws(() => readV5Page(v5Page(runId, [invalid as any]), runId));
  }
});

test('a full-size declaration and accepted answer render together with the bounded answerer', () => {
  const text = '判断'.repeat(524_200);
  const output = {
    feedback: '答'.repeat(340_000),
    number: parseLosslessJson('18446744073709551615'),
    flag: false,
    empty: {},
    absent: null,
  };
  const displayName = `${'人'.repeat(42)}ab`;
  const html = renderToStaticMarkup(
    createElement(PersonRequestView, {
      runId: 'original-run',
      context: { waiting: false },
      request: {
        id: 'question',
        node: 'approval',
        text,
        signals: { decision: ['approve', 'reject'] },
        output: { kind: 'record', fields: {} },
        createdAt: 1000,
        expiresAt: 2000,
        resolution: {
          kind: 'answer',
          signals: { decision: 'approve' },
          output,
          at: 1500,
          answeredBy: { kind: 'person', displayName },
        },
      },
    })
  );
  assert.ok(Buffer.byteLength(text) < 3 * 1024 * 1024);
  assert.ok(Buffer.byteLength(JSON.stringify(output)) < 1024 * 1024);
  assert.equal(Buffer.byteLength(displayName), 128);
  assert.ok(html.includes(text));
  assert.ok(html.includes(output.feedback.slice(0, RECORDED_TEXT_PAGE_SIZE)));
  assert.ok(!html.includes(output.feedback));
  assert.ok(html.includes('aria-label="Next characters"'));
  assert.ok(html.includes('18446744073709551615'));
  assert.ok(!html.includes('Unsupported value'));
  assert.ok(html.includes(`Answered by ${displayName}`));
  assert.ok(!html.includes('zeroshot answer'));
});
