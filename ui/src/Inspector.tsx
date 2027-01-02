import { activityLabel } from './node-presentation';
import { DecisionControls } from './DecisionControls';
import { useEffect, useRef, useState, type ReactNode } from 'react';
import { CalledProfile, CallSteps, LockedNotice, type CallControls } from './CalledProfile';
import { Field } from './Field';
import { InspectorPanel } from './InspectorPanel';
import { InspectorHeader } from './InspectorHeader';
import { NodeTrail } from './NodeTrail';
import { NumberField } from './NumberField';
import { useInspectorDrafts } from './inspector-drafts';
export { Field } from './Field';
import { ArrowDown, ArrowUp, Braces, ChevronRight, Trash2 } from 'lucide-react';
import {
  bindingFor,
  children,
  clone,
  executable,
  replaceNode,
  type Document,
  type GraphNode,
  REQUEST_WORKER,
} from './domain';
import { WorkerControl } from './WorkerControl';
import { isDeliveryKind, type WorkerOption } from './workers';
import { GuardEditor } from './GuardEditor';
import { reviewSources } from './simple-controls';
import { LoopStopField } from './LoopStopField';
import { endsEarly } from './guards';
import { ModelPicker } from './ModelPicker';
import { modelGroups } from './models';
import { effectiveLane } from './runtime-readiness';
import { usePendingText } from './pending-edits';
import { NodeDataEditor } from './NodeDataEditor';
import { nodeInputRows } from './node-data';
import { OutcomeSettings } from './OutcomeSettings';
import { PublicationsEditor } from './PublicationsEditor';
import { analyzeWorkflowOutcomes } from './workflow-outcomes';
import { editableActivityRole, makeReadOnlyVerifier, makeWritingAgent } from './activity-access';
export type InspectorProps = {
  document: Document;
  node?: GraphNode;
  parent?: GraphNode;
  edit: (d: Document, key?: string) => void;
  updateNode: (n: GraphNode) => void;
  openJson: (target: string) => void;
  openRuntime: () => void;
  /** Model IDs saved earlier with a harness and provider, offered as suggestions. */
  recentModels?: (harness: string, provider: string) => string[];
  move: (offset: number) => void;
  remove: () => void;
  close: () => void;
  schema: any;
  workers: WorkerOption[];
  profileNames?: readonly string[];
  replaceBody: (name: string) => void;
  wrapBody: (name: string) => void;
  selectNode: (name: string) => void;
  addOtherwise: (name: string) => void;
  /** For a step that runs a saved profile: what the profile takes and returns, and its actions. */
  call?: CallControls;
  /** For a step shown from inside a saved profile: every setting is read-only. */
  locked?: { profile: string };
};
/** Settings that are looked at, not changed, when the step belongs to a saved profile. */
function Lockable({ locked, children }: { locked: boolean; children: ReactNode }) {
  return locked ? (
    <fieldset disabled className="node-data-fields">
      {children}
    </fieldset>
  ) : (
    <>{children}</>
  );
}
/** What the inspector calls the selected node: the run itself, a delivery, or its kind of work. */
function inspectorTitle(doc: Document, node: GraphNode | undefined, bindingKind?: string): string {
  if (!node) return 'Nothing selected';
  if (isDeliveryKind(bindingKind))
    return bindingKind === 'comment_delivery' ? 'Comment delivery' : 'Git delivery';
  if (node.name === doc.graph.root.name) return 'Run settings';
  if (node.kind === 'choice') return 'Decision';
  if (node.kind === 'succeed') return 'Run result';
  if (node.kind === 'fail') return 'Stop outcome';
  if (node.kind === 'map') return 'For each item';
  if (node.kind === 'loop') return 'Repeat';
  if (node.kind === 'par') return 'In parallel';
  return activityLabel(node.kind, bindingKind, node.worker);
}

