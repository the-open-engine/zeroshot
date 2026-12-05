import test from 'node:test';
import assert from 'node:assert/strict';
import {
  attemptMatches,
  editedFiles,
  filterItems,
  itemText,
  matchCount,
  matchSpans,
  latestActivity,
  logMatches,
  readTranscript,
  recordMatches,
  shortPath,
  shownInput,
  toolOutcome,
  transcriptItems,
  transcriptSummary,
  valueMatches,
  workspaceRoots,
  worthSearching,
  type LogLine,
  type ToolItem,
} from './transcript-model';

const lines = (...entries: [stream: string, text: string][]): LogLine[] =>
  entries.map(([stream, text], index) => ({ index, timestamp: 1000 * index, stream, text }));

const codex = lines(
  ['system', 'Codex turn started'],
  ['output', 'I will run the tests first.'],
  [
    'system',
    "Codex tool call: command_execution id=item_1 status=in_progress\n/bin/bash -lc 'npm test'",
  ],
  [
    'system',
    'Codex tool completed: command_execution id=item_1 status=failed exit=1\n> shop@1 test\nnot ok 1 - discount\n# fail 1',
  ],
  ['system', 'Codex reasoning summary: The discount can go below zero.'],
  [
    'system',
    "Codex tool call: command_execution id=item_2 status=in_progress\n/bin/bash -lc 'cat src/cart.js'",
  ],
  [
    'system',
    'Codex tool completed: command_execution id=item_2 status=completed exit=0\nexport const total = 1;',
  ],
  ['output', '{"response":{"summary":"Fixed the discount."}}'],
  ['system', 'Codex turn completed']
);

const claude = lines(
  ['system', 'Claude Code version: 2.1.317'],
  ['system', 'Claude rate limit: status=allowed, type=seven_day, resetsAt=1'],
  [
    'system',
    'Claude tool call: Read id=toolu_1 status=unknown\n{"file_path":"/work/run/shop/src/vat.js"}',
  ],
  ['system', 'Claude tool completed: Read id=toolu_1 status=success\nline one\nline two'],
  [
    'system',
    'Claude tool call: Edit id=toolu_2 status=unknown\n{"file_path":"/work/run/shop/src/vat.js","old_string":"0.2","new_string":"0.19"}',
  ],
  ['system', 'Claude tool completed: Edit id=toolu_2 status=success\nThe file has been updated.'],
  [
    'system',
    'Claude tool call: Write id=toolu_3 status=unknown\n{"file_path":"/work/run/shop/test/vat.test.js","content":"test()"}',
  ],
  [
    'system',
    'Claude tool call: StructuredOutput id=toolu_4 status=unknown\n{"summary":"VAT added"}',
  ],
  [
    'system',
    'Claude tool completed: StructuredOutput id=toolu_4 status=unknown\nStructured output provided successfully',
  ],
  ['error', 'Claude process exited with status 1']
);

test('a call and its result read as one action with a verb, a subject and a state', () => {
  const items = transcriptItems(codex);
  const tools = items.filter((item) => item.kind === 'tool') as ToolItem[];
  assert.equal(tools.length, 2);
  assert.deepEqual(
    tools.map(({ verb, subject, state, exit, command }) => ({
      verb,
      subject,
      state,
      exit,
      command,
    })),
    [
      { verb: 'Ran', subject: 'npm test', state: 'failed', exit: 1, command: true },
      { verb: 'Ran', subject: 'cat src/cart.js', state: 'done', exit: 0, command: true },
    ]
  );
  // The shell wrapper is the harness's, not the agent's; the result stays with its call.
  assert.match(tools[0].output!, /not ok 1 - discount/);
  assert.equal(toolOutcome(tools[0]), 'Exit 1 · # fail 1');
  assert.equal(toolOutcome(tools[1]), 'export const total = 1;');
  // A closing brace is the last line printed, not what the command said.
  assert.equal(
    toolOutcome({ ...tools[0], exit: undefined, output: 'No such file: notes.txt\n}\n' }),
    'Failed · No such file: notes.txt'
  );
  assert.equal(tools[0].endTimestamp, 3000);
});

test('what the agent said is a message, its reasoning is thinking, the rest is bookkeeping', () => {
  const items = transcriptItems(codex);
  assert.deepEqual(
    items.map((item) => (item.kind === 'note' ? `note:${item.background}` : item.kind)),
    ['note:true', 'message', 'tool', 'thinking', 'tool', 'note:true', 'note:true']
  );
  // The returned record repeats the step's Result, so it is bookkeeping, never dropped.
  const returned = items.at(-2)!;
  assert.equal(returned.kind === 'note' && returned.text.includes('Fixed the discount'), true);
  assert.equal(filterItems(items, { filter: 'all', query: '', background: false }).length, 4);
  assert.equal(filterItems(items, { filter: 'messages', query: '', background: false }).length, 1);
  assert.equal(filterItems(items, { filter: 'problems', query: '', background: false }).length, 1);
});

