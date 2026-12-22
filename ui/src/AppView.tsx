import { useEffect, useMemo, useRef } from 'react';
import { ReactFlowProvider } from '@xyflow/react';
import {
  AlertCircle,
  Braces,
  Check,
  ChevronDown,
  Download,
  FilePlus2,
  Loader2,
  Plus,
  Redo2,
  Undo2,
  Upload,
  X,
} from 'lucide-react';
import { McpCatalog } from './McpEditor';
import { McpDraftProvider } from './inspector-drafts';
import { RuntimeEditor } from './RuntimeEditor';
import { AuthoringProvider } from './AuthoringProvider';
import { WorkflowCanvas } from './WorkflowCanvas';
import { parallelSiblingCandidates } from './workflow-authoring';
import { GuardEditor } from './GuardEditor';
import { Field, Inspector } from './Inspector';
import { NumericDraftProvider } from './numeric-drafts';
import {
  addNode,
  blankDocument,
  editableKinds,
  labels,
  replaceBody,
  allNodes,
  assertDocument,
  connectAfter,
  findNode,
  isGroup,
  newDocument,
  pathTo,
  removeNode,
  reorder,
  replaceNode,
  type Document as Profile,
  type GraphNode,
} from './domain';
import { AppHeader } from './AppHeader';
import { StandaloneRuns } from './StandaloneRuns';
import { DefaultsPage } from './DefaultsPage';
import type { AppModel } from './App';
import { actionDescriptions, activityDescription, templateDescription } from './activity-guide';
import { problemPlace, problemText, type GraphProblems } from './graph-problems';
import { nodeTitle } from './workflow-projection';
import { callFields } from './profile-calls';
const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

export function AppView({ model }: { model: AppModel }) {
  const {
    numericDrafts,
    defaultsPage,
    historyPage,
    hosted,
    setSidebar,
    sidebar,
    setConfirm,
    confirm,
    services,
    bootstrap,
    host,
    renderRun,
  } = model;
  const runScope = useMemo(
    () => Array.from(window.crypto.getRandomValues(new Uint32Array(4))).join('-'),
    [bootstrap.workspace.kind, bootstrap.workspace.id]
  );
  const lastRun = useRef(
    window.location.hash.startsWith('#runs/') ? window.location.hash : '#runs'
  );
  useEffect(() => {
    const remember = () => {
      if (window.location.hash === '#runs' || window.location.hash.startsWith('#runs/'))
        lastRun.current = window.location.hash;
    };
    window.addEventListener('hashchange', remember);
    return () => window.removeEventListener('hashchange', remember);
  }, []);
  return (
    <NumericDraftProvider value={numericDrafts}>
      <AuthoringProvider value={services.authoring}>
        <div
          className={`app ${host ? 'embedded-app' : ''}`}
          hidden={defaultsPage || historyPage || hosted.showingRun}
        >
          {!host && (
            <AppHeader
              section="profiles"
              workspace={bootstrap.workspace}
              navigate={(section) => {
                if (section === 'runs') window.location.hash = lastRun.current;
              }}
              sidebar={{
                label: 'Profiles',
                id: 'profiles-sidebar',
                open: sidebar,
                setOpen: setSidebar,
              }}
            />
          )}
          <div className="app-body">
            {!host && <ProfileSidebar model={model} />}
            <McpCatalog.Provider value={bootstrap.mcpServers}>
              <ProfileWorkspace model={model} />
            </McpCatalog.Provider>
          </div>
          <AppDialogs model={model} />
          {confirm && (
            <Modal title={confirm.title} close={() => setConfirm(null)}>
              <p>{confirm.body}</p>
              <div className="modal-actions">
                <button autoFocus className="button" onClick={() => setConfirm(null)}>
                  Keep editing
                </button>
                <button
                  className="button primary"
                  onClick={() => {
                    confirm.action();
                    setConfirm(null);
                  }}
                >
                  Discard{confirm.title.startsWith('Remove') ? ' and remove' : ''}
                </button>
              </div>
            </Modal>
          )}
        </div>
        {host && hosted.showingRun && (
          <div className="app embedded-app">{renderRun?.(hosted.runId)}</div>
        )}
        {!host && historyPage && (
          <StandaloneRuns services={services} bootstrap={bootstrap} viewScope={runScope} />
        )}
        {defaultsPage && (
          <DefaultsPage
            back={() => {
              window.location.hash = '';
            }}
          />
        )}
      </AuthoringProvider>
    </NumericDraftProvider>
  );
}

