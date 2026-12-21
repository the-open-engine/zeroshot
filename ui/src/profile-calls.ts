import {
  allNodes,
  children,
  clone,
  isGroup,
  pathTo,
  type Document,
  type GraphNode,
} from './domain';
import { bindingContext } from './bindings';
import { recordFields } from './schema';

/**
 * A step that runs a saved profile ("call") holds only the profile's name; the run fills in its
 * steps. Everything here reads the saved profile to show what such a step takes, returns and holds.
 */
export type SavedProfile = Pick<Document, 'graph' | 'runtime'>;
/** Saved profiles by name. `null` is one that could not be read. */
export type SavedProfiles = Readonly<Record<string, SavedProfile | null>>;

const isObject = (value: unknown): value is Record<string, any> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);
const list = (value: unknown): any[] => (Array.isArray(value) ? value : []);
const isCall = (node: GraphNode) => node.kind === 'profile' && typeof node.profile === 'string';

/** The saved profiles a graph runs, each named once. */
export const calledProfiles = (root: GraphNode): string[] => [
  ...new Set(
    allNodes(root)
      .filter(isCall)
      .map((node) => node.profile as string)
  ),
];

export type CallField = { name: string; type: unknown; required: boolean };
export type CallFields = {
  /** What the saved profile needs to start. It takes each from the state around the call, by name. */
  inputs: (CallField & { supplied: boolean })[];
  /**
   * What the saved profile returns every time it completes, whichever way it ends: the step's card
   * names them. A result only some of its completions return is not there for a later step. Which
   * paths later steps can read, and their types, the host resolves (`Document.profileOutputs`).
   */
  outputs: CallField[];
};

const fieldsOf = (payload: unknown): CallField[] =>
  Object.entries(recordFields(payload) ?? {}).map(([name, field]) => ({
    name,
    type: isObject(field) ? field.type : undefined,
    required: !isObject(field) || field.required !== false,
  }));

/**
 * Whether the types a result has across completions have one type in common, by the host's rule:
 * records over all their fields, enums by their labels, lists by their items, and otherwise one of
 * the types takes every other (the same kind, or a number where others are integers).
 */
function commonType(types: unknown[], depth = 0): boolean {
  if (!types.length || depth > 32 || !types.every(isObject)) return false;
  const [first] = types as Record<string, any>[];
  const all = types as Record<string, any>[];
  if (first.kind === 'record') {
    if (!all.every((type) => type.kind === 'record')) return false;
    const records = all.map((type) => recordFields(type) ?? {});
    const names = new Set(records.flatMap((fields) => Object.keys(fields)));
    return [...names].every((name) =>
      commonType(
        records
          .filter((fields) => Object.hasOwn(fields, name))
          .map((fields) => (isObject(fields[name]) ? fields[name].type : undefined)),
        depth + 1
      )
    );
  }
  if (first.kind === 'enum') return all.every((type) => type.kind === 'enum');
  if (first.kind === 'array')
    return (
      all.every((type) => type.kind === 'array') &&
      commonType(
        all.map((type) => type.items),
        depth + 1
      )
    );
  return all.some((widest) =>
    all.every(
      (type) => type.kind === widest.kind || (type.kind === 'integer' && widest.kind === 'number')
    )
  );
}

/** A profile's own completions; those of a profile it runs in turn end only that one. */
const completions = (node: GraphNode): GraphNode[] =>
  node.kind === 'succeed' ? [node] : isCall(node) ? [] : children(node).flatMap(completions);

/**
 * What a call takes and returns: from the steps a run filled in, or from the saved profile. Nothing
 * when neither is at hand.
 */
export function callFields(
  document: Document,
  call: GraphNode,
  saved?: SavedProfile | null
): CallFields | undefined {
  const body = call.body ?? saved?.graph.root;
  if (!isObject(body)) return undefined;
  const around = recordFields(bindingContext(document, call).state) ?? {};
  const ends = completions(body as GraphNode).map((completion) => fieldsOf(completion.output));
  const always = (name: string) => {
    const found = ends.map((fields) =>
      fields.find((field) => field.name === name && field.required)
    );
    return found.every(Boolean) && commonType(found.map((field) => field!.type));
  };
  return {
    inputs: fieldsOf(call.initialInput ?? saved?.graph.initialInput).map((field) => ({
      ...field,
      supplied: Object.hasOwn(around, field.name),
    })),
    outputs: (ends[0] ?? []).filter((field) => always(field.name)),
  };
}

