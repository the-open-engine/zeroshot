import { bindingContext } from './bindings';
import { allNodes, children, executable, pathTo, type Document, type GraphNode } from './domain';
import { nodeDataChoices, nodeInputRows, type NodeDataSource } from './node-data';
import { recordFields } from './schema';

/**
 * Plain-language pointers for someone wiring a step's data: what is missing, and what a choice
 * that looks right will actually hand the step. They only describe the graph; none changes it.
 */
export type DataHint = {
  tone: 'note' | 'warning';
  text: string;
  /** The input the hint is about; hints without one are about the whole section. */
  field?: string;
  /** Where the fix is made, when it is on another node. */
  go?: { node: string; label: string };
};

const kindWords: Record<string, string> = {
  string: 'text',
  filepath: 'file path',
  number: 'number',
  integer: 'whole number',
  boolean: 'yes/no',
  enum: 'choice',
  array: 'list',
};

const samePath = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

/** The "For each item" group a node runs inside, nearest first. */
function enclosingMap(document: Document, node: GraphNode): GraphNode | undefined {
  return pathTo(document.graph.root, node.name)
    .slice(0, -1)
    .reverse()
    .find((ancestor) => ancestor.kind === 'map');
}

/**
 * The agent steps whose failure a caller sees. The steps of a saved profile, when they are filled
 * in, are the saved profile's: their errors stay inside it.
 */
const agentSteps = (node: GraphNode): string[] =>
  node.kind === 'profile'
    ? []
    : executable(node)
      ? [node.name]
      : children(node).flatMap(agentSteps);

/** Whether a condition tests a failure of this step. */
function testsFailure(guard: any, step: string, depth = 0): boolean {
  if (!guard || typeof guard !== 'object' || depth > 64) return false;
  if (guard.value?.source === 'error' && guard.value.name === step) return true;
  return [guard.guard, ...(Array.isArray(guard.guards) ? guard.guards : [])].some((inner) =>
    testsFailure(inner, step, depth + 1)
  );
}

/**
 * A step's output that the editor cannot hand to this step yet: both sit in the same "for each
 * item" or parallel group. A later step may only read an earlier one once a failure of the
 * earlier one is handled, and inside such a group the editor has no place to handle it. Where the
 * author has placed a decision between the two that ends the run on that failure, it is handled,
 * and the server connects them as they are.
 */
export function unavailableSource(
  document: Document,
  consumer: GraphNode,
  source: NodeDataSource
): 'map' | 'par' | undefined {
  if (source.kind !== 'node_output') return undefined;
  const to = pathTo(document.graph.root, consumer.name);
  const from = pathTo(document.graph.root, source.node);
  let shared = 0;
  while (shared < to.length && shared < from.length && to[shared].name === from[shared].name)
    shared += 1;
  const group = to
    .slice(0, shared)
    .reverse()
    .find((ancestor) => ancestor.kind === 'map' || ancestor.kind === 'par');
  if (!group) return undefined;
  // Nothing an agent does comes before the value: a saved profile hands on its result or ends the
  // run itself, so there is no failure to handle and the server connects the two as they are.
  // Not through a parallel group or a decision inside the group, as on the server.
  if (
    !agentSteps(from[shared] ?? from.at(-1)!).length &&
    !from.slice(shared, -1).some((node) => node.kind === 'par' || node.kind === 'choice')
  )
    return undefined;
  // What can fail before the value exists: the step itself, or every step inside a decision or
  // a group whose result this is. A check on a neighbour says nothing about them.
  const steps = agentSteps(from.at(-1)!);
  const handled = to.slice(shared).some((node) => {
    const first = node.kind === 'choice' && Array.isArray(node.branches) && node.branches[0];
    return (
      first?.node?.kind === 'fail' &&
      steps.length > 0 &&
      steps.every((step) => testsFailure(first.when, step))
    );
  });
  return handled ? undefined : (group.kind as 'map' | 'par');
}

/** A refusal from the server's authoring rules, said so an author can act on it. */
export function explainRefusal(message: string): string {
  if (message.includes('Handle errors after the parallel or map group'))
    return 'This value cannot be passed on here yet. Inside a "for each item" or parallel group, the editor cannot connect one step\'s output to a later step, because it has no place to say what happens when the earlier step fails. For now, let one step do both parts, or have the earlier step write a file that the later step reads.';
  if (message.includes('configure its existing outcome handling explicitly'))
    return 'This value cannot be passed on here yet. It comes from a group that holds another group, a decision or a step that ends the run, and for such a group the editor cannot yet say what happens when the step fails. For now, read it from a step that sits directly in a loop, a parallel group or a "for each item" group, or have the step write a file that the later step reads.';
  if (message.includes('custom outcome handling before it can be consumed'))
    return 'This value cannot be passed on here yet. The decision before it already has paths of its own for failures, and the editor cannot add its usual failure check beside them. For now, read the value from one step, or have the steps on each path write the same file that the later step reads.';
  return message;
}