function AppDialogs({ model }: { model: AppModel }) {
  const {
    modal,
    workflowAction,
    copy,
    jsonTarget,
    closeModal,
    bootstrap,
    modalError,
    setModal,
    adopt,
    runtimeView,
    switchRuntimeView,
    name,
    setName,
    template,
    setTemplate,
    busy,
    save,
  } = model;
  return (
    <>
      {modal && (
        <Modal
          title={
            modal === 'workflow-action'
              ? workflowAction?.kind === 'parallel'
                ? 'Run in parallel'
                : workflowAction?.kind === 'review'
                  ? 'Repeat until approved'
                  : workflowAction?.kind === 'repeat'
                    ? 'Repeat activity'
                    : workflowAction?.kind === 'outcome'
                      ? 'Add outcome'
                      : workflowAction?.kind === 'next'
                        ? 'Add next activity'
                        : 'Add activity'
              : modal === 'outcome'
                ? 'Outcome condition'
                : modal === 'runtime'
                  ? 'Runtime'
                  : modal === 'otherwise'
                    ? 'Add otherwise branch'
                    : modal === 'body'
                      ? 'Replace body'
                      : modal === 'new'
                        ? 'New profile'
                        : modal === 'save'
                          ? copy
                            ? 'Save a copy'
                            : 'Save profile'
                          : modal === 'import'
                            ? 'Import profile'
                            : `${jsonTarget === 'graph' ? 'Graph' : jsonTarget} JSON`
          }
          close={closeModal}
          headingExtra={
            modal === 'runtime' && (
              <div className="view-toggle" role="group" aria-label="Runtime editor view">
                {(['form', 'json'] as const).map((view) => (
                  <button
                    key={view}
                    type="button"
                    aria-pressed={runtimeView === view}
                    onClick={() => switchRuntimeView(view)}
                  >
                    {view === 'form' ? 'Form' : 'JSON'}
                  </button>
                ))}
              </div>
            )
          }
          wide={
            modal === 'json' ||
            modal === 'import' ||
            (modal === 'runtime' && runtimeView === 'json')
          }
        >
          <WorkflowActionContent model={model} />
          <OutcomeContent model={model} />
          <RuntimeContent model={model} />
          <BodyContent model={model} />
          {modal === 'new' && (
            <form
              onSubmit={(e) => {
                e.preventDefault();
                const chosen =
                  template === 'blank'
                    ? bootstrap?.templates[0]
                    : bootstrap?.templates.find((t) => (t.id ?? t.name) === template);
                if (chosen) {
                  adopt({
                    ...(template === 'blank' ? blankDocument(chosen) : newDocument(chosen)),
                    name,
                  });
                  setModal(null);
                }
              }}
            >
              <Field label="Name">
                <input
                  autoFocus
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                  placeholder="e.g. code-review"
                  maxLength={64}
                />
              </Field>
              <Field label="Start from">
                <select value={template} onChange={(e) => setTemplate(e.target.value)}>
                  <option value="blank">Blank graph</option>
                  {bootstrap?.templates.map((t) => (
                    <option key={t.id ?? t.name} value={t.id ?? t.name}>
                      {t.label ??
                        t.name.replaceAll('-', ' ').replace(/^\w/, (c) => c.toUpperCase())}
                    </option>
                  ))}
                </select>
                <small aria-live="polite">
                  {templateDescription(
                    template === 'blank'
                      ? undefined
                      : bootstrap?.templates.find((t) => (t.id ?? t.name) === template)
                  )}
                </small>
              </Field>
              <div className="modal-actions">
                <button type="button" className="button" onClick={closeModal}>
                  Cancel
                </button>
                <button className="button primary" type="submit">
                  Create profile
                </button>
              </div>
            </form>
          )}
          {modal === 'save' && (
            <form
              onSubmit={(e) => {
                e.preventDefault();
                void save(name, copy);
              }}
            >
              <Field label="Profile name">
                <input
                  autoFocus
                  value={name}
                  disabled={busy}
                  onChange={(e) => setName(e.target.value)}
                  placeholder="e.g. code-review"
                />
                <small>Letters, numbers, dashes, dots and underscores. Up to 64 characters.</small>
              </Field>
              {modalError && (
                <p className="modal-error" role="alert">
                  {modalError}
                </p>
              )}
              <div className="modal-actions">
                <button type="button" className="button" disabled={busy} onClick={closeModal}>
                  Cancel
                </button>
                <button className="button primary" type="submit" disabled={busy}>
                  {busy ? 'Saving…' : 'Save profile'}
                </button>
              </div>
            </form>
          )}
          <JsonContent model={model} />
        </Modal>
      )}
    </>
  );
}

