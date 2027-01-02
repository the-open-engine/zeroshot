import type { HarnessOption } from './api';
import { clone, type Document, type Runtime } from './domain';
import { Field } from './Field';
import { ModelPicker } from './ModelPicker';
import { modelGroups } from './models';
import { effectiveLane, type RuntimeLane } from './runtime-readiness';

type Postmortem = NonNullable<NonNullable<Runtime['globalAgents']>['postmortem']>;

function selectMode(config: Postmortem, mode: string, agents: string[]) {
  if (mode === 'off') {
    config.enabled = false;
    if (!config.runtime?.model) delete config.runtime;
    delete config.sourceNode;
    return;
  }
  delete config.enabled;
  if (mode === 'source') config.sourceNode ??= agents[0];
  else delete config.sourceNode;
  if (mode === 'explicit') config.runtime ??= { kind: 'agent', model: '' };
  else delete config.runtime;
}

export function PostmortemControls(p: {
  role?: 'postmortem' | 'handoffReconciliation';
  document: Document;
  agents: string[];
  harnesses: readonly HarnessOption[];
  schema: any;
  invalidField?: string;
  validated?: Runtime;
  recentModels?: (harness: string, provider: string) => string[];
  edit: (next: Document, key?: string) => void;
}) {
  const { runtime } = p.document;
  const role = p.role ?? 'postmortem';
  const repair = role === 'handoffReconciliation';
  const label = repair ? 'Reconciliation' : 'Postmortem';
  const keyPath = 'runtime.globalAgents.' + role + '.';
  const { enabled, sourceNode, runtime: binding } = runtime.globalAgents?.[role] ?? {};
  const mode = enabled === false ? 'off' : binding ? 'explicit' : sourceNode ? 'source' : 'auto';
  function update(change: (config: Postmortem) => void, key: string) {
    const next = clone(p.document);
    const global = (next.runtime.globalAgents ??= {});
    const config = (global[role] ??= {});
    change(config);
    if (!Object.keys(config).length) delete global[role];
    if (!Object.keys(global).length) delete next.runtime.globalAgents;
    p.edit(next, keyPath + key);
  }
  function setBinding(key: string, value?: string | RuntimeLane) {
    update((config) => {
      if (value) config.runtime![key] = value;
      else delete config.runtime![key];
    }, 'runtime.' + key);
  }
  const lane = effectiveLane(runtime, binding);
  const lanes = p.harnesses.flatMap(({ id, providers }) =>
    providers.map((provider) => ({ harness: id, provider }))
  );
  const selected = lanes.findIndex(
    (l) => l.harness === lane.harness && l.provider === lane.provider
  );
  const invalid =
    p.invalidField === keyPath + 'runtime.model' &&
    (!p.validated || binding?.model === p.validated.globalAgents?.[role]?.runtime?.model);
  return (
    <>
      <Field
        label={repair ? 'Hand-off reconciliation' : 'Active Memory postmortem'}
        hint={
          mode === 'auto'
            ? p.agents.length
              ? 'Uses the first agent worker, or the first agent verifier if there are no agent workers.'
              : repair
                ? 'Choose an explicit runtime because this graph has no agents.'
                : 'Skipped because this graph has no agents.'
            : undefined
        }
      >
        <select
          value={mode}
          onChange={(e) => update((config) => selectMode(config, e.target.value, p.agents), 'mode')}
        >
          <option value="auto">Auto</option>
          <option value="source" disabled={!p.agents.length}>
            From agent
          </option>
          <option value="explicit">Explicit</option>
          {!repair && <option value="off">Off</option>}
        </select>
      </Field>
      {repair && (
        <Field
          label="Conflict instructions"
          hint="Used only if a clean Git merge fails. Leave empty for the default instructions."
        >
          <textarea
            value={runtime.globalAgents?.[role]?.instructions ?? ''}
            onChange={(e) =>
              update((config) => {
                if (e.target.value) config.instructions = e.target.value;
                else delete config.instructions;
              }, 'instructions')
            }
          />
        </Field>
      )}
      {mode === 'source' && sourceNode && (
        <Field label="Source agent">
          <select
            value={sourceNode}
            onChange={(e) => update((config) => (config.sourceNode = e.target.value), 'sourceNode')}
          >
            {!p.agents.includes(sourceNode) && (
              <option disabled value={sourceNode}>
                {sourceNode} (unavailable)
              </option>
            )}
            {p.agents.map((name) => (
              <option key={name}>{name}</option>
            ))}
          </select>
        </Field>
      )}
      {mode === 'explicit' && binding && (
        <>
          <Field label={label + ' harness and provider'}>
            <select
              value={binding.lane ? selected : ''}
              onChange={(e) =>
                setBinding(
                  'lane',
                  e.target.value === '' ? undefined : lanes[Number(e.target.value)]
                )
              }
            >
              <option value="">Use run defaults</option>
              {binding.lane && selected < 0 && (
                <option value={-1} disabled>
                  {lane.harness} / {lane.provider} (unavailable)
                </option>
              )}
              {lanes.map(({ harness, provider }, index) => (
                <option key={index} value={index}>
                  {harness} / {provider}
                </option>
              ))}
            </select>
          </Field>
          <ModelPicker
            label={label + ' model'}
            harness={lane.harness}
            provider={lane.provider}
            suggestions={modelGroups(
              runtime,
              p.recentModels?.(lane.harness, lane.provider) ?? [],
              binding.model ?? '',
              lane
            )}
            value={binding.model ?? ''}
            invalid={invalid}
            onChange={(value) => setBinding('model', value)}
          />
          <Field label={label + ' reasoning'}>
            <select
              value={binding.effort ?? ''}
              onChange={(e) => setBinding('effort', e.target.value)}
            >
              <option value="">Default</option>
              {(p.schema?.$defs?.ReasoningEffort?.enum ?? []).map((v: string) => (
                <option key={v}>{v}</option>
              ))}
            </select>
          </Field>
        </>
      )}
    </>
  );
}