export function Inspector(p: InspectorProps) {
  const drafts = useInspectorDrafts();
  const { document: doc, node } = p;
  const scroll = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (scroll.current) scroll.current.scrollTop = 0;
  }, [node?.name]);
  const binding = node ? bindingFor(doc.runtime, node.name) : undefined;
  const delivery = isDeliveryKind(binding?.kind);
  // An agent's step is edited in reading order: what it should do, what it gets, what it returns.
  // How it runs (worker, model, limits) is folded under that. Other workers keep their own order.
  const agentStep = !!node && executable(node) && binding?.kind === 'agent';
  const graphChange = (key: string, value: any) => {
    if (node) p.updateNode({ ...node, [key]: value });
  };
  return (
    <InspectorPanel className="inspector" label="Profile inspector">
      <InspectorHeader
        trail={
          node && (
            <NodeTrail
              document={doc}
              name={node.name}
              rootLabel="Run settings"
              select={p.selectNode}
            />
          )
        }
        title={agentStep ? stepTitle(node!.name) : inspectorTitle(doc, node, binding?.kind)}
        kind={
          agentStep && stepTitle(node!.name) !== inspectorTitle(doc, node, binding?.kind)
            ? inspectorTitle(doc, node, binding?.kind)
            : undefined
        }
        close={p.close}
      />
      <div className="inspector-scroll" ref={scroll}>
        {p.locked && node && <LockedNotice profile={p.locked.profile} />}
        {node ? (
          <Lockable locked={!!p.locked}>
            <NameField
              key={node.name}
              name={node.name}
              onChange={(value) => {
                p.updateNode({ ...node, name: value });
                drafts.rename(node.name, value);
              }}
            />
            <BranchCondition p={p} node={node} />
            {node.kind === 'choice' && <ChoiceBranches p={p} node={node} />}
            {!agentStep && <WorkerSettings p={p} node={node} binding={binding} />}
            {/* A question to a person has no instructions: the person is shown its "text" input. */}
            {executable(node) &&
              !delivery &&
              !['script', 'request'].includes(binding?.kind ?? '') && (
                <InstructionsField
                  node={node}
                  guided={agentStep}
                  onChange={(value) => graphChange('instructions', value)}
                />
              )}
            {!agentStep && (
              <RunSettings
                p={p}
                node={node}
                binding={binding}
                delivery={delivery}
                graphChange={graphChange}
              />
            )}
            {node.kind === 'loop' && <LoopSettings p={p} node={node} graphChange={graphChange} />}
            {node.kind === 'map' && (
              <NumberField
                key={`${node.name}-items`}
                node={node.name}
                field="maxItems"
                label="Concurrent items"
                value={node.maxItems}
                onChange={(value) => graphChange('maxItems', value)}
              />
            )}
            {node.kind === 'profile' && (
              <ProfileSettings p={p} node={node} graphChange={graphChange} />
            )}
            {node.kind === 'fail' && (
              <Field label="Failure reason">
                <input
                  value={node.reason ?? ''}
                  onChange={(e) => graphChange('reason', e.target.value)}
                />
              </Field>
            )}
            <NodeDataEditor
              key={`${node.name}-data`}
              document={doc}
              node={node}
              edit={p.edit}
              openJson={p.openJson}
              selectNode={p.selectNode}
            />
            {node.kind === 'profile' && p.call && <CallSteps call={p.call} />}
            {/* The run itself reads in order too: what it is given, then what it returns. */}
            <OutcomeSettings
              key={`${node.name}-outcomes`}
              document={doc}
              node={node}
              edit={p.edit}
              selectNode={p.selectNode}
            />
            {agentStep && (
              <SettingsSection
                key={`${node.name}-settings`}
                open={!binding?.model || drafts.pendingMcp}
                summary={settingsSummary(node, binding)}
              >
                <WorkerSettings p={p} node={node} binding={binding} />
                <RunSettings
                  p={p}
                  node={node}
                  binding={binding}
                  delivery={delivery}
                  graphChange={graphChange}
                />
              </SettingsSection>
            )}
            {(node.kind === 'succeed' ||
              (node.kind === 'verifier' && node.worker === REQUEST_WORKER)) && (
              <PublicationsEditor document={doc} node={node} onChange={p.updateNode} />
            )}
            <NodeActions p={p} node={node} />
          </Lockable>
        ) : (
          <div className="inspector-empty">Select a node to edit its configuration.</div>
        )}
      </div>
    </InspectorPanel>
  );
}
type GraphChange = (key: string, value: any) => void;

/** On a path of a decision: the condition that takes it. */
function BranchCondition({ p, node }: { p: InspectorProps; node: GraphNode }) {
  const parent = p.parent;
  const branch =
    parent?.kind === 'choice'
      ? parent.branches.find((b: any) => b.node.name === node.name)
      : undefined;
  if (!parent || !branch) return null;
  return (
    <details className="schema-editor" open>
      <summary>Branch condition</summary>
      <GuardEditor
        key={node.name}
        document={p.document}
        node={parent}
        value={branch.when}
        onChange={(when) =>
          p.edit(
            replaceNode(p.document, parent.name, {
              ...parent,
              branches: parent.branches.map((b: any) =>
                b.node.name === node.name ? { ...b, when } : b
              ),
            })
          )
        }
      />
    </details>
  );
}