function SavedProfileOptions({ names }: { names: readonly string[] }) {
  return (
    names.length > 0 && (
      <optgroup label="Saved profiles">
        {names.map((name) => (
          <option key={name} value={`profile:${name}`}>
            {name}
          </option>
        ))}
      </optgroup>
    )
  );
}

function WorkflowActionContent({ model }: { model: AppModel }) {
  const {
    modal,
    workflowAction,
    bodyKind,
    setBodyKind,
    bootstrap,
    doc,
    parallelActivities,
    setParallelActivities,
    setModalError,
    modalError,
    applyWorkflowAction,
    setWorkflowAction,
    busy,
    closeModal,
  } = model;
  return (
    <>
      {modal === 'workflow-action' && workflowAction && (
        <form
          onSubmit={(event) => {
            event.preventDefault();
            applyWorkflowAction();
          }}
        >
          {['repeat', 'review'].includes(workflowAction.kind) &&
            doc &&
            findNode(doc.graph.root, workflowAction.owner)?.kind === 'step' && (
              <Field label="Repeat">
                <select
                  value={workflowAction.kind}
                  onChange={(event) =>
                    setWorkflowAction({
                      ...workflowAction,
                      kind: event.target.value as 'repeat' | 'review',
                    })
                  }
                >
                  <option value="repeat">A set number of times, or until an outcome</option>
                  <option value="review">Until a reviewer approves</option>
                </select>
              </Field>
            )}
          {['parallel', 'repeat', 'review'].includes(workflowAction.kind) && (
            <p className="body-description">
              {actionDescriptions[workflowAction.kind as 'parallel' | 'repeat' | 'review']}
            </p>
          )}
          {!['parallel', 'repeat', 'review'].includes(workflowAction.kind) && (
            <Field label="Activity type">
              <select value={bodyKind} onChange={(event) => setBodyKind(event.target.value)}>
                {editableKinds
                  .filter((kind) => kind !== 'seq')
                  .map((kind) => (
                    <option key={kind} value={kind}>
                      {kind === 'choice'
                        ? 'Decision'
                        : kind === 'step'
                          ? 'Agent'
                          : kind === 'succeed'
                            ? 'Finish early'
                            : kind === 'fail'
                              ? 'Stop outcome'
                              : kind === 'loop'
                                ? 'Repeat a set number of times'
                                : kind === 'map'
                                  ? 'For each item'
                                  : labels[kind]}
                    </option>
                  ))}
                <SavedProfileOptions names={model.profileNames} />
                {bootstrap?.workers
                  ?.filter((w) =>
                    ['git_delivery', 'comment_delivery', 'request'].includes(w.runtimeKind)
                  )
                  .map((w) => (
                    <option key={w.id} value={`worker:${w.id}`}>
                      {w.label}
                    </option>
                  ))}
              </select>
              <small aria-live="polite">
                {activityDescription(bodyKind, bootstrap?.workers) ??
                  actionDescriptions[workflowAction.kind === 'next' ? 'next' : 'add']}
              </small>
            </Field>
          )}
          {workflowAction.kind === 'parallel' &&
            doc &&
            (() => {
              const candidates = parallelSiblingCandidates(doc, workflowAction.owner);
              if (candidates.length < 2) return null;
              const owner = candidates.findIndex((node) => node.name === workflowAction.owner);
              return (
                <fieldset className="control-labels">
                  <legend>Activities</legend>
                  {candidates.map((node, index) => (
                    <label key={node.name}>
                      <input
                        type="checkbox"
                        aria-label={`Run ${node.name} in parallel`}
                        checked={index === owner || parallelActivities.includes(node.name)}
                        disabled={index === owner}
                        onChange={(event) => {
                          const checked = event.target.checked;
                          setParallelActivities((current) =>
                            candidates
                              .filter(
                                (candidate, at) =>
                                  at !== owner &&
                                  (checked
                                    ? current.includes(candidate.name) ||
                                      (at >= Math.min(owner, index) && at <= Math.max(owner, index))
                                    : current.includes(candidate.name) &&
                                      (index < owner ? at > index : at < index))
                              )
                              .map((candidate) => candidate.name)
                          );
                          setModalError('');
                        }}
                      />
                      {node.name}
                    </label>
                  ))}
                </fieldset>
              );
            })()}
          {modalError && (
            <p className="modal-error" role="alert">
              {modalError}
            </p>
          )}
          <div className="modal-actions">
            <button type="button" className="button" onClick={closeModal}>
              Cancel
            </button>
            <button className="button primary" type="submit" disabled={busy}>
              {workflowAction.kind === 'review'
                ? 'Add reviewer and repeat'
                : workflowAction.kind === 'repeat'
                  ? 'Create loop'
                  : workflowAction.kind === 'parallel'
                    ? 'Create parallel group'
                    : 'Add activity'}
            </button>
          </div>
        </form>
      )}
    </>
  );
}

