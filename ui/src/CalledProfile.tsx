import { typePhrase } from './schema';
import type { CallFields } from './profile-calls';

/** What the editor can do with a step that runs a saved profile. */
export type CallControls = {
  /** Absent while the saved profile is being read, or when it cannot be read. */
  fields?: CallFields;
  /** Whether its steps are shown on the canvas. */
  opened: boolean;
  toggle: () => void;
  /** Declares the inputs the steps before it do not provide. */
  supply: () => void;
};

/**
 * What a saved profile takes, as the step that runs it sees it. What later steps can read of its
 * result is listed with the step's data, as the host resolves it; `CallSteps` comes after both.
 */
export function CalledProfile({ call }: { call: CallControls }) {
  const { fields } = call;
  if (!fields)
    return <p className="node-data-hint">The steps of this saved profile could not be read.</p>;
  const missing = fields.inputs.filter((field) => !field.supplied);
  return (
    <>
      <section className="node-data-section" aria-label="Inputs">
        <header>
          <h3>Inputs</h3>
        </header>
        <p className="node-data-hint">
          {fields.inputs.length
            ? 'The saved profile takes these from this workflow, by name.'
            : 'The saved profile needs no inputs.'}
        </p>
        <ul className="call-fields">
          {fields.inputs.map((field) => (
            <li key={field.name}>
              <span>{field.name}</span>
              <small>{typePhrase(field.type)}</small>
              {field.supplied ? (
                <small>Provided</small>
              ) : (
                <small className="needs-value">Missing</small>
              )}
            </li>
          ))}
        </ul>
        {!!missing.length && (
          <button className="text-button" onClick={call.supply}>
            Add {missing.length === 1 ? `"${missing[0].name}"` : `${missing.length} missing inputs`}{' '}
            to the run inputs
          </button>
        )}
      </section>
    </>
  );
}

/** Shown above a step that belongs to a saved profile: it is looked at here, not changed. */
export function LockedNotice({ profile }: { profile: string }) {
  return (
    <p className="call-locked" role="note">
      This step belongs to the saved profile <b>{profile}</b>. It is read-only here; open{' '}
      <b>{profile}</b> from the profile list to change it.
    </p>
  );
}

/** Shows or hides the saved profile's steps on the canvas. Nothing while they cannot be read. */
export function CallSteps({ call }: { call: CallControls }) {
  if (!call.fields) return null;
  return (
    <div className="call-actions">
      <button className="button" aria-expanded={call.opened} onClick={call.toggle}>
        {call.opened ? 'Hide steps' : 'Show steps'}
      </button>
    </div>
  );
}