/** A decision's paths, each opened by a click, and the path it takes otherwise. */
function ChoiceBranches({ p, node }: { p: InspectorProps; node: GraphNode }) {
  const foldedFailures = new Set(
    analyzeWorkflowOutcomes(p.document)
      .policies.filter((policy) => policy.choiceName === node.name)
      .map((policy) => policy.branchIndex)
  );
  return (
    <div className="choice-branches">
      {node.branches.map((branch: any, i: number) =>
        foldedFailures.has(i) ? null : (
          <button
            key={branch.node.name}
            className="group-open"
            onClick={() => p.selectNode(branch.node.name)}
          >
            Branch {i + 1}
            <span>
              {branch.node.name}
              <ChevronRight size={14} />
            </span>
          </button>
        )
      )}
      {node.otherwise ? (
        <button className="group-open" onClick={() => p.selectNode(node.otherwise.name)}>
          Otherwise
          <span>
            {node.otherwise.name}
            <ChevronRight size={14} />
          </span>
        </button>
      ) : (
        <button className="text-button" onClick={() => p.addOtherwise(node.name)}>
          Add otherwise branch
        </button>
      )}
    </div>
  );
}

/** A repeat: the steps that decide it, how many rounds it runs, and what stops it early. */
function LoopSettings({
  p,
  node,
  graphChange,
}: {
  p: InspectorProps;
  node: GraphNode;
  graphChange: GraphChange;
}) {
  return (
    <>
      <div className="loop-reviewers">
        {reviewSources(node).map((name) => (
          <button key={name} className="group-open" onClick={() => p.selectNode(name)}>
            Decided by{' '}
            <span>
              {name.replaceAll('_', ' ')}
              <ChevronRight size={14} />
            </span>
          </button>
        ))}
      </div>
      <NumberField
        key={`${node.name}-rounds`}
        node={node.name}
        field="maxIterations"
        label={endsEarly(node) ? 'Rounds at most' : 'Rounds'}
        value={node.maxIterations}
        onChange={(value) => graphChange('maxIterations', value)}
      />
      <LoopStopField
        key={`${node.name}-stop`}
        loop={node}
        root={p.document.graph.root}
        onChange={(until) => graphChange('until', until)}
      />
    </>
  );
}

/** A step that runs a saved profile: which one, and what that profile takes and returns. */
function ProfileSettings({
  p,
  node,
  graphChange,
}: {
  p: InspectorProps;
  node: GraphNode;
  graphChange: GraphChange;
}) {
  return (
    <>
      <Field label="Saved profile">
        <select
          value={node.profile}
          onChange={(event) => graphChange('profile', event.target.value)}
        >
          {!p.profileNames?.includes(node.profile) && (
            <option value={node.profile}>{node.profile}</option>
          )}
          {p.profileNames?.map((name) => (
            <option key={name}>{name}</option>
          ))}
        </select>
      </Field>
      {p.call && <CalledProfile call={p.call} />}
    </>
  );
}

/** Moving the node among its siblings, its JSON, and taking it out. */
function NodeActions({ p, node }: { p: InspectorProps; node: GraphNode }) {
  const parent = p.parent;
  return (
    <>
      {parent && ['seq', 'par', 'choice'].includes(parent.kind) && (
        <div className="order-control">
          <span>{parent.kind === 'seq' ? 'Execution order' : 'Branch order'}</span>
          <div>
            <button
              className="icon-button"
              title="Move earlier"
              aria-label="Move earlier"
              disabled={
                children(parent)[0]?.name === node.name ||
                (parent.kind === 'choice' && parent.otherwise?.name === node.name)
              }
              onClick={() => p.move(-1)}
            >
              <ArrowUp size={16} />
            </button>
            <button
              className="icon-button"
              title="Move later"
              aria-label="Move later"
              disabled={
                children(parent).at(-1)?.name === node.name ||
                (parent.kind === 'choice' && parent.branches.at(-1)?.node.name === node.name)
              }
              onClick={() => p.move(1)}
            >
              <ArrowDown size={16} />
            </button>
          </div>
        </div>
      )}
      <div className="section-rule" />
      <button
        className="icon-button"
        title="Node JSON"
        aria-label="Node JSON"
        onClick={() => p.openJson(node.name)}
      >
        <Braces size={15} />
      </button>
      {node.name !== p.document.graph.root.name &&
        (parent && ['loop', 'map'].includes(parent.kind) ? (
          <button className="text-button remove-node" onClick={() => p.replaceBody(parent.name)}>
            Replace body
          </button>
        ) : (
          <button className="text-button danger remove-node" onClick={p.remove}>
            <Trash2 size={15} /> Remove node
          </button>
        ))}
    </>
  );
}