function OutcomeContent({ model }: { model: AppModel }) {
  const { modal, doc, outcome, apply, setModal, reveal } = model;
  return (
    <>
      {modal === 'outcome' &&
        doc &&
        outcome?.owner &&
        (() => {
          const choice = findNode(doc.graph.root, outcome.owner!);
          if (choice?.kind !== 'choice') return <p>This path no longer belongs to a decision.</p>;
          const branch =
            outcome.branchIndex !== undefined ? choice.branches[outcome.branchIndex] : undefined;
          return (
            <>
              {branch && (
                <GuardEditor
                  key={`${choice.name}-${outcome.branchIndex}`}
                  document={doc}
                  node={choice}
                  value={branch.when}
                  onChange={(when) =>
                    apply(
                      replaceNode(doc, choice.name, {
                        ...choice,
                        branches: choice.branches.map((b: any, i: number) =>
                          i === outcome.branchIndex ? { ...b, when } : b
                        ),
                      }),
                      `outcome.${choice.name}.${outcome.branchIndex}`
                    )
                  }
                />
              )}
              <div className="modal-actions">
                <button
                  className="button"
                  onClick={() => {
                    setModal(null);
                    reveal(choice.name);
                  }}
                >
                  Show decision
                </button>
                <button className="button primary" onClick={() => setModal(null)}>
                  Done
                </button>
              </div>
            </>
          );
        })()}
    </>
  );
}

function BodyContent({ model }: { model: AppModel }) {
  const {
    modal,
    doc,
    bodyParent,
    bodyKind,
    setBodyKind,
    apply,
    reveal,
    setModal,
    setModalError,
    modalError,
    closeModal,
  } = model;
  return (
    <>
      {(modal === 'body' || modal === 'otherwise') && (
        <form
          onSubmit={(e) => {
            e.preventDefault();
            if (!doc) return;
            try {
              if (modal === 'otherwise') {
                const next = addNode(doc, bodyParent, bodyKind, undefined, true);
                apply(next.document);
                reveal(next.name);
              } else {
                const next = replaceBody(doc, bodyParent, bodyKind);
                assertDocument(next);
                apply(next);
                const body = findNode(next.graph.root, bodyParent)!.body;
                reveal(body.name);
              }
              setModal(null);
            } catch (e) {
              setModalError(message(e));
            }
          }}
        >
          {modal === 'body' && (
            <p className="body-description">
              Replace the current body of <strong>{bodyParent}</strong>. Its nodes and runtime
              settings will be removed. References elsewhere may need updating.
            </p>
          )}
          <Field label={modal === 'body' ? 'New body' : 'Node type'}>
            <select value={bodyKind} onChange={(e) => setBodyKind(e.target.value)}>
              {editableKinds.map((kind) => (
                <option key={kind} value={kind}>
                  {labels[kind]}
                </option>
              ))}
              <SavedProfileOptions names={model.profileNames} />
            </select>
          </Field>
          {modalError && (
            <p className="modal-error" role="alert">
              {modalError}
            </p>
          )}
          <div className="modal-actions">
            <button type="button" className="button" onClick={closeModal}>
              Cancel
            </button>
            <button type="submit" className="button primary">
              {modal === 'body' ? 'Replace body' : 'Add otherwise branch'}
            </button>
          </div>
        </form>
      )}
    </>
  );
}

