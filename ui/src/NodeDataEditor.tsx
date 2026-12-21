import { isDeliveryKind } from './workers';
import { useEffect, useRef, useState } from 'react';
import { Braces, Plus, Trash2 } from 'lucide-react';
import { useAuthoring } from './AuthoringProvider';
import {
  allNodes,
  dataProducer,
  executable,
  findNode,
  type Document,
  type GraphNode,
} from './domain';
import { usePendingText } from './pending-edits';
import {
  editableFieldType,
  freshType,
  recordFields,
  typeChoiceLabels,
  typeLabels,
  typePhrase,
  typeSummary,
  type Payload,
} from './schema';
import {
  editOutputField,
  inputSourceId,
  inputSourceLabel,
  mapSourceLabel,
  nodeDataChoices,
  nodeInputRows,
  nodeOutputFields,
  removeOutputField,
  renameInputField,
  uniqueDataField,
  type NodeDataAction,
  type NodeDataChoice,
  type NodeOutputField,
} from './node-data';
import {
  collectionHints,
  explainRefusal,
  inputHints,
  unavailableSource,
  type DataHint,
} from './data-guidance';
import './node-data.css';

/** Two input events may arrive before React paints the disabled state. */
export async function withDataEditLock(
  pending: { current: boolean },
  action: () => Promise<void>
): Promise<void> {
  if (pending.current)
    throw new Error(
      'The previous data edit is still applying. Wait for it to finish, then retry this edit.'
    );
  pending.current = true;
  try {
    await action();
  } finally {
    pending.current = false;
  }
}

