import test from 'node:test';
import assert from 'node:assert/strict';
import type { Document, GraphNode } from './domain';
import { ApiError } from './api';
import { graphProblems, problemPlace, problemSummary, problemText } from './graph-problems';

const reported =
  "graph verification rejected the graph at root/`run`/children[1]/`on_error`/otherwise/`continuation`/children[1]/`on_error_1`/otherwise/`continuation_1`/children[0]/`loop`/body/`loop_body`/children[0]/`profile`/initialInput: caller state cannot supply the profile's initialInput (and 3 more diagnostics)";

test("the check's sentence gives the node, the part of it and how many problems follow", () => {
  const found = graphProblems(new Error(reported))!;
  assert.equal(found.more, 3);
  assert.deepEqual(found.problems, [
    {
      node: 'profile',
      trail: [
        'run',
        'on_error',
        'continuation',
        'on_error_1',
        'continuation_1',
        'loop',
        'loop_body',
        'profile',
      ],
      part: 'initialInput',
      message: "caller state cannot supply the profile's initialInput",
    },
  ]);
  assert.equal(
    problemText(found.problems[0]),
    'This saved profile needs inputs that the steps before it do not provide.'
  );

  // A host may put its own words in front, shorten the path, or leave the path out.
  const prefixed = graphProblems(
    new Error(
      'Could not save: graph verification rejected the graph at .../`route`/branches[0]/when: guard names an unknown node (and 1 more diagnostic)'
    )
  )!;
  assert.deepEqual(prefixed.problems[0], {
    node: 'route',
    trail: ['route'],
    part: 'branches[0]/when',
    message: 'guard names an unknown node',
  });
  assert.equal(prefixed.more, 1);
  assert.deepEqual(graphProblems('graph verification rejected the graph: a loop: with a colon'), {
    problems: [{ node: undefined, trail: [], part: undefined, message: 'a loop: with a colon' }],
    more: 0,
  });
  assert.equal(problemText({ trail: [], message: 'anything else' }), 'anything else');
  // A result binding the form cannot take back: the text says where the way out is.
  assert.match(
    problemText({
      trail: [],
      message: 'profile result field must be required on every successful completion',
    }),
    /does not return every time it completes.*"Outputs JSON".*"writeBindings"/
  );
});

test('a host that lists every problem is read from the list, not from the sentence', () => {
  const error = new ApiError(422, 'invalid_profile', reported, {
    diagnostics: [
      {
        severity: 'error',
        code: 'schema_safety',
        message: "caller state cannot supply the profile's initialInput",
        path: [
          { kind: 'field', name: 'root' },
          { kind: 'node', name: 'run' },
          { kind: 'field', name: 'children' },
          { kind: 'index', index: 0 },
          { kind: 'node', name: 'profile' },
          { kind: 'field', name: 'initialInput' },
        ],
        relatedNodes: ['profile'],
      },
      {
        severity: 'error',
        code: 'undefined_read',
        message: 'state path is not defined',
        path: [
          { kind: 'field', name: 'root' },
          { kind: 'node', name: 'run' },
          { kind: 'field', name: 'children' },
          { kind: 'index', index: 1 },
          { kind: 'node', name: 'writer' },
          { kind: 'field', name: 'inputBindings' },
          { kind: 'index', index: 0 },
          { kind: 'field', name: 'value' },
        ],
        relatedNodes: [],
      },
    ],
  });
  const found = graphProblems(error)!;
  assert.equal(found.more, 0);
  assert.deepEqual(
    found.problems.map(({ node, part }) => [node, part]),
    [
      ['profile', 'initialInput'],
      ['writer', 'inputBindings[0]/value'],
    ]
  );

  // A long list ends early and counts what it left out.
  const cut = new ApiError(422, 'invalid_profile', reported, {
    diagnostics: [{ severity: 'error', code: 'undefined_read', message: 'wrong', path: [] }],
    omitted: 12,
  });
  assert.equal(graphProblems(cut)!.more, 12);
});

test('anything that is not a refusal by the graph check gives nothing', () => {
  assert.equal(graphProblems(new Error('Failed to fetch')), undefined);
  assert.equal(
    graphProblems(new ApiError(409, 'profile_conflict', 'Changed elsewhere.')),
    undefined
  );
  assert.equal(graphProblems(undefined), undefined);
});

const work = (name: string): GraphNode => ({ kind: 'step', name });
const seq = (name: string, children: GraphNode[]): GraphNode => ({ kind: 'seq', name, children });
const errors = (name: string) => ({
  kind: 'in',
  value: { name, source: 'error', field: null },
  labels: ['crash', 'malformed', 'refusal', 'timeout'],
});
const document: Document = {
  name: 'test',
  graph: {
    profile: 'test',
    initialInput: { kind: 'null' },
    policy: {},
    root: seq('run', [
      work('writer'),
      {
        kind: 'choice',
        name: 'on_error',
        branches: [{ when: errors('writer'), node: { kind: 'fail', name: 'failed', reason: 'x' } }],
        otherwise: seq('continuation', [
          {
            kind: 'loop',
            name: 'polish',
            maxIterations: 3,
            body: seq('loop_body', [{ kind: 'profile', name: 'review', profile: 'code-review' }]),
          },
          { kind: 'succeed', name: 'done', output: { kind: 'null' }, bindings: [] },
        ]),
      },
    ]),
  },
  runtime: { harness: '', provider: '', size: 'small', nodes: {} },
};
const at = (...trail: string[]) => ({ node: trail.at(-1), trail, message: 'wrong' });

test('a problem is placed at what the canvas draws, inside the groups it draws', () => {
  assert.deepEqual(
    problemPlace(document, at('run', 'on_error', 'continuation', 'polish', 'loop_body', 'review')),
    { name: 'review', title: 'Review', inside: ['Polish'] }
  );
  // The sequence inside a loop is not drawn: the loop is.
  assert.equal(
    problemPlace(document, at('run', 'on_error', 'continuation', 'polish', 'loop_body'))?.name,
    'polish'
  );
  // A step's failure check is folded into the step.
  assert.deepEqual(problemPlace(document, at('run', 'on_error')), {
    name: 'writer',
    title: 'Writer',
    inside: [],
  });
  // A step inside a saved profile is not in this document: the call that holds it is.
  assert.equal(
    problemPlace(
      document,
      at('run', 'on_error', 'continuation', 'polish', 'loop_body', 'review', 'review.coder')
    )?.name,
    'review'
  );
  assert.equal(problemPlace(document, at('elsewhere')), undefined);
  assert.equal(problemPlace(document, { trail: [], message: 'wrong' }), undefined);
});

test('one line names the first problem and counts the others', () => {
  const found = graphProblems(new Error(reported))!;
  assert.equal(
    problemSummary(found),
    'Profile: This saved profile needs inputs that the steps before it do not provide. (and 3 more problems)'
  );
  assert.equal(
    problemSummary(
      {
        problems: [at('run', 'on_error'), at('run', 'on_error', 'continuation', 'polish')],
        more: 0,
      },
      document
    ),
    'Writer: wrong (and 1 more problem)'
  );
  assert.equal(problemSummary({ problems: [{ trail: [], message: 'wrong' }], more: 0 }), 'wrong');
});