/** Why steps inside this group cannot read its items, when they cannot. */
function unreadableItems(
  document: Document,
  map: GraphNode,
  inside: GraphNode
): DataHint | undefined {
  if (!map.over) return undefined;
  const item = bindingContext(document, inside).item;
  if (!item || recordFields(item)) return undefined;
  const word = kindWords[item.kind as string] ?? 'plain';
  return {
    tone: 'warning',
    text: `Each item of this list is a ${word} value, and a step can only read named fields of an item. Make the items objects with named fields (for example a field "name") where the list is defined; the fields then appear here as "Item · name".`,
    ...(map.over.source === 'state' &&
    recordFields(document.graph.initialInput)?.[map.over.path?.[0]]
      ? { go: { node: document.graph.root.name, label: 'Open run inputs' } }
      : {}),
  };
}

/** What to know about a "For each item" group's list, shown under its Collection. */
export function collectionHints(document: Document, map: GraphNode): DataHint[] {
  if (map.kind !== 'map') return [];
  if (!map.over)
    return [
      {
        tone: 'note',
        text: 'Choose the list to work through. The steps inside run once for every item in it.',
      },
    ];
  const inside = allNodes(map).find((node) => node.name !== map.name);
  const problem = inside && unreadableItems(document, map, inside);
  return problem ? [problem] : [];
}

/** What to know about a step's inputs before it runs. */
export function inputHints(document: Document, node: GraphNode): DataHint[] {
  if (!executable(node) || node.name === document.graph.root.name) return [];
  const hints: DataHint[] = [];
  const rows = nodeInputRows(node);
  const bindings: any[] = Array.isArray(node.inputBindings) ? node.inputBindings : [];
  const map = enclosingMap(document, node);
  if (map) {
    const mapLabel = map.name.replaceAll('_', ' ');
    if (!map.over) {
      hints.push({
        tone: 'note',
        text: `Choose the list for "${mapLabel}" first. Its items then appear here as inputs.`,
        go: { node: map.name, label: `Open ${mapLabel}` },
      });
    } else {
      const unreadable = unreadableItems(document, map, node);
      if (unreadable) hints.push(unreadable);
      else if (!bindings.some((binding) => binding?.value?.source === 'item'))
        hints.push({
          tone: 'note',
          text: 'This step runs once per item but reads nothing from the item yet. Add an input from "Item · …" so each run knows which item it has.',
        });
      for (const binding of bindings)
        if (
          map.over.source === 'state' &&
          binding?.value?.source === 'state' &&
          samePath(binding.value.path, map.over.path) &&
          typeof binding.target?.[0] === 'string'
        )
          hints.push({
            tone: 'warning',
            field: binding.target[0],
            text: 'This is the whole list, the same for every item, not the current item.',
          });
    }
  }
  const blocked = nodeDataChoices(document, node)
    .map((choice) => unavailableSource(document, node, choice.source))
    .find(Boolean);
  if (blocked)
    hints.push({
      tone: 'note',
      text: `Values from other steps in the same ${blocked === 'map' ? '"for each item"' : 'parallel'} group cannot be connected yet. Let one step do both parts, or have the earlier step write a file that this step reads.`,
    });
  // A question to a person: the person reads exactly what arrives as "text".
  if (document.runtime.nodes[node.name]?.kind === 'request') {
    const asked = rows.some((row) => row.name === 'text');
    const bound = bindings.some((binding) => binding?.target?.[0] === 'text');
    if (asked && !bound)
      return [
        ...hints,
        {
          tone: 'warning',
          field: 'text',
          text: 'The person is shown what this step receives as "text", so write the question into the value it comes from. Choose that value here.',
        },
      ];
    return hints;
  }
  if (!rows.length && !hints.length)
    hints.push(
      nodeDataChoices(document, node).length
        ? {
            tone: 'note',
            text: 'This step receives nothing yet. Add an input so its instructions have something to work on.',
          }
        : {
            tone: 'note',
            text: 'There is nothing to receive yet. First say what a run is given; it then appears here as an input to add.',
            go: { node: document.graph.root.name, label: 'Open run inputs' },
          }
    );
  return hints;
}