function RuntimeContent({ model }: { model: AppModel }) {
  const {
    modal,
    doc,
    bootstrap,
    validation,
    runtimeView,
    runtimeDraft,
    runtimeNumericDrafts,
    setRuntimeDraft,
    json,
    setJson,
    modalError,
    closeModal,
    applyRuntime,
    savedModels,
  } = model;
  if (modal !== 'runtime' || !doc || !runtimeDraft) return null;
  return (
    <NumericDraftProvider value={runtimeNumericDrafts}>
      {runtimeView === 'form' ? (
        <RuntimeEditor
          document={{ ...doc, runtime: runtimeDraft }}
          schema={bootstrap?.runtimeSchema}
          harnesses={bootstrap?.harnesses}
          machines={bootstrap?.machines}
          runSizes={bootstrap?.runSizes}
          recentModels={savedModels}
          invalidField={validation.state === 'invalid' ? validation.field : undefined}
          validated={doc.runtime}
          edit={(next) => setRuntimeDraft(next.runtime)}
        />
      ) : (
        <textarea
          spellCheck={false}
          className="json-editor"
          aria-label="JSON source"
          value={json}
          onChange={(e) => setJson(e.target.value)}
        />
      )}
      {modalError && (
        <p className="modal-error" role="alert">
          {modalError}
        </p>
      )}
      <div className="modal-actions">
        <button type="button" className="button" onClick={closeModal}>
          Cancel
        </button>
        <button type="button" className="button primary" onClick={applyRuntime}>
          Apply changes
        </button>
      </div>
    </NumericDraftProvider>
  );
}

function JsonContent({ model }: { model: AppModel }) {
  const { modal, setJson, setModalError, json, modalError, closeModal, importJson, applyJson } =
    model;
  return (
    <>
      {(modal === 'json' || modal === 'import') && (
        <>
          {modal === 'import' && (
            <label className="file-input">
              <Upload size={16} /> Choose JSON file
              <input
                type="file"
                accept=".json,application/json"
                onChange={async (e) => {
                  const file = e.target.files?.[0];
                  if (!file) return;
                  if (file.size > 2 * 1024 * 1024) {
                    setModalError('Choose a profile smaller than 2 MiB.');
                    return;
                  }
                  setJson(await file.text());
                  setModalError('');
                }}
              />
            </label>
          )}
          <textarea
            autoFocus
            spellCheck={false}
            className="json-editor"
            aria-label={modal === 'import' ? 'Profile JSON' : 'JSON source'}
            value={json}
            onChange={(e) => setJson(e.target.value)}
            placeholder={'{\n  "name": "my-profile",\n  "graph": { ... },\n  "runtime": { ... }\n}'}
          />
          {modalError && (
            <p className="modal-error" role="alert">
              {modalError}
            </p>
          )}
          <div className="modal-actions">
            <button className="button" onClick={closeModal}>
              Cancel
            </button>
            <button
              className="button primary"
              onClick={modal === 'import' ? importJson : applyJson}
            >
              {modal === 'import' ? 'Import profile' : 'Apply changes'}
            </button>
          </div>
        </>
      )}
    </>
  );
}

/** Every problem the graph check found, each at the step it is about. A click opens that step. */
function ProblemList({
  found,
  document,
  open,
}: {
  found: GraphProblems;
  document: Profile;
  open: (name: string) => void;
}) {
  return (
    <ul className="problem-list">
      {found.problems.map((problem, index) => {
        const place = problemPlace(document, problem);
        const said = [...problem.trail, problem.part].filter(Boolean).join(' / ');
        return (
          <li key={index} title={said ? `${said}: ${problem.message}` : problem.message}>
            {place ? (
              <button className="text-button" onClick={() => open(place.name)}>
                {place.title}
              </button>
            ) : (
              problem.node && <strong>{nodeTitle(problem.node)}</strong>
            )}
            {!!place?.inside.length && <small>in {place.inside.join(' › ')}</small>}
            <span>{problemText(problem)}</span>
          </li>
        );
      })}
      {found.more > 0 && (
        <li>
          <small>
            {found.more} more {found.more === 1 ? 'problem' : 'problems'}. They show up here once
            {found.problems.length === 1 ? ' this one is' : ' these are'} fixed.
          </small>
        </li>
      )}
    </ul>
  );
}

