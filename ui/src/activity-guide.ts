/**
 * One plain sentence for each thing the builder's dialogs offer, shown under the choice so a
 * first-time author knows what a click will add before making it.
 */
const kinds: Record<string, string> = {
  step: 'An AI agent that does the work you describe and may change files in the workspace. You give it instructions, inputs, and the outputs it should return.',
  verifier:
    'A read-only agent that reads what it is given and returns an outcome you name, such as accepted or rejected, or billing, shipping or other. Decisions and loops act on that outcome. It cannot change files.',
  par: 'A group whose steps run at the same time. The run goes on when they are done.',
  choice: 'Sends the run down one of several paths, depending on what an earlier step returned.',
  loop: 'Repeats the steps inside. It runs a set number of rounds, or stops sooner on an outcome one of its steps returns: you choose that on the loop.',
  map: 'Runs the steps inside once for every item of a list, for example once per ticket. The items must be objects with named fields, so the steps can read them.',
  succeed: 'Ends the run here as completed and returns the run result.',
  fail: 'Ends the run here as failed, with a reason you write.',
};

const workers: Record<string, string> = {
  git_delivery: 'Delivers the finished change with git, as a push, a pull request or a merge.',
  comment_delivery: 'Posts the result as a comment on the issue or pull request.',
  request_ask: 'Pauses the run and asks a person a question. The run goes on when they answer.',
  request_wait: 'Pauses the run until a set time, then goes on.',
};

/** What the chosen "Activity type" adds. `value` is the select's value. */
export function activityDescription(
  value: string,
  options: readonly { id: string; runtimeKind: string }[] = []
): string | undefined {
  if (value.startsWith('profile:'))
    return `Runs the saved profile "${value.slice(8)}" as one step of this one.`;
  if (value.startsWith('worker:')) {
    const worker = options.find((option) => option.id === value.slice(7));
    return worker && (workers[worker.id] ?? workers[worker.runtimeKind]);
  }
  return kinds[value];
}

export type GuidedAction = 'parallel' | 'review' | 'repeat' | 'outcome' | 'next' | 'add';

/** What confirming a structure dialog does to the graph. */
export const actionDescriptions: Record<GuidedAction, string> = {
  parallel:
    'Puts this step in a group whose steps run at the same time rather than one after another. The run goes on when all of them are done. Add more steps to the group afterwards with "Add parallel activity".',
  review:
    "Adds a read-only reviewer after this step and repeats the two until the reviewer accepts the work or the rounds run out. On each new round this step is given the reviewer's feedback.",
  repeat:
    'Wraps this step in a loop. On the loop you set the number of rounds, and can have it stop sooner on an outcome one of its steps returns.',
  outcome: 'Adds a step that runs only for this outcome of the decision.',
  next: 'Adds a step that runs right after this one.',
  add: 'Adds a step at the end of the graph.',
};

const deliveries: Record<string, string> = {
  none: 'The result stays in the working folder; nothing is pushed or posted.',
  pull_request: 'It ends by opening a pull request.',
  push: 'It ends by pushing a branch.',
  merge: 'It ends by merging the change.',
  comment: 'It posts its result as a comment.',
};

/** What starting a new profile from this template gives you. */
export function templateDescription(template?: {
  description?: string;
  delivery?: string;
}): string {
  if (!template)
    return 'An empty graph. Add its steps one at a time, then decisions, loops and groups as you need them.';
  return [template.description, deliveries[template.delivery ?? '']].filter(Boolean).join(' ');
}
