import { allNodes, type GraphNode } from './domain';
import { isObject, isStringList, type GuardValue } from './guards';

/** Restrict selector kinds/scope; native admission proves completion availability. */
export function loopStopCandidates(loop?: GraphNode): GraphNode[] {
  if (loop?.kind !== 'loop') return [];
  // A verifier in an otherwise branch can be definite on every completing round
  // when the other outcome terminates the run. Do not approximate that proof here.
  return loop.body ? allNodes(loop.body).filter((node) => node.kind === 'verifier') : [];
}

/** One outcome of a step inside a loop: something the loop can stop on. */
export type StopChoice = { node: string; field: string; label: string };

/** Every outcome the steps inside can return, whatever the step and the outcome are called. */
export function stopChoices(loop?: GraphNode): StopChoice[] {
  return loopStopCandidates(loop).flatMap((node) =>
    Object.entries(isObject(node.signals) ? node.signals : {}).flatMap(([field, labels]) =>
      isStringList(labels) ? labels.map((label) => ({ node: node.name, field, label })) : []
    )
  );
}

/** The editor's own watch for a failing step, which it adds beside whatever the author chose. */
const watchesFailure = (guard: unknown) =>
  isObject(guard) && guard.kind === 'in' && guard.value?.source === 'error';
const alternatives = (until: unknown): any[] =>
  until == null
    ? []
    : isObject(until) && until.kind === 'any' && Array.isArray(until.guards)
      ? until.guards
      : [until];

/**
 * What the author chose to stop the loop on, apart from that watch: one outcome, "custom" for
 * any other condition, or nothing when the loop runs every round.
 */
export function chosenStop(loop: GraphNode): StopChoice | 'custom' | undefined {
  const chosen = alternatives(loop.until).filter((guard) => !watchesFailure(guard));
  if (!chosen.length) return undefined;
  const [only] = chosen;
  return chosen.length === 1 &&
    isObject(only) &&
    only.kind === 'in' &&
    only.value?.source === 'signal' &&
    typeof only.value.name === 'string' &&
    typeof only.value.field === 'string' &&
    isStringList(only.labels) &&
    only.labels.length === 1
    ? { node: only.value.name, field: only.value.field, label: only.labels[0] }
    : 'custom';
}

/** The loop's condition with the chosen outcome replaced; the watch for failures stays. */
export function withStop(loop: GraphNode, choice?: StopChoice): GuardValue | null {
  const next = [
    ...(choice
      ? [
          {
            kind: 'in',
            value: { name: choice.node, source: 'signal', field: choice.field },
            labels: [choice.label],
          },
        ]
      : []),
    ...alternatives(loop.until).filter(watchesFailure),
  ];
  return next.length === 0 ? null : next.length === 1 ? next[0] : { kind: 'any', guards: next };
}

/** Whether a condition can hold because this loop ran out of rounds; `not` turns a test around. */
function holdsAtLimit(guard: unknown, loop: string, negated = false): boolean {
  if (!isObject(guard)) return false;
  if (guard.kind === 'not') return holdsAtLimit(guard.guard, loop, !negated);
  if (Array.isArray(guard.guards))
    return guard.guards.some((inner) => holdsAtLimit(inner, loop, negated));
  return (
    guard.value?.name === loop &&
    guard.value?.source === 'group' &&
    isStringList(guard.labels) &&
    guard.labels.includes('exhausted') !== negated
  );
}

/** Whether the graph fails the run when this loop runs out of rounds. */
export function limitFails(root: GraphNode, loop: GraphNode): boolean {
  return allNodes(root).some(
    (node) =>
      node.kind === 'choice' &&
      Array.isArray(node.branches) &&
      node.branches.some(
        (branch: any) => branch?.node?.kind === 'fail' && holdsAtLimit(branch.when, loop.name)
      )
  );
}