function ValidationDetail({
  validation,
  document,
  open,
  openRuntime,
  dismiss,
}: {
  validation: { message?: string; field?: string; problems?: GraphProblems };
  document: Profile;
  open: (name: string) => void;
  openRuntime: () => void;
  dismiss: () => void;
}) {
  return (
    <div className="validation-detail" role="alert">
      {validation.problems ? (
        <ProblemList found={validation.problems} document={document} open={open} />
      ) : (
        <span>{validation.message}</span>
      )}
      {validation.field?.startsWith('runtime') && (
        <button className="text-button" onClick={openRuntime}>
          Open runtime settings
        </button>
      )}
      <button className="icon-button" aria-label="Dismiss validation details" onClick={dismiss}>
        <X size={16} />
      </button>
    </div>
  );
}

/** The editor's own header: the profile's name, whether it has unsaved changes, and saving. */
function WorkspaceHeader({
  model,
  historyControls,
}: {
  model: AppModel;
  historyControls: React.ReactNode;
}) {
  const { doc, dirty, pendingEdits, busy, base, saveDialog } = model;
  return (
    <div className="workspace-header">
      <div className="profile-title">
        <h1>{doc?.name || 'Untitled profile'}</h1>
        {(dirty || pendingEdits) && (
          <span className="unsaved" title="Unsaved changes">
            Unsaved
          </span>
        )}
      </div>
      <div className="header-actions">
        {historyControls}
        <button className="button save-copy" disabled={busy} onClick={() => saveDialog(true)}>
          Save as
        </button>
        <button
          className="button primary"
          disabled={busy || (!dirty && !pendingEdits && !!base)}
          onClick={() => saveDialog()}
        >
          {busy ? <Loader2 className="spin" size={16} /> : <Check size={16} />}{' '}
          {busy ? 'Saving' : 'Save profile'}
        </button>
      </div>
    </div>
  );
}

/** Whether the profile checks out, the latest notice, and how many steps it has. */
function StatusBar({ model }: { model: AppModel }) {
  const { validation, issues, setIssues, notice, doc } = model;
  return (
    <footer className="status-bar">
      <button
        className={`validation ${validation.state}`}
        onClick={() => setIssues(!issues)}
        aria-expanded={issues}
      >
        {validation.state === 'checking' ? (
          <Loader2 size={14} className="spin" />
        ) : validation.state === 'valid' ? (
          <Check size={14} />
        ) : (
          <AlertCircle size={14} />
        )}
        <span>
          {validation.state === 'checking'
            ? 'Checking profile'
            : validation.state === 'valid'
              ? 'Profile valid'
              : 'Needs attention'}
        </span>
        {validation.state === 'invalid' && <ChevronDown size={13} />}
      </button>
      <span className="status-message" role="status">
        {notice}
      </span>
      {doc && <span className="status-count">{activityCount(doc.graph.root)}</span>}
    </footer>
  );
}

function WorkspaceLoading({ loading, host }: { loading: boolean; host: boolean }) {
  return (
    <div className="loading-state">
      {loading ? (
        <>
          <Loader2 className="spin" /> Loading profiles
        </>
      ) : host ? (
        <span>Select or create a profile to start.</span>
      ) : (
        <>
          <AlertCircle /> Could not open profiles.
          <button className="button" onClick={() => window.location.reload()}>
            Retry
          </button>
        </>
      )}
    </div>
  );
}