export function NodeDataEditor({
  document,
  node,
  edit,
  openJson,
  selectNode,
}: {
  document: Document;
  node: GraphNode;
  edit: (document: Document) => void;
  openJson: (target: string) => void;
  selectNode: (name: string) => void;
}) {
  const authoring = useAuthoring();
  const [busy, setBusy] = useState(false),
    [error, setError] = useState('');
  const { outputs: profileOutputs, readable } = useProfileOutputs(document);
  const dataDocument = { ...document, profileOutputs };
  const root = node.name === document.graph.root.name;
  const fixed =
    isDeliveryKind(document.runtime.nodes[node.name]?.kind) ||
    document.runtime.nodes[node.name]?.kind === 'request';
  const ask = node.worker === 'builtin.request.ask@1';
  usePendingText(busy);
  const current = useRef(document),
    mounted = useRef(true),
    pending = useRef(false);
  current.current = document;
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  function local(apply: () => Document) {
    try {
      edit(apply());
      setError('');
    } catch (cause) {
      setError((cause as Error).message);
    }
  }
  async function change(action: NodeDataAction) {
    try {
      await withDataEditLock(pending, async () => {
        setBusy(true);
        setError('');
        const before = JSON.stringify(document);
        try {
          // Busy while it waits for the host's reading, so that saving waits for this edit too.
          if (connectsSavedProfile(document, action) && !(await readable()))
            throw new Error(
              'A saved profile’s result can be connected once the profile is complete. Give every group a step first, then connect it.'
            );
          const next = await authoring.data(document, action);
          if (!mounted.current) return;
          if (JSON.stringify(current.current) !== before)
            throw new Error('The profile changed. Apply this edit again.');
          edit(next);
        } finally {
          if (mounted.current) setBusy(false);
        }
      });
    } catch (cause) {
      if (mounted.current) setError(explainRefusal((cause as Error).message));
    }
  }
  // A refusal is shown where the author is looking, not below the fold of a long panel.
  const refusal = useRef<HTMLParagraphElement>(null);
  useEffect(() => {
    if (error) refusal.current?.scrollIntoView?.({ block: 'nearest' });
  }, [error]);
  const rootFields = Object.entries(recordFields(document.graph.initialInput) ?? {}).map(
    ([name, field]) => ({ name, ...field })
  );
  const outputs = nodeOutputFields(node, profileOutputs);
  return (
    <div
      className="node-data-editor"
      aria-busy={busy}
      onKeyDown={(event) => event.key === 'Escape' && setError('')}
    >
      <fieldset disabled={busy} className="node-data-fields">
        {root && (
          <DataSection
            title="Inputs"
            hint="What someone provides when they start a run. Steps pick these up as their inputs."
            raw={() => openJson('graph')}
          >
            {rootFields.map((field) => (
              <DeclaredField
                key={field.name}
                field={{ ...field, channel: 'out' }}
                label="Input"
                onChange={(next) =>
                  void change({
                    kind: 'run_input_field',
                    before: field.name,
                    name: next.name,
                    type: next.type,
                    required: next.required,
                  })
                }
                remove={() => void change({ kind: 'remove_run_input', name: field.name })}
                raw={() => openJson('graph')}
              />
            ))}
            {!recordFields(document.graph.initialInput) &&
              document.graph.initialInput?.kind !== 'null' && (
                <span className="node-data-type">{typePhrase(document.graph.initialInput)}</span>
              )}
            {(recordFields(document.graph.initialInput) ||
              document.graph.initialInput?.kind === 'null') && (
              <button
                className="text-button"
                onClick={() =>
                  void change({
                    kind: 'run_input_field',
                    name: uniqueDataField(rootFields),
                    type: { kind: 'string' },
                    required: true,
                  })
                }
              >
                <Plus size={14} /> Add input
              </button>
            )}
          </DataSection>
        )}
        {executable(node) && (
          <BoundFields
            title="Inputs"
            document={dataDocument}
            node={node}
            change={change}
            rename={(before, after) =>
              local(() => renameInputField(document, node.name, before, after))
            }
            raw={() => openJson(node.name)}
            fixed={fixed && !ask}
            fixedFields={ask ? ['text'] : []}
            busy={busy}
            hint="What this step is given when it starts. Its instructions can refer to each input by name."
            hints={inputHints(dataDocument, node)}
            selectNode={selectNode}
          />
        )}
        {node.kind === 'map' && (
          <DataSection
            title="Inputs"
            hint="The list this group works through. The steps inside run once for every item."
            raw={() => openJson(node.name)}
          >
            <label className="node-data-source-label">
              Collection
              <CollectionSelect document={dataDocument} node={node} change={change} busy={busy} />
            </label>
            <Hints hints={collectionHints(dataDocument, node)} selectNode={selectNode} />
          </DataSection>
        )}
        {node.kind === 'succeed' && (
          <BoundFields
            title="Outputs"
            document={dataDocument}
            node={node}
            change={change}
            rename={(before, after) =>
              local(() => renameInputField(document, node.name, before, after))
            }
            raw={() => openJson(node.name)}
            busy={busy}
            hint="What the run returns when it finishes here. Pick each value from a step that produced it."
          />
        )}
        {node.kind === 'profile' && (
          <SavedProfileOutputs
            outputs={outputs}
            answered={!!profileOutputs && Object.hasOwn(profileOutputs, node.name)}
            raw={() => openJson(node.name)}
          />
        )}
        {executable(node) && (
          <DataSection
            title="Outputs"
            hint={
              fixed
                ? undefined
                : 'What this step hands on. Later steps and the run result can use each output by name.'
            }
            raw={() => openJson(node.name)}
          >
            {outputs.map((field) => (
              <DeclaredField
                key={`${field.channel}:${field.name}`}
                field={field}
                label={field.channel === 'signal' ? 'Outcome' : 'Output'}
                fixed={fixed}
                onChange={(next) => local(() => editOutputField(document, node.name, field, next))}
                remove={() => local(() => removeOutputField(document, node.name, field))}
                raw={() => openJson(node.name)}
              />
            ))}
            {['output', ...(node.kind === 'verifier' ? ['diagnostic'] : [])].map((channel) =>
              !recordFields(node[channel]) && node[channel]?.kind !== 'null' && node[channel] ? (
                <span key={channel} className="node-data-type">
                  {typePhrase(node[channel])}
                </span>
              ) : null
            )}
            {!fixed &&
              (recordFields(node.output) ||
                node.output?.kind === 'null' ||
                node.output === undefined) && (
                <div className="node-data-add-actions">
                  <button
                    className="text-button"
                    onClick={() =>
                      local(() =>
                        editOutputField(document, node.name, undefined, {
                          name: uniqueDataField(outputs, 'result'),
                          channel: 'out',
                          type: { kind: 'string' },
                          required: true,
                        })
                      )
                    }
                  >
                    <Plus size={14} /> Add output
                  </button>
                  {node.kind === 'verifier' && (
                    <button
                      className="text-button"
                      onClick={() =>
                        local(() =>
                          editOutputField(document, node.name, undefined, {
                            name: uniqueDataField(outputs, 'verdict'),
                            channel: 'signal',
                            type: { kind: 'enum', values: ['accepted', 'rejected'] },
                            required: true,
                          })
                        )
                      }
                    >
                      <Plus size={14} /> Add outcome
                    </button>
                  )}
                </div>
              )}
          </DataSection>
        )}
        {!root && ['seq', 'choice', 'par', 'loop', 'map'].includes(node.kind) && (
          <DataSection
            title="Outputs"
            hint="What the steps inside hand on. Open a step to change its outputs."
            raw={() => openJson(node.name)}
          >
            {allNodes(node)
              .filter(dataProducer)
              .flatMap((child) =>
                nodeOutputFields(child, profileOutputs).map((field) => (
                  <button
                    key={`${child.name}:${field.channel}:${field.name}`}
                    className="node-data-child"
                    onClick={() => selectNode(child.name)}
                  >
                    <span>
                      {child.name} · {field.name}
                    </span>
                    <small>{field.channel === 'signal' ? 'Outcome' : typePhrase(field.type)}</small>
                  </button>
                ))
              )}
          </DataSection>
        )}
      </fieldset>
      {busy && (
        <p className="node-data-type" role="status">
          Applying changes…
        </p>
      )}
      {error && (
        <p className="error-text" role="alert" ref={refusal}>
          {error}
        </p>
      )}
    </div>
  );
}