test('a search looks through everything recorded, bookkeeping and tool results included', () => {
  const items = transcriptItems(codex);
  const found = filterItems(items, { filter: 'messages', query: 'DISCOUNT', background: false });
  // The failed command's output, the reasoning and the returned record; the filter is ignored.
  assert.deepEqual(
    found.map((item) => item.kind),
    ['tool', 'thinking', 'note']
  );
  assert.equal(logMatches(codex, 'discount'), 3);
  assert.equal(logMatches(codex, '  '), 0);
  assert.equal(logMatches(codex, 'no such words'), 0);
});

test('a transcript offers its search once it holds more than a glance takes in', () => {
  const brief = transcriptItems(lines(['output', 'Done.'], ['error', 'One test failed.']));
  assert.equal(worthSearching(brief), false);
  // A single entry can be a whole report, and a call with a long result is one entry too.
  const report = transcriptItems(lines(['output', 'The discount is applied twice. '.repeat(50)]));
  assert.equal(report.length, 1);
  assert.equal(worthSearching(report), true);
  const call = transcriptItems(
    lines(
      ['system', 'Claude tool call: Bash id=t1 status=running\n{"command":"npm test"}'],
      [
        'system',
        `Claude tool completed: Bash id=t1 status=completed\n${'ok 1 - passes\n'.repeat(120)}`,
      ]
    )
  );
  assert.equal(call.length, 1);
  assert.equal(worthSearching(call), true);
  assert.equal(worthSearching(transcriptItems(codex)), true);
});

test('a step is searched in what it was given, printed and returned, a repeated result once', () => {
  const input = { region: 'north', limits: [500, 'under 500 EUR'] };
  const result = { note: 'Budget raised to 500 EUR' };
  // No transcript (a person's answer, a script): the input and the result are all there is.
  assert.equal(recordMatches({ logs: [], input, result }, '500'), 3);
  assert.equal(valueMatches(input, 'NORTH'), 1);
  assert.equal(valueMatches(undefined, 'x') + valueMatches(input, ' '), 0);
  // The transcript already repeats the returned record, so the result is not counted twice.
  const logs = lines(
    ['output', 'Raising the budget to 500.'],
    [
      'system',
      'Claude tool call: StructuredOutput id=t status=unknown\n{"note":"Budget raised to 500 EUR"}',
    ]
  );
  assert.equal(recordMatches({ logs, input, result }, '500'), 4);
  assert.equal(recordMatches({ logs: logs.slice(0, 1), input, result }, '500'), 4);
  // The harness logs a long result with its middle cut out. What the transcript no longer holds
  // is still in the step's Result, and is found there.
  const long = {
    note: `Budget raised. ${'x'.repeat(40)} The ceiling is 900 EUR. ${'x'.repeat(40)} Done.`,
  };
  const cut = lines([
    'system',
    'Claude tool call: StructuredOutput id=t status=unknown\n{"note":"Budget raised. xxxx\n...[truncated]...\nxxxx Done."}',
  ]);
  assert.equal(recordMatches({ logs: cut, result: long }, '900'), 1);
  assert.equal(recordMatches({ logs: cut, result: long }, 'budget'), 1);
  assert.equal(recordMatches({ logs: cut, result: long }, 'done'), 1);
});

test('file tools name the file, edits are counted once, and an unanswered call is still running', () => {
  const items = readTranscript(claude);
  const tools = items.filter((item) => item.kind === 'tool') as ToolItem[];
  assert.deepEqual(
    tools.map(({ verb, state }) => `${verb}:${state}`),
    ['Read:done', 'Edited:done', 'Wrote:running']
  );
  const roots = workspaceRoots(items);
  assert.deepEqual(roots, ['/work/run/shop']);
  assert.equal(shortPath(tools[1].subject, roots), 'src/vat.js');
  assert.deepEqual(
    editedFiles(items).map((path) => shortPath(path, roots)),
    ['src/vat.js']
  );
  assert.equal(toolOutcome(tools[0]), '2 lines');
  // An error line is a problem and is never hidden as bookkeeping.
  const error = items.at(-1)!;
  assert.equal(error.kind === 'note' && error.level === 'error' && !error.background, true);
  // The harness's version and rate-limit lines and both lines of the structured result, which
  // the step's Result already shows, stay out of the way.
  const routine = items.filter((item) => item.kind === 'note' && item.background);
  assert.equal(routine.length, 4);
  // The handed-back record reads as its fields, not as the harness's call line and escaped JSON.
  assert.deepEqual(
    routine.slice(-2).map((item) => item.kind === 'note' && item.text),
    ['Handed back its result\nsummary: VAT added', 'The result was recorded.']
  );
  const wrapped = transcriptItems(
    lines([
      'system',
      'Claude tool call: StructuredOutput id=t status=unknown\n{"response":{"findings":"north: up\\nsouth: down","count":2}}',
    ])
  )[0];
  assert.equal(
    wrapped.kind === 'note' && wrapped.text,
    'Handed back its result\nfindings: north: up\nsouth: down\ncount: 2'
  );
});