function ProfileWorkspace({ model }: { model: AppModel }) {
  const {
    loading,
    doc,
    past,
    busy,
    undo,
    future,
    redo,
    exportDocument,
    host,
    inspector,
    selected,
    positions,
    setPositions,
    bootstrap,
    hosted,
    reveal,
    workflowFocus,
    beginWorkflowAction,
    setOutcome,
    setModal,
    attempt,
    apply,
    openJson,
    openRuntime,
    savedModels,
    setInspector,
    documentGeneration,
    inspectorReset,
    node,
    parent,
    editNode,
    setConfirm,
    setSelected,
    bodyDialog,
    wrap,
    setBodyParent,
    setBodyKind,
    setModalError,
    validation,
    setIssues,
    issues,
    error,
    setError,
    calls,
    savedCalls,
    openedCalls,
    openCall,
    closeCall,
    supplyCall,
  } = model;
  // A step shown from inside a saved profile is inspected in that profile, where it lives.
  const inner = calls?.inside.get(selected);
  const innerPath = inner ? pathTo(inner.document.graph.root, inner.name) : [];
  const frozen = () => undefined;
  const historyControls = (
    <>
      <div className="history-actions">
        <button
          className="icon-button"
          aria-label="Undo"
          title="Undo"
          disabled={!past.length || busy}
          onClick={undo}
        >
          <Undo2 size={17} />
        </button>
        <button
          className="icon-button"
          aria-label="Redo"
          title="Redo"
          disabled={!future.length || busy}
          onClick={redo}
        >
          <Redo2 size={17} />
        </button>
      </div>
      <button
        className="icon-button"
        aria-label="Export JSON"
        title="Export JSON"
        onClick={exportDocument}
      >
        <Download size={18} />
      </button>
    </>
  );
  return (
    <main className="workspace" inert={loading} aria-busy={loading}>
      {doc ? (
        <>
          {/* A host page already shows the profile's name, its unsaved state and saving, so the
              editor's own header goes and its history controls join the canvas toolbar. */}
          {!host && <WorkspaceHeader model={model} historyControls={historyControls} />}
          <div className={`editor-body ${inspector ? '' : 'inspector-closed'}`}>
            <ReactFlowProvider>
              <WorkflowCanvas
                document={calls?.document ?? doc}
                locked={calls?.inside}
                callFields={(call) =>
                  callFields(calls?.document ?? doc, call, savedCalls[call.profile])
                }
                openCall={openCall}
                closeCall={closeCall}
                toolbarStart={host ? historyControls : undefined}
                selected={selected}
                positions={positions}
                setPositions={setPositions}
                workers={bootstrap?.workers ?? []}
                select={reveal}
                focus={workflowFocus}
                action={beginWorkflowAction}
                editOutcome={(edge) => {
                  setOutcome(edge);
                  setModal('outcome');
                }}
                reorder={(source, target) =>
                  attempt(() => {
                    const sourceParent = pathTo(doc.graph.root, source).at(-2);
                    const targetParent = pathTo(doc.graph.root, target).at(-2);
                    if (sourceParent?.kind !== 'seq' || sourceParent.name !== targetParent?.name)
                      throw new Error(
                        'These activities have different execution scopes. Use Add next, Run in parallel, or Repeat to preserve their flow.'
                      );
                    apply(connectAfter(doc, sourceParent.name, source, target));
                  })
                }
                runtime={() => openRuntime()}
                json={() => openJson('graph')}
                info={() => {
                  if (host) hosted.navigate('defaults');
                  else window.location.hash = 'defaults';
                }}
                inspectorHidden={!inspector}
                showInspector={() => setInspector(true)}
                deselect={() => setSelected(doc.graph.root.name)}
              />
            </ReactFlowProvider>
            <McpDraftProvider key={documentGeneration.current} document={doc} node={selected}>
              {inspector && (
                <Inspector
                  key={`${documentGeneration.current}:${inspectorReset}`}
                  document={inner ? inner.document : doc}
                  node={inner ? innerPath.at(-1) : node}
                  parent={inner ? innerPath.at(-2) : parent}
                  edit={inner ? frozen : apply}
                  updateNode={inner ? frozen : editNode}
                  locked={inner && { profile: inner.profile }}
                  call={
                    // Nothing is said about a saved profile while it is still being read.
                    node?.kind === 'profile' && Object.hasOwn(savedCalls, node.profile)
                      ? {
                          fields: callFields(doc, node, savedCalls[node.profile]),
                          opened: openedCalls.has(node.name),
                          toggle: () =>
                            openedCalls.has(node.name) ? closeCall(node.name) : openCall(node.name),
                          supply: () => supplyCall(node.name),
                        }
                      : undefined
                  }
                  openJson={openJson}
                  openRuntime={() => openRuntime()}
                  recentModels={savedModels}
                  move={(offset) =>
                    attempt(() => {
                      if (parent && node) apply(reorder(doc, parent.name, node.name, offset));
                    })
                  }
                  remove={() =>
                    setConfirm({
                      title: `Remove ${node?.name}?`,
                      body: isGroup(node!)
                        ? 'This removes the group and all its nodes. References elsewhere may need updating.'
                        : 'References to this node may need updating.',
                      action: () =>
                        attempt(() => {
                          if (node && parent) {
                            apply(removeNode(doc, parent.name, node.name));
                            setSelected(parent.name);
                          }
                        }),
                    })
                  }
                  close={() => setInspector(false)}
                  schema={bootstrap?.runtimeSchema}
                  workers={bootstrap?.workers ?? []}
                  profileNames={model.profileNames}
                  replaceBody={bodyDialog}
                  wrapBody={wrap}
                  selectNode={
                    inner ? (name) => reveal(selected.slice(0, -inner.name.length) + name) : reveal
                  }
                  addOtherwise={(name) => {
                    setBodyParent(name);
                    setBodyKind('step');
                    setModalError('');
                    setModal('otherwise');
                  }}
                />
              )}
            </McpDraftProvider>
          </div>
          <StatusBar model={model} />
          {issues && validation.message && (
            <ValidationDetail
              validation={validation}
              document={doc}
              open={reveal}
              openRuntime={() => openRuntime()}
              dismiss={() => setIssues(false)}
            />
          )}
        </>
      ) : (
        <WorkspaceLoading loading={loading} host={!!host} />
      )}
      {error && !(issues && error === validation.message) && (
        <div className="error-banner" role="alert">
          <span>{error}</span>
          <button className="icon-button" aria-label="Dismiss error" onClick={() => setError('')}>
            <X size={16} />
          </button>
        </div>
      )}
    </main>
  );
}