/** "review_feedback" reads "Review feedback". */
function stepTitle(name: string) {
  const words = name.replaceAll('_', ' ').replaceAll('-', ' ');
  return words.charAt(0).toUpperCase() + words.slice(1);
}

/** The folded settings in a few words: who runs the step and on which model. */
function settingsSummary(node: GraphNode, binding: ReturnType<typeof bindingFor>) {
  return [
    node.kind === 'verifier' ? 'Read-only' : 'Can change files',
    binding?.model || 'No model chosen',
    binding?.effort ? `${binding.effort} reasoning` : '',
  ]
    .filter(Boolean)
    .join(' · ');
}

/** Who does the work, and whether it may change the workspace. */
function WorkerSettings({
  p,
  node,
  binding,
}: {
  p: InspectorProps;
  node: GraphNode;
  binding: ReturnType<typeof bindingFor>;
}) {
  const doc = p.document;
  const [accessError, setAccessError] = useState('');
  useEffect(() => setAccessError(''), [node]);
  return (
    <>
      {executable(node) && (
        <WorkerControl
          key={`${node.name}-worker`}
          document={doc}
          node={node}
          workers={p.workers}
          profileNames={p.profileNames}
          onChange={p.edit}
        />
      )}
      {editableActivityRole(node, binding) && (
        <div className="access-control">
          <span className="access-label">Access</span>
          <p>
            {node.kind === 'step'
              ? 'Can change files in the workspace. A Verifier is the read-only kind of step: it cannot change files, and it returns an outcome you name that decisions and loops act on.'
              : 'Read-only: it cannot change files. It returns an outcome you name, such as accepted or rejected, or billing, shipping or other, that decisions and loops act on.'}
          </p>
          <button
            type="button"
            className="text-button"
            title={node.kind === 'step' ? 'Make read-only Verifier' : 'Make writing Agent'}
            onClick={() => {
              try {
                p.edit(
                  (node.kind === 'step' ? makeReadOnlyVerifier : makeWritingAgent)(doc, node.name)
                );
                setAccessError('');
              } catch (cause) {
                setAccessError((cause as Error).message);
              }
            }}
          >
            {node.kind === 'step' ? 'Make read-only Verifier' : 'Make writing Agent'}
          </button>
          {accessError && (
            <p className="error-text" role="alert">
              {accessError}
            </p>
          )}
        </div>
      )}
    </>
  );
}

/**
 * What the step should do. For an agent this leads the inspector, with the names of what the
 * step receives beside it, because the instructions can only build on those.
 */
function InstructionsField({
  node,
  guided,
  onChange,
}: {
  node: GraphNode;
  guided: boolean;
  onChange: (value: string) => void;
}) {
  const inputs = nodeInputRows(node).map((field) => field.name);
  return (
    <Field label="Instructions">
      <textarea
        rows={guided ? 11 : 7}
        value={node.instructions ?? ''}
        onChange={(e) => onChange(e.target.value)}
        placeholder="What should this agent do?"
      />
      {guided && (
        <small className="instructions-hint">
          {inputs.length
            ? `It works from these instructions and its inputs: ${inputs.join(', ')}.`
            : 'It works from these instructions alone until you give it inputs below.'}
        </small>
      )}
    </Field>
  );
}

