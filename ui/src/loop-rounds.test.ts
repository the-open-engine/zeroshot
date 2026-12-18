import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fixture from './fixtures/loop-rounds.json';
import { appendControlHistory, type ControlRecord } from './control-history';
import { readV5Page, appendV5History } from './history-v5';
import { historyMoments, projectHistory, type HistoryEvent, type HistoryPage } from './run-history';
import { frameSections, projectOutcome, projectStory } from './run-story';
import { v5Detail } from './v5-test-support';

function roundReplay(pages: HistoryPage[], cursor?: string) {
  const detail = {
    ...v5Detail(pages[0].runId),
    name: 'rounds',
    historyRevision: pages.at(-1)!.historyRevision,
  };
  detail.graph = fixture.graph;
  let events: HistoryEvent[] = [];
  let control: ControlRecord[] = [];
  for (const value of pages) {
    const page = readV5Page(value, detail.runId);
    control = appendControlHistory(control, page, events);
    events = appendV5History(events, page);
  }
  const through = cursor ? events.findIndex((event) => event.cursor === cursor) : events.length - 1;
  assert.ok(through >= 0);
  const projection = projectHistory(detail, events, through, control);
  const entries = projectStory(
    detail,
    projection.invocations,
    projection.handoffs,
    undefined,
    projection.allControls
  );
  return {
    detail,
    events,
    control,
    projection,
    sections: frameSections(entries).filter((section) => section.work.length),
    outcome: projectOutcome(
      detail,
      projection.invocations,
      projection.terminal,
      !projection.terminal,
      {},
      undefined,
      projection.allControls
    ),
  };
}

for (const scenario of fixture.cases) {
  test(`public v5 rounds survive ${scenario.continued ? 'two answers and an entry-checkpoint rewind' : 'uninterrupted execution'}`, () => {
    const pages = scenario.pages as HistoryPage[];
    const serialized = JSON.stringify(pages);
    assert.doesNotMatch(serialized, /resumedFrom|"continuation"|originRunId|partId/);
    assert.ok(
      pages
        .flatMap((page) => page.control ?? [])
        .every((record) => record.visitId.startsWith('c5-'))
    );
    for (const reloaded of [pages, JSON.parse(serialized) as HistoryPage[]]) {
      const { sections, outcome, projection } = roundReplay(reloaded, scenario.runningCursor);
      assert.deepEqual(
        sections.map((section) => section.round?.round),
        [1, 2, 3, 4, 5, 6]
      );
      assert.deepEqual(
        sections.map((section) => section.work.flatMap((entry) => entry.steps).length),
        [2, 2, 4, 4, 6, 3]
      );
      assert.equal(projection.invocations.length, 21);
      assert.equal(outcome.text, 'Running Build mock (round 6)');
      assert.ok(outcome.facts.includes('6 rounds of rounds'), outcome.facts.join(', '));
      const settled = roundReplay(reloaded);
      assert.deepEqual(
        settled.sections.map((section) => section.round?.round),
        [1, 2, 3, 4, 5, 6, 7]
      );
      assert.equal(settled.projection.invocations.length, 27);
      assert.ok(settled.outcome.facts.includes('7 rounds of rounds'));
    }
  });
}

test('overlapping public replay tolerates only presence or absence of optional loop paths', () => {
  const pages = fixture.cases[1].pages as HistoryPage[];
  const page = readV5Page(pages[0], pages[0].runId!);
  const without = {
    ...page,
    control: page.control!.map(({ loopIterations, ...record }) => record),
  };
  for (const [first, next] of [
    [page, without],
    [without, page],
  ]) {
    const previous = appendControlHistory([], first);
    const merged = appendControlHistory(previous, next, first.events);
    assert.deepEqual(merged, page.control);
    assert.equal(merged.length, previous.length);
  }
  const record = page.control!.find((record) => record.loopIterations?.length)!;
  for (const loopIterations of [[99], [0], [-1], [1.5], null, '1']) {
    const changed = {
      ...page,
      control: page.control!.map((item) =>
        item === record ? { ...record, loopIterations } : item
      ),
    } as HistoryPage;
    assert.throws(() => appendControlHistory(page.control!, changed, page.events));
  }
  for (const changed of [
    { state: 'stopped' },
    { node: 'other' },
    { mapIndices: [1] },
    { visitId: 'changed' },
    { detail: 'changed' },
  ]) {
    const conflict = {
      ...page,
      control: page.control!.map((item) => (item === record ? { ...record, ...changed } : item)),
    } as HistoryPage;
    assert.throws(() => appendControlHistory(page.control!, conflict, page.events));
  }
  const conflictingVisit = {
    ...record,
    cursor: pages.at(-1)!.events.at(-1)!.cursor,
    loopIterations: [99],
  };
  assert.throws(() =>
    appendControlHistory(page.control!, { ...pages.at(-1)!, control: [conflictingVisit] })
  );
});

