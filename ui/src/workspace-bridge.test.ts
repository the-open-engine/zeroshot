import test from 'node:test';
import assert from 'node:assert/strict';
import { WorkspaceBridge, type HostCommand, type WorkspaceInit } from './workspace-bridge';
function setup() {
  const sent: Record<string, unknown>[] = [],
    origins: string[] = [];
  let listener!: (event: Pick<MessageEvent, 'source' | 'origin' | 'data'>) => void;
  let disposed = false;
  const parent = {
    postMessage(message: unknown, origin: string) {
      sent.push(message as Record<string, unknown>);
      origins.push(origin);
    },
  };
  const configurations: WorkspaceInit[] = [],
    commands: HostCommand[] = [];
  const bridge = new WorkspaceBridge(
    'https://cloud.example',
    parent,
    (handler) => {
      listener = handler;
      return () => {
        disposed = true;
      };
    },
    (value) => configurations.push(value)
  );
  bridge.connect((value) => commands.push(value));
  const emit = (data: unknown, source: unknown = parent, origin = 'https://cloud.example') =>
    listener({ data, source: source as MessageEventSource, origin });
  const init = {
    version: 1,
    type: 'init',
    requestId: bridge.readyId,
    workspaceId: 'user-org-scope-id',
    authority: { userId: 'user', organizationId: 'org', scope: 'user' },
    apiBase: '/_bff/orgs/org/workspace/user/',
    theme: 'dark',
  };
  return {
    bridge,
    sent,
    origins,
    configurations,
    commands,
    emit,
    init,
    get disposed() {
      return disposed;
    },
  };
}
test('file actions require discovered capability and current document identity', () => {
  const selection = {
    runId: 'run',
    requestId: 'question',
    name: 'draft',
    file: { kind: 'local' as const, root: '/work', path: 'report' },
    action: 'inspect' as const,
  };
  for (const files of [
    undefined,
    { kind: 'future-files/v2', inspect: true },
    { kind: 'openengine.workspace-files/v1', inspect: 'yes' },
  ]) {
    const state = setup();
    state.emit({ ...state.init, files });
    state.bridge.send('state', {}, { documentId: 'run-document', generation: 2 });
    const count = state.sent.length;
    state.bridge.openFile(selection);
    assert.equal(state.sent.length, count);
    state.bridge.dispose();
  }
  const state = setup();
  state.emit({ ...state.init, files: { kind: 'openengine.workspace-files/v1', inspect: true } });
  state.bridge.openFile(selection);
  assert.equal(state.sent.length, 1, 'no selected document yet');
  state.bridge.send('state', {}, { documentId: 'run-document', generation: 2 });
  state.bridge.openFile({ ...selection, action: 'download' });
  state.bridge.openFile(selection);
  const message = state.sent.at(-1)!;
  assert.deepEqual(message, {
    version: 1,
    type: 'file_action',
    workspaceId: state.init.workspaceId,
    documentId: 'run-document',
    generation: 2,
    requestId: message.requestId,
    selection,
  });
  assert.notEqual(message.requestId, selection.requestId);
  assert.equal(state.sent.filter((m) => m.type === 'file_action').length, 1);
  state.bridge.dispose();
});
test('init requires the exact parent, origin and ready identity', () => {
  const state = setup();
  state.emit(state.init, {});
  state.emit(state.init, undefined, 'https://untrusted.example');
  state.emit({ ...state.init, requestId: 'old-ready' });
  assert.equal(state.configurations.length, 0);
  state.emit(state.init);
  assert.equal(state.configurations.length, 1);
  state.emit({ ...state.init, workspaceId: 'new-authority' });
  assert.equal(state.bridge.configuration?.workspaceId, state.init.workspaceId);
  state.bridge.dispose();
  assert.equal(state.disposed, true);
  assert.ok(state.origins.every((value) => value === 'https://cloud.example'));
});
test('foreign service paths and incomplete authority scopes fail init', () => {
  for (const runsPath of ['//foreign.example/runs', 'javascript:alert(1)', '/runs?other']) {
    const state = setup();
    state.emit({ ...state.init, runsPath });
    assert.equal(state.configurations.length, 0);
  }
  for (const apiBase of [
    '//foreign.example/api/',
    '/api/?token=secret',
    '/api/#fragment',
    '/api',
    '//[invalid/',
  ]) {
    const state = setup();
    state.emit({ ...state.init, apiBase });
    assert.equal(state.configurations.length, 0);
  }
  for (const authority of [
    { userId: 'user', scope: 'user' },
    { userId: 'user', organizationId: 'org', scope: 'other' },
  ]) {
    const state = setup();
    state.emit({ ...state.init, authority });
    assert.equal(state.configurations.length, 0);
  }
});
test('commands require workspace/document/request identities and replies retain them', () => {
  const state = setup();
  state.emit(state.init);
  const open = {
    version: 1,
    type: 'open_run',
    requestId: 'open-1',
    workspaceId: state.init.workspaceId,
    documentId: null,
    generation: 0,
    nextDocumentId: 'run-document',
    runId: 'selected-run',
  };
  state.emit({ ...open, workspaceId: 'another-user' });
  state.emit({ ...open, requestId: '' });
  state.emit({ ...open, documentId: undefined });
  state.emit({ ...open, generation: undefined });
  state.emit({ ...open, generation: -1 });
  assert.equal(state.commands.length, 0);
  state.emit(open);
  assert.deepEqual(state.commands, [open]);
  state.bridge.send(
    'state',
    { dirty: true },
    { documentId: 'run-document', generation: 1, requestId: 'open-1' }
  );
  assert.deepEqual(state.sent.at(-1), {
    version: 1,
    type: 'state',
    workspaceId: state.init.workspaceId,
    documentId: 'run-document',
    generation: 1,
    requestId: 'open-1',
    dirty: true,
  });
});
test('save denials keep structured codes and malformed acknowledgements are rejected', () => {
  const state = setup();
  state.emit(state.init);
  const ack = {
    version: 1,
    type: 'save_ack',
    workspaceId: state.init.workspaceId,
    documentId: 'profile-document',
    generation: 1,
    requestId: 'save-3',
  };
  state.emit({ ...ack, saved: { revision: 'next', profile: {} } });
  assert.equal(state.commands.length, 0);
  const denied = {
    ...ack,
    problem: {
      code: 'profile_conflict',
      message: 'Reload this profile.',
      details: { revision: 'new' },
    },
  };
  state.emit(denied);
  assert.deepEqual(state.commands, [denied]);
});

