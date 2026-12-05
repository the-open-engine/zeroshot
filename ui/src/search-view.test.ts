import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { answerExample } from './PersonRequestView';
import { Prose } from './Prose';
import { Marked } from './Transcript';
import type { PersonRequest } from './run-history';

const request = (output: unknown): PersonRequest => ({
  id: 'r',
  node: 'ask',
  text: 'Ship it?',
  signals: { decision: ['yes', 'no'] },
  output,
  expiresAt: 0,
});

test('an answer example fits the output the request asks for', () => {
  assert.equal(
    answerExample(
      request({ kind: 'record', fields: { note: { type: { kind: 'string' }, required: true } } })
    ),
    '{"signals":{"decision":"yes"},"output":{"note":""}}'
  );
  assert.equal(
    answerExample(request({ kind: 'null' })),
    '{"signals":{"decision":"yes"},"output":null}'
  );
  // A type this cannot read keeps the old example.
  assert.equal(answerExample(request(undefined)), '{"signals":{"decision":"yes"},"output":{}}');
});

test('lines of names and values read as facts, links and addresses stay text', () => {
  const facts = renderToStaticMarkup(createElement(Prose, { text: 'status: done\nowner: ops' }));
  assert.match(facts, /<dt>status<\/dt>/);
  const links = renderToStaticMarkup(
    createElement(Prose, { text: 'https://example.com/a\nhttps://example.com/b' })
  );
  assert.doesNotMatch(links, /<dl>/);
  const hosts = renderToStaticMarkup(createElement(Prose, { text: 'localhost:8080\nexample:443' }));
  assert.doesNotMatch(hosts, /<dl>/);
});

test('marks sit on the matched characters even where lower case changes the length', () => {
  const html = renderToStaticMarkup(
    createElement(Marked, { text: 'İİ error and Error', query: 'error' })
  );
  assert.equal(html, 'İİ <mark>error</mark> and <mark>Error</mark>');
});