/** Whether an edit connects the result of a saved-profile step, to an input or as a collection. */
const connectsSavedProfile = (document: Document, action: NodeDataAction) =>
  (action.kind === 'connect' || action.kind === 'map_collection') &&
  action.source.kind === 'node_output' &&
  findNode(document.graph.root, action.source.node)?.kind === 'profile';

/** The saved profile each saved-profile step of a draft calls, by step. */
const callsOf = (document: Document) =>
  Object.fromEntries(
    allNodes(document.graph.root)
      .filter((node) => node.kind === 'profile')
      .map((node) => [node.name, node.profile as unknown])
  );

type ProfileRead = {
  outputs: NonNullable<Document['profileOutputs']>;
  calls: Record<string, unknown>;
};
/** The last answer for each draft: the panel opens again on every step, and starts from it. */
const lastRead = new Map<string, ProfileRead>();

/**
 * What the host resolved of the saved profiles this draft calls; unset until it answered.
 *
 * The read follows the draft and is not something the author did, so a read that fails raises
 * nothing: the host cannot read a draft that is not whole yet, such as one with a group still
 * without steps. Connecting a saved profile's result needs the same reading, so `readable` waits
 * for the read of the draft as it is now and says whether the host could read it. What the host
 * said of a step before holds while that step calls the same saved profile, also across such a
 * draft.
 */