function ProfileSidebar({ model }: { model: AppModel }) {
  const {
    sidebar,
    busy,
    loading,
    guard,
    setName,
    setModalError,
    setModal,
    profiles,
    profileProblems,
    doc,
    base,
    load,
    setJson,
  } = model;
  return (
    <nav
      id="profiles-sidebar"
      className={`page-sidebar profile-sidebar ${sidebar ? 'visible' : ''}`}
      aria-label="Profiles"
    >
      <div className="sidebar-heading">
        <span className="sidebar-title">Profiles</span>
        <button
          className="icon-button"
          title="New profile"
          aria-label="New profile"
          disabled={busy || loading}
          onClick={() =>
            guard(() => {
              setName('');
              setModalError('');
              setModal('new');
            })
          }
        >
          <Plus size={17} />
        </button>
      </div>
      <div className="profile-list">
        {profiles.map((p) => (
          <button
            key={p.id}
            disabled={busy || loading}
            className={`profile-item ${doc?.name === p.name && !!base ? 'active' : ''}`}
            onClick={() => guard(() => void load(p.name))}
          >
            <Braces size={16} />
            <span>{p.name}</span>
            {p.isDefault && (
              <span className="default-mark" title="Default profile">
                •
              </span>
            )}
          </button>
        ))}
        {profileProblems.map((problem) => (
          <div key={problem.name} className="no-profiles" role="status">
            {problem.message}
            {problem.isDefault && ' (default profile)'}
          </div>
        ))}
        {!profiles.length && !profileProblems.length && !loading && (
          <div className="no-profiles">No saved profiles</div>
        )}
        {doc && !base && (
          <div className="draft-item">
            <FilePlus2 size={16} />
            <span>{doc.name || 'Untitled profile'}</span>
            <span className="draft-dot" title="Unsaved" />
          </div>
        )}
      </div>
      <button
        className="text-button import-button"
        disabled={busy || loading}
        onClick={() =>
          guard(() => {
            setJson('');
            setModalError('');
            setModal('import');
          })
        }
      >
        <Upload size={16} /> Import JSON
      </button>
    </nav>
  );
}

function Modal({
  title,
  close,
  children,
  headingExtra,
  wide = false,
}: {
  title: string;
  close: () => void;
  children: React.ReactNode;
  headingExtra?: React.ReactNode;
  wide?: boolean;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const dialog = ref.current;
    const opener = document.activeElement as HTMLElement | null;
    dialog?.showModal();
    (
      (dialog?.querySelector('input, textarea, select') as HTMLElement | null) ??
      (dialog?.querySelector('.modal-actions button') as HTMLElement | null)
    )?.focus();
    return () => {
      dialog?.close();
      queueMicrotask(() => {
        if (opener?.isConnected) opener.focus();
      });
    };
  }, []);
  return (
    <dialog
      ref={ref}
      className={`modal ${wide ? 'wide' : ''}`}
      aria-label={title}
      onCancel={(e) => {
        e.preventDefault();
        close();
      }}
    >
      <div className="modal-heading">
        <h2>{title}</h2>
        {headingExtra}
        <button className="icon-button" aria-label="Close dialog" onClick={close}>
          <X size={18} />
        </button>
      </div>
      {children}
    </dialog>
  );
}

function activityCount(root: GraphNode) {
  const count = allNodes(root).filter((node) => ['step', 'verifier'].includes(node.kind)).length;
  return `${count} ${count === 1 ? 'activity' : 'activities'}`;
}
