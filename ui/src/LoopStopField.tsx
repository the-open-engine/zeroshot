import { Field } from './Field';
import type { GraphNode } from './domain';
import { endsEarly, type GuardValue } from './guards';
import {
  chosenStop,
  limitFails,
  loopStopCandidates,
  stopChoices,
  withStop,
  type StopChoice,
} from './loop-stop';

const words = (name: string) => name.replaceAll('_', ' ').replaceAll('-', ' ');
const title = (name: string) => words(name).charAt(0).toUpperCase() + words(name).slice(1);
const key = (choice: StopChoice) => JSON.stringify([choice.node, choice.field, choice.label]);
const sentence = (choice: StopChoice) =>
  `${title(choice.node)} · ${words(choice.field)} is ${choice.label}`;

/**
 * When a loop ends before its last round: on one outcome of a step inside, whatever that step
 * does and whatever it calls its outcomes. A loop needs no reviewer to end sooner.
 */
export function LoopStopField({
  loop,
  root,
  onChange,
}: {
  loop: GraphNode;
  /** The whole graph, which says what happens when the rounds run out. */
  root: GraphNode;
  onChange: (until: GuardValue | null) => void;
}) {
  const choices = stopChoices(loop);
  const chosen = chosenStop(loop);
  // A read-only step is there but has nothing to decide yet.
  const deciding = loopStopCandidates(loop)[0];
  // No condition, yet a path inside completes the run: the loop still ends sooner.
  const inside = !chosen && endsEarly(loop);
  const failsAtLimit = limitFails(root, loop);
  const value = chosen === 'custom' ? 'custom' : chosen ? key(chosen) : inside ? 'inside' : '';
  const gone = chosen && chosen !== 'custom' && !choices.some((choice) => key(choice) === value);
  return (
    <Field
      label="Stop early"
      hint={
        value
          ? failsAtLimit
            ? 'If the rounds run out first, the run fails.'
            : 'Otherwise the loop ends after its last round.'
          : choices.length
            ? 'The loop runs every round unless you choose an outcome to stop on.'
            : deciding
              ? `To stop sooner, a step inside has to return an outcome, such as done or not yet. Open ${title(deciding.name)} and use "Add outcome" under Outputs.`
              : 'To stop sooner, a step inside has to return an outcome, such as done or not yet. Only a read-only step returns one: open a step inside, then Settings, Access.'
      }
    >
      <select
        value={value}
        disabled={!choices.length && !chosen}
        onChange={(event) => {
          if (event.target.value === 'custom' || event.target.value === 'inside') return;
          onChange(
            withStop(
              loop,
              choices.find((choice) => key(choice) === event.target.value)
            )
          );
        }}
      >
        {/* A loop the run fails after cannot sensibly run every round: that choice is not offered. */}
        {(!failsAtLimit || value === '') && !inside && (
          <option value="">Never: run every round</option>
        )}
        {inside && <option value="inside">When a path inside completes the run</option>}
        {choices.map((choice) => (
          <option key={key(choice)} value={key(choice)}>
            {sentence(choice)}
          </option>
        ))}
        {gone && <option value={value}>{sentence(chosen)} (no longer returned)</option>}
        {chosen === 'custom' && <option value="custom">On a custom condition</option>}
      </select>
    </Field>
  );
}
