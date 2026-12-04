import { children, pathTo, type GraphNode } from './domain';

/** One "this step's outcome is one of these" test, as a condition in the graph states it. */
type OutcomeTest = { field: string; labels: readonly string[] };

/**
 * The tests of `node`'s outcomes inside a condition, however the condition combines them.
 * `undefined` when one of them is negated: read as a plain test it would say the opposite.
 */
function outcomeTests(
  guard: any,
  node: string,
  tests: OutcomeTest[] = []
): OutcomeTest[] | undefined {
  if (!guard || typeof guard !== 'object') return tests;
  if (guard.kind === 'not')
    return outcomeTests(guard.guard, node)?.length === 0 ? tests : undefined;
  const selectors = [guard.value, ...(Array.isArray(guard.values) ? guard.values : [])];
  for (const selector of selectors)
    if (
      selector?.source === 'signal' &&
      selector.name === node &&
      typeof selector.field === 'string' &&
      Array.isArray(guard.labels)
    )
      tests.push({ field: selector.field, labels: guard.labels });
  for (const inner of Array.isArray(guard.guards) ? guard.guards : [])
    if (!outcomeTests(inner, node, tests)) return undefined;
  return tests;
}

/** A step's outcomes under the names the step gave them. */
export type Outcomes = Readonly<Record<string, unknown>>;

function holds(tests: readonly OutcomeTest[], outcomes: Outcomes): boolean | undefined {
  let seen: boolean | undefined;
  for (const test of tests) {
    const value = outcomes[test.field];
    if (typeof value !== 'string') continue;
    if (test.labels.includes(value)) return true;
    seen = false;
  }
  return seen;
}

/** Which of a decision's ways out a step's outcomes take part in, and whether they open it. */
type Way = { ends: 'fail' | 'succeed' | 'goes on'; met: boolean | undefined };

function ways(choice: GraphNode, node: string, outcomes: Outcomes): Way[] {
  const branches: any[] = Array.isArray(choice.branches) ? choice.branches : [];
  return branches.map((branch) => {
    const kind = branch?.node?.kind;
    return {
      ends: kind === 'fail' || kind === 'succeed' ? kind : 'goes on',
      met: holds(outcomeTests(branch?.when, node) ?? [], outcomes),
    };
  });
}

/**
 * What the graph makes of a step's outcome, whatever the step and its outcomes are called.
 *
 * "met": the outcome ends the loop the step runs in, or keeps the run from failing. "unmet": it
 * makes that loop go round again, or fails the run. Outcomes the graph only routes on, with no
 * loop to end and no failure to avoid, have no tone: neither way is the better one.
 */
export function outcomeTone(
  root: GraphNode,
  node: string,
  outcomes: Outcomes | undefined
): 'met' | 'unmet' | undefined {
  if (!outcomes || !Object.keys(outcomes).length) return undefined;
  const tone = (met: boolean | undefined) =>
    met === undefined ? undefined : met ? 'met' : 'unmet';
  // The nearest loop that waits for this step's outcome says what it is waiting for.
  for (const group of pathTo(root, node).slice(0, -1).reverse()) {
    if (group.kind !== 'loop' || !group.until) continue;
    const met = holds(outcomeTests(group.until, node) ?? [], outcomes);
    if (met !== undefined) return tone(met);
  }
  let found: boolean | undefined;
  const decide = (choice: GraphNode, inLoop: boolean) => {
    if (found !== undefined || choice.kind !== 'choice') return;
    const all = ways(choice, node, outcomes);
    const asked = all.filter((way) => way.met !== undefined);
    if (!asked.length) return;
    // The outcome takes a way out that fails the run.
    if (asked.some((way) => way.ends === 'fail' && way.met)) found = false;
    // Inside a loop, the way out that completes the run is what the rounds are for.
    else if (inLoop && asked.some((way) => way.ends === 'succeed'))
      found = asked.some((way) => way.ends === 'succeed' && way.met);
    // Every way on asks for one of this step's outcomes; anything else fails the run.
    else if (choice.otherwise?.kind === 'fail')
      found = asked.some((way) => way.ends !== 'fail' && way.met);
    // The decision asks about this step only to fail the run, and this outcome is not why.
    else if (asked.every((way) => way.ends === 'fail')) found = true;
  };
  const walk = (group: GraphNode, inLoop: boolean) => {
    decide(group, inLoop);
    for (const child of children(group)) walk(child, inLoop || group.kind === 'loop');
  };
  walk(root, false);
  return tone(found);
}
