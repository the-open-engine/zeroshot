import { pathTo, type Document } from './domain';
import { drawnAncestors, drawnOwners, nodeTitle } from './workflow-projection';
import { analyzeWorkflowOutcomes } from './workflow-outcomes';

/** One thing the graph check found wrong, at a node of the graph. */
export type GraphProblem = {
  /** The node the check points at. Absent when the check could not place the problem. */
  node?: string;
  /** Every node on the way to it, outermost first, for a node this document does not hold. */
  trail: string[];
  /** The part of that node the check points at, such as `initialInput` or `branches[0]/when`. */
  part?: string;
  /** The check's own words. */
  message: string;
};
export type GraphProblems = {
  problems: GraphProblem[];
  /** Problems the host counted without describing them. */
  more: number;
};

const REJECTED = 'graph verification rejected the graph';
const isObject = (value: unknown): value is Record<string, any> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

/** A diagnostic's path as the check sends it: nodes, the fields between them, list positions. */
function fromPath(path: unknown, message: string): GraphProblem {
  const trail: string[] = [];
  let part: string[] = [];
  for (const segment of Array.isArray(path) ? path : []) {
    if (!isObject(segment)) continue;
    if (segment.kind === 'node' && typeof segment.name === 'string') {
      trail.push(segment.name);
      part = [];
    } else if (segment.kind === 'field' && typeof segment.name === 'string')
      part.push(segment.name);
    else if (segment.kind === 'index' && part.length) part[part.length - 1] += `[${segment.index}]`;
  }
  return { node: trail.at(-1), trail, part: part.join('/') || undefined, message };
}

/** The same from the check's text, where a path reads root/`run`/children[1]/`step`/input. */
function fromText(path: string | undefined, message: string): GraphProblem {
  const names = [...(path ?? '').matchAll(/`([^`]+)`/g)];
  const last = names.at(-1);
  const part = last ? path!.slice(last.index + last[0].length).replace(/^\//, '') : '';
  return {
    node: last?.[1],
    trail: names.map((name) => name[1]),
    part: part || undefined,
    message,
  };
}

/**
 * What the graph check found, read from a refused request. A host that sends the list is read
 * from it, with the problems it counted past the list's end; any other host says the first
 * problem in words and counts the rest, and that sentence is read instead. Anything that is not a refusal by the graph check gives nothing.
 */
export function graphProblems(error: unknown): GraphProblems | undefined {
  const details = isObject(error) ? error.details : undefined;
  const listed = isObject(details) && Array.isArray(details.diagnostics) ? details.diagnostics : [];
  const problems = listed
    .filter((entry) => isObject(entry) && typeof entry.message === 'string')
    .map((entry) => fromPath(entry.path, entry.message));
  const omitted = isObject(details) && Number.isSafeInteger(details.omitted) ? details.omitted : 0;
  if (problems.length) return { problems, more: Math.max(0, omitted) };
  const text = error instanceof Error ? error.message : typeof error === 'string' ? error : '';
  const start = text.indexOf(REJECTED);
  if (start < 0) return undefined;
  const rest = text.slice(start + REJECTED.length);
  const counted = /^([\s\S]*) \(and (\d+) more diagnostics?\)$/.exec(rest);
  const body = counted ? counted[1] : rest;
  const located = /^ at (.*?): ([\s\S]*)$/.exec(body);
  const message = located ? located[2] : body.replace(/^: /, '');
  if (!message) return undefined;
  return {
    problems: [fromText(located?.[1], message)],
    more: counted ? Number(counted[2]) : 0,
  };
}

// The check speaks of the graph's parts; these say the same about what the editor shows.
const plainly: Record<string, string> = {
  "caller state cannot supply the profile's initialInput":
    'This saved profile needs inputs that the steps before it do not provide.',
  'profile result field must be required on every successful completion':
    'This step passes on a result that the saved profile does not return every time it completes. The editor cannot take that connection back yet: open "Outputs JSON" on this step and delete its entry under "writeBindings", then remove or reconnect the later step’s input that read it.',
  'choice branches do not cover every legal control assignment':
    'This decision has no path for some outcomes. Add an "Otherwise" path.',
  'selector path is not definitely defined on every reaching path':
    'This reads a value that is not there on every path that leads here.',
};
/** A problem in the editor's words where it has them, in the check's words otherwise. */
export const problemText = (problem: GraphProblem) => plainly[problem.message] ?? problem.message;

export type ProblemPlace = {
  /** The node to open: the one the check names, or the nearest one the canvas draws. */
  name: string;
  title: string;
  /** The groups around it that the canvas draws, outermost first, without the root. */
  inside: string[];
};

/**
 * Where a problem is, as someone looking at the canvas would say it. The check names nodes the
 * canvas folds away, such as a step's failure check, the sequence inside a loop, or a step inside
 * a saved profile; each of those is shown at the node that stands for it.
 */
export function problemPlace(document: Document, problem: GraphProblem): ProblemPlace | undefined {
  const root = document.graph.root;
  const drawn = drawnOwners(document);
  const checks = new Map(
    analyzeWorkflowOutcomes(document).policies.map((policy) => [policy.checkpoint, policy.owner])
  );
  // A step inside a saved profile is not in this document: the call that holds it is.
  const held = [...problem.trail].reverse().find((name) => pathTo(root, name).length);
  if (!held) return undefined;
  const guarded = checks.get(held);
  const name =
    guarded && drawn.has(guarded)
      ? guarded
      : ([...pathTo(root, held)].reverse().find((node) => drawn.has(node.name))?.name ?? root.name);
  if (name === root.name && !drawn.has(name)) return undefined;
  return {
    name,
    title: nodeTitle(name),
    inside: drawnAncestors(document, name, drawn)
      .filter((ancestor) => ancestor !== root)
      .map((ancestor) => nodeTitle(ancestor.name)),
  };
}

/** One line for a place that has room for one: the first problem, named, and how many follow. */
export function problemSummary(found: GraphProblems, document?: Document): string {
  const [first] = found.problems;
  const place = document ? problemPlace(document, first) : undefined;
  const title = place?.title ?? (first.node ? nodeTitle(first.node) : undefined);
  const others = found.problems.length - 1 + found.more;
  return [
    title ? `${title}: ${problemText(first)}` : problemText(first),
    others ? ` (and ${others} more ${others === 1 ? 'problem' : 'problems'})` : '',
  ].join('');
}