/**
 * The document with a call's missing inputs declared: as run inputs, and in every group around the
 * call, which is how a value reaches a step inside nested groups. A name that is already declared
 * is left as it is.
 */
export function supplyCallInputs(document: Document, call: string, saved: SavedProfile): Document {
  const next = clone(document);
  const wanted = recordFields(saved.graph.initialInput) ?? {};
  const declare = (holder: Record<string, any>, key: string) => {
    if (holder[key]?.kind === 'null') holder[key] = { kind: 'record', fields: {} };
    const fields = recordFields(holder[key]);
    if (!fields) return;
    for (const [name, field] of Object.entries(wanted))
      if (!Object.hasOwn(fields, name)) fields[name] = clone(field);
  };
  declare(next.graph, 'initialInput');
  for (const group of pathTo(next.graph.root, call).slice(0, -1))
    if (isGroup(group) && group.kind !== 'profile') declare(group, 'state');
  return next;
}

/** A node the canvas shows inside an opened call, and where it really lives. */
export type CalledNode = {
  /** The saved profile it belongs to, and its name there. */
  profile: string;
  document: Document;
  name: string;
};

// The run names a step inside a call "call.step"; so does this, so both show the same names.
const within = (call: string, name: string) => `${call}.${name}`;

function renameGuard(guard: unknown, call: string) {
  if (!isObject(guard)) return;
  for (const value of [guard.value, ...list(guard.values)])
    if (isObject(value) && typeof value.name === 'string') value.name = within(call, value.name);
  list(guard.guards).forEach((inner) => renameGuard(inner, call));
  renameGuard(guard.guard, call);
}

function rename(node: GraphNode, call: string) {
  node.name = within(call, node.name);
  for (const branch of node.kind === 'choice' ? list(node.branches) : [])
    renameGuard(branch?.when, call);
  if (node.kind === 'par') renameGuard(node.join?.when, call);
  if (node.kind === 'loop') renameGuard(node.until, call);
  for (const write of list(node.writeBindings))
    if (isObject(write?.value) && typeof write.value.node === 'string')
      write.value.node = within(call, write.value.node);
}

/**
 * The document as the canvas draws it while some calls are open: each open call holds a copy of
 * its saved profile's steps, named as a run names them. It is for looking only. The edited
 * document never holds those steps, and `inside` says for each of them where it comes from.
 */
export function openCalls(
  document: Document,
  saved: SavedProfiles,
  opened: ReadonlySet<string>
): { document: Document; inside: Map<string, CalledNode> } {
  const inside = new Map<string, CalledNode>();
  if (!allNodes(document.graph.root).some((node) => isCall(node) && opened.has(node.name)))
    return { document, inside };
  const view = clone(document);
  const visit = (node: GraphNode, running: string[]) => {
    if (!isCall(node)) return children(node).forEach((child) => visit(child, running));
    const source = saved[node.profile];
    // A profile that runs itself has no end to open; the check refuses it when it is saved.
    if (!opened.has(node.name) || !source || node.body || running.includes(node.profile)) return;
    const body = clone(source.graph.root);
    for (const inner of allNodes(body)) {
      inside.set(within(node.name, inner.name), {
        profile: node.profile,
        document: { name: node.profile, graph: source.graph, runtime: source.runtime },
        name: inner.name,
      });
      rename(inner, node.name);
    }
    for (const [name, binding] of Object.entries(source.runtime?.nodes ?? {}))
      view.runtime.nodes[within(node.name, name)] =
        binding.kind === 'agent'
          ? {
              ...binding,
              lane: binding.lane ?? {
                harness: source.runtime.harness,
                provider: source.runtime.provider,
              },
            }
          : binding;
    node.body = body;
    node.initialInput = clone(source.graph.initialInput);
    visit(body, [...running, node.profile]);
  };
  visit(view.graph.root, [document.name]);
  return { document: view, inside };
}