function RunSettings({
  p,
  node,
  binding,
  delivery,
  graphChange,
}: {
  p: InspectorProps;
  node: GraphNode;
  binding: ReturnType<typeof bindingFor>;
  delivery: boolean;
  graphChange: (key: string, value: any) => void;
}) {
  const doc = p.document;
  const lane = effectiveLane(doc.runtime, binding);
  const bindingChange = (key: string, value: any) => {
    const next = clone(doc);
    if (value === '') delete next.runtime.nodes[node.name][key];
    else next.runtime.nodes[node.name][key] = value;
    p.edit(next, `binding.${node.name}.${key}`);
  };
  if (!executable(node) || delivery) return null;
  return (
    <>
      {binding?.kind === 'decision' && (
        <DecisionControls node={node.name} binding={binding} onChange={bindingChange} />
      )}
      {binding?.kind === 'agent' && (
        <>
          <ModelPicker
            label="Model"
            harness={lane.harness}
            provider={lane.provider}
            suggestions={modelGroups(
              doc.runtime,
              p.recentModels?.(lane.harness, lane.provider) ?? [],
              binding.model ?? '',
              lane
            )}
            value={binding.model ?? ''}
            onChange={(value) => bindingChange('model', value)}
            openRuntime={p.openRuntime}
          />
          <div className="field-row">
            <Field label="Reasoning">
              <select
                value={binding.effort ?? ''}
                onChange={(e) => bindingChange('effort', e.target.value)}
              >
                <option value="">Default</option>
                {(p.schema?.$defs?.ReasoningEffort?.enum ?? []).map((v: string) => (
                  <option key={v}>{v}</option>
                ))}
              </select>
            </Field>
            <Field label="Session">
              <select
                value={binding.sessionScope ?? 'execution'}
                onChange={(e) => bindingChange('sessionScope', e.target.value)}
              >
                <option value="execution">Per execution</option>
                <option value="node_instance">Per node</option>
              </select>
            </Field>
          </div>
        </>
      )}
      <div className="field-row">
        {node.kind === 'verifier' && editableActivityRole(node, binding) && (
          <Field label="Attempts">
            {[1, 2].includes(node.attempts) ? (
              <select
                value={node.attempts}
                onChange={(event) => graphChange('attempts', Number(event.target.value))}
              >
                <option value={1}>1</option>
                <option value={2}>2</option>
              </select>
            ) : (
              <button
                className="text-button"
                aria-label="Attempts JSON"
                onClick={() => p.openJson(node.name)}
              >
                {String(node.attempts ?? 'JSON')} <Braces size={14} />
              </button>
            )}
          </Field>
        )}
        {!node.launch && (
          <NumberField
            key={`${node.name}-timeout`}
            node={node.name}
            field="timeoutMs"
            label="Timeout (ms)"
            value={node.timeoutMs}
            optional
            placeholder={node.worker === REQUEST_WORKER ? '7 days (604800000)' : 'No limit'}
            onChange={(value) => {
              const next = { ...node };
              if (value === undefined) delete next.timeoutMs;
              else next.timeoutMs = value;
              p.updateNode(next);
            }}
          />
        )}
      </div>
    </>
  );
}

function NameField({ name, onChange }: { name: string; onChange: (n: string) => void }) {
  const [value, setValue] = useState(name),
    [error, setError] = useState('');
  usePendingText(value !== name);
  function apply() {
    if (value === name) return;
    if (!/^[A-Za-z_][A-Za-z0-9_.-]*$/.test(value) || value.length > 128) {
      setValue(name);
      setError(
        'Name unchanged. Use a letter or underscore, then letters, numbers, dots, dashes or underscores.'
      );
      return;
    }
    try {
      onChange(value);
      setError('');
    } catch (e) {
      setValue(name);
      setError(`Name unchanged. ${(e as Error).message}`);
    }
  }
  return (
    <Field label="Name">
      <input
        value={value}
        onChange={(e) => setValue(e.target.value)}
        onBlur={apply}
        onKeyDown={(e) => {
          if (e.key === 'Enter') apply();
          if (e.key === 'Escape') {
            setValue(name);
            setError('');
          }
        }}
      />
      {error && (
        <small role="alert" className="error-text">
          {error}
        </small>
      )}
    </Field>
  );
}

/**
 * A step's settings: open at first while the step still needs a model, then as the author leaves
 * it. Typing the model does not close it under the cursor.
 */
function SettingsSection({
  open,
  summary,
  children,
}: {
  open: boolean;
  summary: string;
  children: ReactNode;
}) {
  const [shown, setShown] = useState(open);
  return (
    <details
      className="inspector-settings"
      open={shown}
      onToggle={(event) => setShown(event.currentTarget.open)}
    >
      <summary>
        <ChevronRight size={14} aria-hidden="true" />
        Settings
        <small>{summary}</small>
      </summary>
      <div className="inspector-settings-body">{children}</div>
    </details>
  );
}