test('older and incomplete public history retains every step without guessing rounds', () => {
  const scenario = fixture.cases[1];
  const pages = (scenario.pages as HistoryPage[]).map((page) => ({
    ...page,
    control: page.control!.map(({ loopIterations, ...record }) => record),
  }));
  const { projection, sections, outcome } = roundReplay(pages, scenario.runningCursor);
  assert.equal(projection.invocations.length, 21);
  assert.ok(sections.every((section) => !section.round));
  assert.equal(outcome.text, 'Running Build mock');
  assert.ok(!outcome.facts.some((fact) => fact.includes('round')));
});

for (const controlError of ['control_projection_limit', 'control_projection_unavailable']) {
  test(`${controlError} cannot carry an open visit into later rounds`, () => {
    for (const scenario of fixture.cases) {
      const pages = scenario.pages as HistoryPage[];
      const events = pages.flatMap((page) => page.events);
      const reviewStart = events.findIndex(
        ({ event }) => event.kind === 'node_started' && event.reference?.node === 'design_review'
      );
      assert.ok(reviewStart > 0);
      // Stop either with the leaf still queued or with its completion at execution entry.
      for (const cutoff of [reviewStart - 1, reviewStart]) {
        const numbered = cutoff === reviewStart ? 2 : 1;
        const retained = new Set(events.slice(0, cutoff + 1).map((event) => event.cursor));
        const incomplete = pages.map((page) => ({
          ...page,
          controlError,
          control: page.control!.filter((record) => retained.has(record.cursor)),
        }));
        for (const reloaded of [
          incomplete,
          JSON.parse(JSON.stringify(incomplete)) as HistoryPage[],
        ]) {
          for (const cursor of [scenario.runningCursor, undefined]) {
            const { projection, sections, outcome } = roundReplay(reloaded, cursor);
            assert.equal(projection.invocations.length, cursor ? 21 : 27);
            assert.deepEqual(
              sections.map((section) => section.round?.round),
              [1, undefined]
            );
            assert.deepEqual(
              sections.map((section) => section.work.flatMap((entry) => entry.steps).length),
              [numbered, (cursor ? 21 : 27) - numbered]
            );
            if (cursor) assert.equal(outcome.text, 'Running Build mock');
            assert.ok(outcome.facts.includes('1 round of rounds'), outcome.facts.join(', '));
          }
        }
      }
    }
  });
}

test('metadata after the replay cursor cannot supply an earlier round', () => {
  const scenario = fixture.cases[1];
  const pages = scenario.pages as HistoryPage[];
  const all = pages.flatMap((page) => page.events);
  const at = all.findIndex((event) => event.cursor === scenario.runningCursor);
  const later = new Set(all.slice(at + 1).map((event) => event.cursor));
  const incomplete = pages.map((page) => ({
    ...page,
    control: page.control!.filter((record) => later.has(record.cursor)),
  }));
  const { outcome, sections, projection } = roundReplay(incomplete, scenario.runningCursor);
  assert.equal(projection.invocations.length, 21);
  assert.ok(sections.every((section) => !section.round));
  assert.equal(outcome.text, 'Running Build mock');
});