test('environment acknowledgements retain only the generic environment contract', () => {
  const state = setup();
  state.emit({
    ...state.init,
    view: 'environments',
    environmentApi: `${state.init.apiBase}environments`,
  });
  state.emit({
    version: 1,
    type: 'save_ack',
    workspaceId: state.init.workspaceId,
    documentId: 'environment-document',
    generation: 0,
    requestId: 'save-environment',
    environment: {
      id: 'env-1',
      name: 'node-tools',
      revision: 'r2',
      definition: { startup: 'npm ci' },
      hostMetadata: { private: true },
    },
  });
  const command = state.commands[0];
  assert.equal(command?.type, 'save_ack');
  if (!command || command.type !== 'save_ack') assert.fail('missing environment acknowledgement');
  assert.deepEqual(command.environment, {
    id: 'env-1',
    name: 'node-tools',
    revision: 'r2',
    definition: { startup: 'npm ci' },
  });
});

test('disposed bridges ignore incoming commands and cannot send host state', () => {
  const state = setup();
  state.emit(state.init);
  state.bridge.dispose();
  const sent = state.sent.length;
  state.bridge.send('state', {}, { documentId: null, generation: 0 });
  state.emit({
    version: 1,
    type: 'theme',
    workspaceId: state.init.workspaceId,
    documentId: null,
    generation: 0,
    requestId: 'disposed',
    theme: 'dark',
  });
  assert.equal(state.sent.length, sent);
  assert.equal(state.commands.length, 0);
});

test('template open messages cannot also supply a profile or a foreign revision', () => {
  const state = setup();
  state.emit(state.init);
  const command = {
    version: 1,
    type: 'open_profile',
    workspaceId: state.init.workspaceId,
    requestId: 'new-profile',
    documentId: null,
    generation: 0,
    nextDocumentId: 'draft',
    templateId: 'blank',
  };
  state.emit({ ...command, profile: {} });
  state.emit({ ...command, revision: 'foreign' });
  assert.equal(state.commands.length, 0);
  state.emit(command);
  assert.deepEqual(state.commands, [command]);
});

test('hosted environment storage requires an explicit collection inside the authorized service mount', () => {
  for (const environmentApi of [
    undefined,
    '//other.example/environments',
    '/another/environments',
    '/_bff/orgs/org/workspace/user/environments#fragment',
    '/_bff/orgs/org/workspace/user/environments/',
  ]) {
    const state = setup();
    state.emit({ ...state.init, view: 'environments', environmentApi });
    assert.equal(state.configurations.length, 0);
    state.bridge.dispose();
  }
  const state = setup();
  const environmentApi = `${state.init.apiBase}environments?context=repository-1`;
  state.emit({ ...state.init, environmentApi });
  assert.equal(
    state.configurations.length,
    0,
    'Plain profile authoring cannot receive an environment service'
  );
  state.emit({ ...state.init, view: 'environments', environmentApi });
  assert.equal(state.bridge.configuration?.environmentApi, environmentApi);
  state.bridge.dispose();
});