function useProfileOutputs(document: Document) {
  const authoring = useAuthoring();
  const [read, setRead] = useState(() => lastRead.get(document.name));
  const reading = useRef<Promise<boolean>>(Promise.resolve(true));
  const calls = callsOf(document);
  useEffect(() => {
    reading.current = Promise.resolve(true);
    if (!Object.keys(calls).length) return setRead(undefined);
    const controller = new AbortController();
    const request = authoring.profileOutputs?.(document, controller.signal);
    if (!request) return;
    reading.current = request.then(
      (outputs) => {
        if (controller.signal.aborted) return false;
        lastRead.set(document.name, { outputs, calls });
        setRead({ outputs, calls });
        return true;
      },
      () => false
    );
    return () => controller.abort();
  }, [document.graph, document.runtime, authoring]);
  // A read the draft's next change replaced says nothing: wait for the one that replaced it.
  const readable = async () => {
    for (;;) {
      const pending = reading.current;
      const answer = await pending;
      if (pending === reading.current) return answer;
    }
  };
  const outputs =
    read &&
    Object.fromEntries(
      Object.entries(read.outputs).filter(
        ([step]) => Object.hasOwn(calls, step) && calls[step] === read.calls[step]
      )
    );
  return { outputs, readable };
}

/** A saved-profile step's results are the saved profile's own: they are listed, not edited. */
function SavedProfileOutputs({
  outputs,
  answered,
  raw,
}: {
  outputs: NodeOutputField[];
  /** Nothing is said about the list while the host has not answered. */
  answered: boolean;
  raw: () => void;
}) {
  // A result the profile returns in only some of the ways it completes is not there every time.
  const hint = outputs.length
    ? 'What later steps can read: the results the saved profile returns every time it completes. Pick one as the source of a later step’s input.'
    : 'Later steps can read no result of the saved profile: it has no named result that it returns every time it completes. They see the files it changed.';
  return (
    <DataSection title="Outputs" raw={raw} hint={answered ? hint : undefined}>
      {outputs.map((field) => (
        <span key={JSON.stringify(field.path)}>
          {field.name} · {typePhrase(field.type)}
        </span>
      ))}
    </DataSection>
  );
}

function DataSection({
  title,
  hint,
  raw,
  children,
}: {
  title: string;
  /** One plain sentence on what belongs in the section. */
  hint?: string;
  raw: () => void;
  children: React.ReactNode;
}) {
  return (
    <section className="node-data-section" aria-label={title}>
      <header>
        <h3>{title}</h3>
        <button
          className="icon-button"
          title={`${title} JSON`}
          aria-label={`${title} JSON`}
          onClick={raw}
        >
          <Braces size={14} />
        </button>
      </header>
      {hint && <p className="node-data-hint">{hint}</p>}
      {children}
    </section>
  );
}

/** Pointers about the data as it is wired now; a warning is something that will surprise a run. */
function Hints({
  hints,
  selectNode,
}: {
  hints: readonly DataHint[];
  selectNode?: (name: string) => void;
}) {
  return (
    <>
      {hints.map((hint) => (
        <p key={hint.text} className={`node-data-guidance ${hint.tone}`} role="note">
          {hint.text}
          {hint.go && selectNode && (
            <>
              {' '}
              <button
                type="button"
                className="text-button"
                onClick={() => selectNode(hint.go!.node)}
              >
                {hint.go.label}
              </button>
            </>
          )}
        </p>
      ))}
    </>
  );
}

const SOURCE_GROUPS: [NodeDataChoice['source']['kind'], string][] = [
  ['map_item', 'The current item'],
  ['run_input', 'Run inputs'],
  ['node_output', 'Earlier steps'],
  ['loop_input', 'From the previous round'],
];

/** Sources grouped by where the value comes from, so a long list reads as a few short ones. */
function SourceOptions({
  choices,
  document,
  node,
}: {
  choices: readonly NodeDataChoice[];
  document: Document;
  node: GraphNode;
}) {
  return (
    <>
      {SOURCE_GROUPS.map(([kind, label]) => {
        const group = choices.filter((choice) => choice.source.kind === kind);
        return group.length ? (
          <optgroup key={kind} label={label}>
            {group.map((choice) => {
              // Offered so the author sees it exists, but not as something that will work.
              const blocked = unavailableSource(document, node, choice.source);
              return (
                <option key={choice.id} value={choice.id} disabled={!!blocked}>
                  {choice.label}
                  {blocked && ' · not available in this group yet'}
                </option>
              );
            })}
          </optgroup>
        ) : null;
      })}
    </>
  );
}