test('Steps renders the running and settled public cursors, including replay after reload', async (t) => {
  const { act, createElement } = await import('react');
  const { stubWorker, installBrowser, viewerModule, flushEffects } =
    await import('./run-history-test-support');
  stubWorker(t);
  installBrowser(t);
  const { createRoot } = await import('react-dom/client');
  const { RunHistoryView } = await viewerModule(t);
  for (const scenario of fixture.cases) {
    const pages = JSON.parse(JSON.stringify(scenario.pages)) as HistoryPage[];
    const replay = roundReplay(pages);
    const detail = {
      ...replay.detail,
      phase: 'finished' as const,
      definitionPosition: pages.at(-1)!.headDefinitionPosition,
      cursor: pages.at(-1)!.headCursor,
      terminal: replay.projection.terminal ?? null,
      observation: { state: 'complete' as const },
      history: {
        ...replay.detail.history,
        initialCursor: pages[0].afterCursor!,
        cursor: pages.at(-1)!.headCursor,
        complete: true,
      },
    };
    const source = {
      detail: async () => detail,
      page: async (_id: string, after?: string) => {
        const page =
          pages.find((page) => page.afterCursor === after) ??
          (after === undefined ? pages[0] : undefined);
        assert.ok(page, after);
        // Make all retained pages available before selecting an earlier replay cursor.
        return { ...page, complete: page === pages.at(-1) };
      },
    };
    for (const reloaded of [false, true]) {
      const container = document.createElement('div');
      document.body.append(container);
      const root = createRoot(container);
      try {
        await act(async () =>
          root.render(
            createElement(RunHistoryView, {
              runId: detail.runId,
              source,
              workers: [],
              viewKey: `round-replay-${scenario.continued}`,
            })
          )
        );
        await flushEffects();
        for (let count = 0; count < pages.length; count++) {
          const more = [...container.querySelectorAll('button')].find(
            (button) => button.textContent === 'Load more history'
          );
          if (!more) break;
          await act(async () => more.click());
          await flushEffects();
        }
        const slider = container.querySelector<HTMLInputElement>('input[type="range"]');
        assert.ok(slider, container.textContent!);
        const moments = historyMoments(replay.events);
        const running = moments.findIndex((moment) => moment.cursor === scenario.runningCursor);
        assert.ok(running >= 0);
        const select = async (value: number) => {
          await act(async () => {
            Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value')!.set!.call(
              slider,
              String(value)
            );
            slider.dispatchEvent(new window.Event('input', { bubbles: true }));
            slider.dispatchEvent(new window.Event('change', { bubbles: true }));
          });
          await flushEffects();
        };
        if (!reloaded) await select(running);
        const headings = () =>
          [...container.querySelectorAll('.story-round-number')].map(
            (heading) => heading.textContent
          );
        assert.deepEqual(
          headings(),
          [1, 2, 3, 4, 5, 6].map((round) => `Round ${round}`),
          `${reloaded}: ${container.textContent}`
        );
        assert.match(container.textContent!, /Running Build mock \(round 6\)/);
        assert.match(container.textContent!, /6 rounds of rounds/);
        const rounds = [...container.querySelectorAll('.story-section')].filter((section) =>
          section.querySelector('.story-round')
        );
        assert.deepEqual(
          rounds.map((section) => section.querySelectorAll('.story-step-head').length),
          [2, 2, 4, 4, 6, 3]
        );
        assert.match(rounds[4].textContent!, /Request feedback/);
        assert.match(rounds[5].textContent!, /Build mock/);
        if (reloaded) {
          await select(moments.length - 1);
          assert.deepEqual(
            headings(),
            [1, 2, 3, 4, 5, 6, 7].map((round) => `Round ${round}`)
          );
          assert.match(container.textContent!, /7 rounds of rounds/);
        }
      } finally {
        await act(async () => root.unmount());
        container.remove();
      }
    }
  }
});

// Public v5 inputs with opaque execution/visit identities; no private tuples or vectors.
function scopedReplay(
  root: import('./domain').GraphNode,
  values: {
    node: string;
    rounds?: number[];
    map?: number[];
    definition?: string;
    instance?: number;
    attempt?: number;
    restore?: number;
    running?: boolean;
    failed?: boolean;
    settle?: number[];
  }[]
) {
  const detail = { ...v5Detail('original-run'), name: 'rounds' };
  detail.graph = { ...detail.graph, root };
  const events: HistoryEvent[] = [];
  const control: ControlRecord[] = [];
  const references: import('./run-history').Reference[] = [];
  for (const [index, value] of values.entries()) {
    const definition = value.definition ?? 'a';
    const definitionPosition = `r5.0.${definition.padEnd(64, '0')}`;
    const record = (event: HistoryEvent['event']) => {
      const cursor = `r5.${events.length + 1}.${'a'.repeat(64)}`;
      events.push({ cursor, definitionPosition, event });
      return cursor;
    };
    const reference =
      value.restore === undefined
        ? {
            runId: detail.runId,
            node: value.node,
            nodeInstance: String(value.instance ?? index),
            execution: `nv2-${String(index).padStart(64, '0')}`,
          }
        : references[value.restore];
    references.push(reference);
    const cursor = record(
      value.restore === undefined
        ? {
            kind: 'node_started',
            reference,
            occurrence: { node: value.node, mapIndices: value.map ?? [] },
            attempt: value.attempt ?? 1,
          }
        : { kind: 'execution_restored', reference, outcome: { status: 'verified' } }
    );
    if (value.rounds)
      control.push({
        cursor,
        node: value.node,
        mapIndices: value.map ?? [],
        loopIterations: value.rounds,
        visitId: `c5-${createHash('sha256')
          .update(JSON.stringify([value.node, value.map, value.rounds, definition]))
          .digest('hex')}`,
        state: 'completed',
      });
    if (value.restore === undefined && !value.running)
      record({
        kind: 'node_completed',
        completion: {
          reference,
          outcome: value.failed ? { status: 'error', code: 'crash' } : { status: 'verified' },
        },
      });
    for (const settled of value.settle ?? [])
      record({
        kind: 'node_completed',
        completion: { reference: references[settled], outcome: { status: 'verified' } },
      });
  }
  const page = readV5Page({ ...pagesFor(detail.runId, events), control }, detail.runId);
  const records = appendControlHistory([], page);
  const projection = projectHistory(detail, page.events, page.events.length - 1, records);
  const sections = frameSections(
    projectStory(detail, projection.invocations, [], undefined, projection.allControls)
  ).filter((section) => section.work.length);
  return {
    projection,
    sections,
    outcome: projectOutcome(
      detail,
      projection.invocations,
      undefined,
      true,
      {},
      undefined,
      projection.allControls
    ),
  };
}
function pagesFor(runId: string, events: HistoryEvent[]): HistoryPage {
  return {
    version: 2,
    projectionVersion: 2,
    historyRevision: 1,
    runId,
    definitionPosition: events[0].definitionPosition,
    afterCursor: `r5.0.${'f'.repeat(64)}`,
    events,
    nextCursor: events.at(-1)!.cursor,
    headCursor: events.at(-1)!.cursor,
    complete: true,
    finished: false,
  };
}
const leaf = (name: string) => ({ kind: 'step', name });
const loop = (name: string, body: import('./domain').GraphNode) => ({ kind: 'loop', name, body });

