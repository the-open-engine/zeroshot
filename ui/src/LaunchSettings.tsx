import type { GraphNode } from './domain';
import { Field } from './Field';

type Choice = { profile: string; environment: string };
type Workspace = {
  kind: 'fresh' | 'parent_checkout' | 'repository';
  returnChanges?: boolean;
  repository?: string;
  branch?: string;
  revision?: string;
};
type Launch = Choice & { workspace: Workspace; choices?: Choice[]; artifacts?: string[] };

export function LaunchSettings({
  node,
  profileNames,
  change,
}: {
  node: GraphNode;
  profileNames?: readonly string[];
  change: (next: Launch) => void;
}) {
  const launch: Launch = node.launch;
  const { workspace, choices = [] } = launch;
  const attached = node.worker === 'builtin.run.handoff@1';
  const source =
    workspace.revision != null ? 'revision' : workspace.branch != null ? 'branch' : 'default';
  const setWorkspace = (workspace: Workspace) => change({ ...launch, workspace });
  function updateChoice(index: number, choice?: Choice) {
    const next = choices.slice();
    if (choice) next[index] = choice;
    else next.splice(index, 1);
    change({ ...launch, choices: next.length ? next : undefined });
  }
  const pair = (choice: Choice, update: (choice: Choice) => void) => (
    <div className="field-row">
      <Field label="Saved profile">
        <input
          list="launch-profiles"
          value={choice.profile}
          onChange={(e) => update({ ...choice, profile: e.target.value })}
        />
      </Field>
      <Field label="Environment">
        <input
          value={choice.environment}
          onChange={(e) => update({ ...choice, environment: e.target.value })}
        />
      </Field>
    </div>
  );
  return (
    <details className="schema-editor" open>
      <summary>{attached ? 'Handoff' : 'Trigger'} settings</summary>
      <datalist id="launch-profiles">
        {profileNames?.map((name) => (
          <option key={name} value={name} />
        ))}
      </datalist>
      {pair(launch, (choice) => change({ ...launch, ...choice }))}
      {choices.map((choice, index) => (
        <div key={index}>
          {pair(choice, (updated) => updateChoice(index, updated))}
          <button type="button" className="text-button" onClick={() => updateChoice(index)}>
            Remove choice
          </button>
        </div>
      ))}
      <button
        type="button"
        className="text-button"
        onClick={() => updateChoice(choices.length, { profile: '', environment: '' })}
      >
        Add allowed pair
      </button>
      <Field
        label="Workspace"
        hint="Bind profile or environment to select a declared pair. Bind input for the child’s initial data."
      >
        <select
          value={workspace.kind}
          onChange={(e) =>
            setWorkspace(
              e.target.value === 'repository'
                ? { kind: 'repository', repository: '' }
                : { kind: e.target.value as Workspace['kind'] }
            )
          }
        >
          <option value="fresh">Fresh workspace</option>
          <option value="parent_checkout">Parent checkout</option>
          <option value="repository">Other repository</option>
        </select>
      </Field>
      {workspace.kind === 'parent_checkout' && attached && (
        <Field label="Git changes">
          <select
            value={workspace.returnChanges ? 'return' : 'checkout'}
            onChange={(e) =>
              setWorkspace({ ...workspace, returnChanges: e.target.value === 'return' })
            }
          >
            <option value="checkout">Checkout only</option>
            <option value="return">Checkout and return</option>
          </select>
        </Field>
      )}
      {workspace.kind === 'repository' && (
        <>
          <Field label="Repository">
            <input
              value={workspace.repository ?? ''}
              onChange={(e) => setWorkspace({ ...workspace, repository: e.target.value })}
            />
          </Field>
          <Field label="Starting point">
            <select
              value={source}
              onChange={(e) =>
                setWorkspace({
                  kind: 'repository',
                  repository: workspace.repository,
                  ...(e.target.value === 'default' ? {} : { [e.target.value]: '' }),
                })
              }
            >
              <option value="default">Default branch head</option>
              <option value="branch">Branch head</option>
              <option value="revision">Commit</option>
            </select>
          </Field>
          {source !== 'default' && (
            <Field label={source === 'branch' ? 'Branch' : 'Commit SHA'}>
              <input
                value={workspace[source]}
                onChange={(e) => setWorkspace({ ...workspace, [source]: e.target.value })}
              />
            </Field>
          )}
        </>
      )}
      {attached && (
        <Field
          label="Return artifacts"
          hint="Enter published artifact names separated by commas. Bind each to a filepath field."
        >
          <input
            key={node.name}
            defaultValue={launch.artifacts?.join(', ')}
            onBlur={(e) =>
              change({
                ...launch,
                artifacts: e.target.value
                  .split(',')
                  .map((v) => v.trim())
                  .filter(Boolean),
              })
            }
          />
        </Field>
      )}
    </details>
  );
}