export function BoundFields({
  title,
  document,
  node,
  change,
  rename,
  raw,
  fixed = false,
  fixedFields = [],
  busy = false,
  hint,
  hints = [],
  selectNode,
}: {
  title: 'Inputs' | 'Outputs';
  document: Document;
  node: GraphNode;
  change: (action: NodeDataAction) => Promise<void>;
  rename: (before: string, after: string) => void;
  raw: () => void;
  fixed?: boolean;
  fixedFields?: readonly string[];
  busy?: boolean;
  hint?: string;
  hints?: readonly DataHint[];
  selectNode?: (name: string) => void;
}) {
  const choices = nodeDataChoices(document, node),
    rows = nodeInputRows(node);
  const input = title === 'Inputs';
  const schema = node.kind === 'succeed' ? node.output : node.input;
  return (
    <DataSection title={title} hint={hint} raw={raw}>
      <Hints hints={hints.filter((entry) => !entry.field)} selectNode={selectNode} />
      {rows.map((field) => {
        const selected = inputSourceId(document, node, field.name, choices);
        const fixedField = fixed || fixedFields.includes(field.name);
        return (
          <div className="node-data-bound" key={field.name}>
            <div className="node-data-bound-heading">
              <DataText
                label={`${input ? 'Input' : 'Output'} ${field.name} name`}
                value={field.name}
                commit={(value) => rename(field.name, value)}
                disabled={fixedField || busy}
              />
              <span className="node-data-type">{typePhrase(field.type)}</span>
              {!fixedField && (
                <button
                  className="icon-button"
                  title={`Remove ${field.name}`}
                  aria-label={`Remove ${input ? 'input' : 'output'} ${field.name}`}
                  disabled={busy}
                  onClick={() =>
                    void change({
                      kind: 'remove_input',
                      target: { node: node.name, input: field.name },
                    })
                  }
                >
                  <Trash2 size={14} />
                </button>
              )}
            </div>
            <select
              aria-label={`Source for ${field.name}`}
              disabled={busy}
              value={selected}
              onChange={(event) => {
                const choice = choices.find((entry) => entry.id === event.target.value);
                if (choice)
                  void change({
                    kind: 'connect',
                    target: { node: node.name, input: field.name },
                    source: choice.source,
                  });
              }}
            >
              <option value="">Choose where it comes from</option>
              {selected && !choices.some((choice) => choice.id === selected) && (
                <option value={selected}>{inputSourceLabel(document, node, field.name)}</option>
              )}
              <SourceOptions choices={choices} document={document} node={node} />
            </select>
            <Hints
              hints={hints.filter((entry) => entry.field === field.name)}
              selectNode={selectNode}
            />
          </div>
        );
      })}
      {!recordFields(schema) && schema?.kind !== 'null' && (
        <span className="node-data-type">{typePhrase(schema)}</span>
      )}
      {!fixed && (recordFields(schema) || schema?.kind === 'null' || schema === undefined) && (
        <select
          className="node-data-add-source"
          aria-label={`Add ${input ? 'input' : 'output'} from`}
          disabled={busy}
          value=""
          onChange={(event) => {
            const choice = choices.find((entry) => entry.id === event.target.value);
            if (choice)
              void change({
                kind: 'connect',
                target: {
                  node: node.name,
                  input: uniqueDataField(rows, choice.source.path.at(-1) ?? 'result'),
                },
                source: choice.source,
              });
          }}
        >
          <option value="">+ Add {input ? 'input' : 'output'}</option>
          <SourceOptions choices={choices} document={document} node={node} />
        </select>
      )}
    </DataSection>
  );
}