test('one-step loops keep retries on their step and use the queued leaf path', () => {
  const { sections, outcome } = scopedReplay(loop('repeat', leaf('work')), [
    { node: 'work', rounds: [1] },
    { node: 'work', rounds: [2], instance: 2, failed: true },
    { node: 'work', rounds: [2], instance: 2, attempt: 2 },
    { node: 'work', rounds: [3], running: true },
  ]);
  assert.deepEqual(
    sections.map((section) => [
      section.round?.round,
      section.work.flatMap((entry) => entry.steps).map((step) => step.attempts.length),
    ]),
    [
      [1, [1]],
      [2, [2]],
      [3, [1]],
    ]
  );
  assert.equal(outcome.text, 'Running Work (round 3)');
});

test('nested loops and parallel map items keep separate iteration scopes', () => {
  const root = {
    kind: 'map',
    name: 'items',
    body: loop(
      'outer',
      loop('inner', {
        kind: 'choice',
        name: 'route',
        branches: [{ node: leaf('a') }],
        otherwise: leaf('b'),
      })
    ),
  };
  const { sections } = scopedReplay(root, [
    { node: 'a', map: [0], rounds: [1, 1], running: true },
    { node: 'a', map: [1], rounds: [1, 1], running: true, settle: [0, 1] },
    { node: 'b', map: [0], rounds: [1, 2], running: true },
    { node: 'b', map: [1], rounds: [1, 2], running: true, settle: [2, 3] },
    { node: 'a', map: [0], rounds: [2, 1], running: true },
    { node: 'a', map: [1], rounds: [2, 1], running: true, settle: [4, 5] },
  ]);
  assert.equal(sections.length, 6);
  assert.deepEqual(
    sections.map((section) => section.round?.round),
    [1, 1, 2, 2, 1, 1]
  );
  assert.equal(new Set(sections.map((section) => section.round?.place)).size, 6);
  assert.ok(sections.every((section) => section.work.flatMap((entry) => entry.steps).length === 1));
});

test('disjoint branches in consecutive rounds remain separate across restoration and restarts', () => {
  const root = loop('repeat', {
    kind: 'choice',
    name: 'route',
    branches: [{ node: leaf('a') }],
    otherwise: leaf('b'),
  });
  const { sections } = scopedReplay(root, [
    { node: 'a', rounds: [1] },
    { node: 'a', restore: 0, definition: 'b' },
    { node: 'b', rounds: [2], definition: 'b' },
    { node: 'a', rounds: [1], definition: 'c' },
  ]);
  assert.deepEqual(
    sections.map((section) => [
      section.round?.round,
      section.work.flatMap((entry) => entry.steps).map((step) => step.node),
    ]),
    [
      [1, ['a']],
      [2, ['b']],
      [1, ['a']],
    ]
  );
  assert.notEqual(sections[0].round?.place, sections[2].round?.place);
});

test('an incomplete later visit cannot borrow the previous completed round', () => {
  const { sections, outcome } = scopedReplay(loop('repeat', leaf('work')), [
    { node: 'work', rounds: [1] },
    { node: 'work', running: true },
  ]);
  assert.deepEqual(
    sections.map((section) => section.round?.round),
    [1, undefined]
  );
  assert.equal(outcome.text, 'Running Work');
});