test('a transcript is summed up by what was done, and a live step by what it is doing', () => {
  assert.equal(transcriptSummary(codex), '2 actions · 1 failed');
  assert.equal(transcriptSummary(claude), '3 actions · 1 file edited');
  assert.equal(transcriptSummary(lines(['system', 'Preparing execution environment'])), '1 line');
  assert.equal(
    latestActivity(codex.slice(0, 3)),
    'Running npm test',
    'a call without its result is in progress'
  );
  assert.equal(latestActivity(codex.slice(0, 2)), 'I will run the tests first.');
  assert.equal(latestActivity(codex), 'Ran cat src/cart.js');
  assert.equal(latestActivity([]), undefined);
});

test('lines in no known format stay as written', () => {
  const odd = lines(['system', 'Something tool happened: maybe'], ['system', 'id=1 status=ok']);
  assert.deepEqual(
    transcriptItems(odd).map((item) => (item.kind === 'note' ? item.text : item.kind)),
    ['Something tool happened: maybe', 'id=1 status=ok']
  );
});

test('a search counts the text a transcript shows: decoded input, short paths, no verbs', () => {
  const logs = lines(
    [
      'system',
      'Claude tool call: Bash id=b status=unknown\n{"command":"npm test","description":"Run the unit tests"}',
    ],
    ['system', 'Claude tool completed: Bash id=b status=success\nok'],
    [
      'system',
      'Claude tool call: Grep id=g status=unknown\n{"pattern":"say \\"hi\\"","path":"/work/run/shop/src"}',
    ],
    [
      'system',
      'Claude tool call: Read id=r status=unknown\n{"file_path":"/work/run/shop/src/a.js"}',
    ],
    [
      'system',
      'Claude tool call: Read id=s status=unknown\n{"file_path":"/work/run/shop/src/b.js"}',
    ]
  );
  const items = readTranscript(logs);
  // A command shows only itself: its description is not on screen, nor is the verb "Ran".
  assert.equal(itemText(items[0]), 'npm test\nok');
  // A long subject counts as shown: its first line in the headline, all of it in a command's body.
  const long = 'x'.repeat(200);
  const call = { ...(items[0] as ToolItem), output: '' };
  assert.equal(itemText({ ...call, subject: `first\nsecond` }), 'first\nfirst\nsecond\n');
  assert.equal(
    itemText({ ...call, command: false, input: '', subject: long }),
    `${'x'.repeat(160)}…\n`
  );
  assert.deepEqual(shownInput(items[0] as ToolItem), { kind: 'none' });
  assert.equal(logMatches(logs, 'unit tests'), 0);
  assert.equal(logMatches(logs, 'ran'), 0);
  // Quotes read as the reader sees them, not as the record escapes them: once on the search's
  // line, once among its inputs.
  assert.equal(logMatches(logs, 'say "hi"'), 2);
  assert.equal(logMatches(logs, '\\"'), 0);
  // Paths read from the run's folder, as shown: the files' lines say `a.js` and `b.js`, and the
  // machine's prefix is left in the search's line and in the inputs.
  assert.equal(itemText(items[2], ['/work/run/shop']).split('\n')[0], 'src/a.js');
  assert.equal(logMatches(logs, 'a.js'), 2);
  assert.equal(logMatches(logs, '/work/run'), 4);
});

test('matches are found at the same places they are marked, whatever lower case does', () => {
  // "İ" lowers to two characters; positions still point into the text as written.
  const text = 'İstanbul: an error, then ERROR again';
  assert.deepEqual(
    matchSpans(text, 'error').map(([start, end]) => text.slice(start, end)),
    ['error', 'ERROR']
  );
  assert.equal(matchCount('a+b (a+b) [a+b]', 'a+b'), 3);
  assert.equal(matchCount('path/to/x', '/to/'), 1);
  assert.deepEqual(matchSpans('aaaa', 'aa'), [
    [0, 2],
    [2, 4],
  ]);
  assert.deepEqual(matchSpans('anything', '  '), []);
});

test('each attempt of a step is searched on its own record', () => {
  const failed = {
    logs: lines(['error', 'read ECONNRESET']),
    outcome: { diagnostic: { reason: 'ECONNRESET' } },
  };
  const passed = { logs: lines(['output', 'All good.']), input: { retry: true }, outcome: {} };
  assert.equal(attemptMatches(failed, 'econnreset'), 2);
  assert.equal(attemptMatches(passed, 'econnreset'), 0);
});