function CollectionSelect({
  document,
  node,
  change,
  busy,
}: {
  document: Document;
  node: GraphNode;
  change: (action: NodeDataAction) => Promise<void>;
  busy: boolean;
}) {
  const choices = nodeDataChoices(document, node).filter((choice) => choice.type.kind === 'array');
  const label = mapSourceLabel(document, node);
  const selected =
    label === 'Choose collection'
      ? ''
      : (choices.find((choice) => choice.label === label)?.id ?? (node.over ? 'saved' : ''));
  return (
    <select
      aria-label="Collection"
      disabled={busy}
      value={selected}
      onChange={(event) => {
        const choice = choices.find((entry) => entry.id === event.target.value);
        if (choice) void change({ kind: 'map_collection', node: node.name, source: choice.source });
      }}
    >
      <option value="">Choose collection</option>
      {selected === 'saved' && <option value="saved">{label}</option>}
      {choices.map((choice) => (
        <option key={choice.id} value={choice.id}>
          {choice.label}
        </option>
      ))}
    </select>
  );
}

function DeclaredField({
  field,
  label,
  onChange,
  remove,
  raw,
  fixed = false,
}: {
  field: NodeOutputField;
  label: string;
  onChange: (next: NodeOutputField) => void;
  remove: () => void;
  raw: () => void;
  fixed?: boolean;
}) {
  return (
    <div className="node-data-declaration">
      <div className="node-data-declaration-heading">
        <DataText
          label={`${label} ${field.name} name`}
          value={field.name}
          commit={(name) => onChange({ ...field, name })}
          disabled={fixed}
        />
        {field.channel === 'signal' ? (
          <span className="node-data-type">Outcome</span>
        ) : (
          <TypeSelect
            label={`${label} ${field.name} type`}
            value={field.type}
            onChange={(type) => onChange({ ...field, type })}
            disabled={fixed}
            raw={raw}
          />
        )}
        {!fixed && (
          <button
            className="icon-button"
            aria-label={`Remove ${label.toLowerCase()} ${field.name}`}
            title={`Remove ${field.name}`}
            onClick={remove}
          >
            <Trash2 size={14} />
          </button>
        )}
      </div>
      {field.channel !== 'signal' && (
        <label className="node-data-required">
          <input
            aria-label={`${label} ${field.name} required`}
            type="checkbox"
            checked={field.required}
            disabled={fixed}
            onChange={(event) => onChange({ ...field, required: event.target.checked })}
          />
          Required
        </label>
      )}
      <TypeDetails
        label={`${label} ${field.name}`}
        type={field.type}
        change={(type) => onChange({ ...field, type })}
        raw={raw}
        disabled={fixed}
      />
    </div>
  );
}

function DataText({
  label,
  value,
  commit,
  disabled = false,
}: {
  label: string;
  value: string;
  commit: (value: string) => void;
  disabled?: boolean;
}) {
  const [draft, setDraft] = useState(value);
  usePendingText(draft !== value);
  useEffect(() => setDraft(value), [value]);
  const apply = () => {
    if (draft !== value) commit(draft);
  };
  return (
    <input
      aria-label={label}
      value={draft}
      disabled={disabled}
      onChange={(event) => setDraft(event.target.value)}
      onBlur={apply}
      onKeyDown={(event) => {
        if (event.key === 'Enter') {
          event.preventDefault();
          apply();
        }
        if (event.key === 'Escape') setDraft(value);
      }}
    />
  );
}

function TypeSelect({
  label,
  value,
  onChange,
  disabled,
  raw,
}: {
  label: string;
  value: Payload;
  onChange: (value: Payload) => void;
  disabled?: boolean;
  raw: () => void;
}) {
  if (!editableFieldType(value))
    return (
      <button className="text-button node-data-type" onClick={raw}>
        {typeSummary(value)} <Braces size={12} />
      </button>
    );
  return (
    <select
      aria-label={label}
      value={value.kind}
      disabled={disabled}
      onChange={(event) => onChange(freshType(event.target.value))}
    >
      {['string', 'filepath', 'boolean', 'integer', 'number', 'enum', 'array', 'null'].map(
        (kind) => (
          <option key={kind} value={kind}>
            {typeChoiceLabels[kind] ?? typeLabels[kind]}
          </option>
        )
      )}
    </select>
  );
}

