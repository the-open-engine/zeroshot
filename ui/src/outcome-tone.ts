import { children, pathTo, type GraphNode } from './domain';

/** A step's outcomes under the names the step gave them. */
export type Outcomes = Readonly<Record<string, unknown>>;

/**
 * What a condition says about `node`'s outcomes: true or false where they settle it, `undefined`
 * where it does not ask about them. Tests of other steps, errors and groups are left out, so `all`
 * and `any` combine only the parts this step decided, and `not` turns its part around.
 */
function decides(guard: any, node: string, outcomes: Outcomes, depth = 0): boolean | undefined {
  if (!guard || typeof guard !== 'object' || depth > 64) return undefined;
  const test = (selector: any) => {
    if (
      selector?.source !== 'signal' ||
      selector.name !== node ||
      typeof selector.field !== 'string' ||
      !Array.isArray(guard.labels)
    )
      return undefined;
    const value = outcomes[selector.field];
    return typeof value === 'string' ? guard.labels.includes(value) : undefined;
  };
  switch (guard.kind) {
    case 'in':
    // One item of a "for each": its own outcome counts toward the items the condition asks for.
    case 'k_of_map':
      return test(guard.value);
    case 'not': {
      const inner = decides(guard.guard, node, outcomes, depth + 1);
      return inner === undefined ? undefined : !inner;
    }
    case 'all':
    case 'any': {
      const known = (Array.isArray(guard.guards) ? guard.guards : [])
        .map((inner: unknown) => decides(inner, node, outcomes, depth + 1))
        .filter((value: boolean | undefined) => value !== undefined);
      if (!known.length) return undefined;
      return guard.kind === 'all' ? known.every(Boolean) : known.some(Boolean);
    }
    case 'k_of_n': {
      const values = Array.isArray(guard.values) ? guard.values : [];
      const known = values.map(test).filter((value: boolean | undefined) => value !== undefined);
      if (!known.length) return undefined;
      const wanted = Number.isSafeInteger(guard.count) ? guard.count : values.length;
      const yes = known.filter(Boolean).length;
      if (yes >= wanted) return true;
      return yes + values.length - known.length < wanted ? false : undefined;
    }
  }
  return undefined;
}

/** Which of a decision's ways out a step's outcomes take part in, and whether they open it. */
type Way = { ends: 'fail' | 'succeed' | 'goes on'; met: boolean | undefined };

/**
 * Whether a condition holds only when a step failed or a group ended: an outcome in it counts
 * only together with that, as in the checks the editor writes after a decision. In
 * `any[outcome, error]` the outcome alone is enough, so that one does not.
 */
function requiresFailure(guard: any, depth = 0): boolean {
  if (!guard || typeof guard !== 'object' || depth > 64) return false;
  const parts: any[] = Array.isArray(guard.guards) ? guard.guards : [];
  if (guard.kind === 'all') return parts.some((part) => requiresFailure(part, depth + 1));
  if (guard.kind === 'any')
    return parts.length > 0 && parts.every((part) => requiresFailure(part, depth + 1));
  if (guard.kind !== 'in' && guard.kind !== 'k_of_map') return false;
  return ['error', 'group'].includes(guard.value?.source);
}

/**
 * What `node`'s outcomes alone make of a condition: true or false where nothing another step
 * returns can change it, `undefined` otherwise. One part that holds opens an `any`, one that
 * fails shuts an `all`, whatever their other parts ask for.
 */
function settles(guard: any, node: string, outcomes: Outcomes, depth = 0): boolean | undefined {
  if (!guard || typeof guard !== 'object' || depth > 64) return undefined;
  if (guard.kind === 'not') {
    const inner = settles(guard.guard, node, outcomes, depth + 1);
    return inner === undefined ? undefined : !inner;
  }
  if (guard.kind === 'all' || guard.kind === 'any') {
    const parts: (boolean | undefined)[] = (Array.isArray(guard.guards) ? guard.guards : []).map(
      (inner: unknown) => settles(inner, node, outcomes, depth + 1)
    );
    const enough = guard.kind === 'any';
    if (parts.includes(enough)) return enough;
    return parts.length > 0 && parts.every((part) => part === !enough) ? !enough : undefined;
  }
  if (guard.kind !== 'in' || guard.value?.source !== 'signal' || guard.value.name !== node)
    return undefined;
  const value = outcomes[guard.value.field];
  return typeof value === 'string' && Array.isArray(guard.labels)
    ? guard.labels.includes(value)
    : undefined;
}

function ways(choice: GraphNode, node: string, outcomes: Outcomes): Way[] {
  const branches: any[] = Array.isArray(choice.branches) ? choice.branches : [];
  let taken = false;
  return branches.map((branch) => {
    const kind = branch?.node?.kind;
    const ends = kind === 'fail' || kind === 'succeed' ? kind : 'goes on';
    // A way that fails the run only on an error is about that error. An outcome in its condition
    // only says on which path the error counts, as in the checks the editor writes after a decision.
    const asked =
      ends === 'fail' && requiresFailure(branch?.when)
        ? undefined
        : decides(branch?.when, node, outcomes);
    // A decision takes the first way whose condition holds. Where this step's outcomes alone
    // open one, they open none of the ways after it, whatever those ask for.
    const met = taken && asked !== undefined ? false : asked;
    taken ||= settles(branch?.when, node, outcomes) === true;
    return { ends, met };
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
    const met = decides(group.until, node, outcomes);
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