function TypeDetails({
  label,
  type,
  change,
  raw,
  disabled = false,
}: {
  label: string;
  type: Payload;
  change: (value: Payload) => void;
  raw: () => void;
  disabled?: boolean;
}) {
  if (!type || typeof type !== 'object') return null;
  if (
    type.kind === 'enum' &&
    Array.isArray(type.values) &&
    type.values.every((value: unknown) => typeof value === 'string')
  )
    return <EnumOptions label={label} type={type} change={change} disabled={disabled} />;
  if (type.kind !== 'array' || !type.items) return null;
  const fields = recordFields(type.items);
  return (
    <div className="node-data-items">
      <label>
        Items
        <select
          aria-label={`${label} item type`}
          value={type.items.kind}
          disabled={disabled}
          onChange={(event) => change({ ...type, items: freshType(event.target.value) })}
        >
          {!['string', 'filepath', 'boolean', 'integer', 'number', 'record', 'null'].includes(
            type.items.kind
          ) && <option value={type.items.kind}>{typeSummary(type.items)}</option>}
          {['string', 'filepath', 'boolean', 'integer', 'number', 'record', 'null'].map((kind) => (
            <option key={kind} value={kind}>
              {typeChoiceLabels[kind] ?? typeLabels[kind]}
            </option>
          ))}
        </select>
      </label>
      {fields && (
        <div className="node-data-item-fields">
          {Object.entries(fields).map(([name, field]) => (
            <DeclaredField
              key={name}
              label={`${label} item`}
              field={{ name, ...field, channel: 'out' }}
              fixed={disabled}
              raw={raw}
              onChange={(next) => {
                const nextFields = { ...fields };
                if (next.name !== name && Object.hasOwn(nextFields, next.name)) return;
                delete nextFields[name];
                nextFields[next.name] = { ...field, type: next.type, required: next.required };
                change({ ...type, items: { ...type.items, fields: nextFields } });
              }}
              remove={() =>
                change({
                  ...type,
                  items: {
                    ...type.items,
                    fields: Object.fromEntries(
                      Object.entries(fields).filter(([key]) => key !== name)
                    ),
                  },
                })
              }
            />
          ))}
          {!disabled && (
            <button
              className="text-button"
              onClick={() => {
                const name = uniqueDataField(Object.keys(fields).map((name) => ({ name })));
                change({
                  ...type,
                  items: {
                    ...type.items,
                    fields: { ...fields, [name]: { type: { kind: 'string' }, required: true } },
                  },
                });
              }}
            >
              <Plus size={13} /> Add item field
            </button>
          )}
        </div>
      )}
    </div>
  );
}

function EnumOptions({
  label,
  type,
  change,
  disabled,
}: {
  label: string;
  type: Payload;
  change: (value: Payload) => void;
  disabled: boolean;
}) {
  const value: string = type.values.join(', ');
  const [draft, setDraft] = useState(value),
    [error, setError] = useState('');
  usePendingText(draft !== value);
  useEffect(() => setDraft(value), [value]);
  function commit() {
    if (draft === value) return;
    const values = draft
      .split(/[\n,]/)
      .map((value) => value.trim())
      .filter(Boolean);
    if (
      !values.length ||
      new Set(values).size !== values.length ||
      values.some((value) => !/^[A-Za-z_][A-Za-z0-9_.-]*$/.test(value))
    ) {
      setError('Use unique option names.');
      return;
    }
    change({ ...type, values });
    setError('');
  }
  return (
    <label className="node-data-options">
      Options
      <input
        aria-label={`${label} options`}
        value={draft}
        disabled={disabled}
        onChange={(event) => setDraft(event.target.value)}
        onBlur={commit}
        onKeyDown={(event) => {
          if (event.key === 'Enter') commit();
          if (event.key === 'Escape') {
            setDraft(value);
            setError('');
          }
        }}
      />
      {error && (
        <span className="error-text" role="alert">
          {error}
        </span>
      )}
    </label>
  );
}
