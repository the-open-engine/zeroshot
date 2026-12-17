// Native-event peers only: no provider requests or actual tool execution.
const path = require('node:path');
const harness = path.basename(__filename, '.cjs').replace('tool-', '');
const credential = harness === 'pi' ? 8675309123 : 'fixture-key';
const emit = (value) => process.stdout.write(JSON.stringify(value) + '\n');
const response = JSON.stringify({ response: null });
if (process.argv.includes('--version')) {
  console.log(
    {
      codex: 'codex-cli 0.178.0',
      claude: '2.1.310 (Claude Code)',
      pi: '1.4.0',
      copilot: '1.0.70',
      antigravity: '1.5.20',
    }[harness]
  );
} else if (harness === 'copilot') {
  let pending = Buffer.alloc(0);
  let session;
  const send = (message) => {
    const body = JSON.stringify({ jsonrpc: '2.0', ...message });
    process.stdout.write(`Content-Length: ${Buffer.byteLength(body)}\r\n\r\n${body}`);
  };
  const event = (type, data) =>
    send({
      method: 'session.event',
      params: {
        sessionId: session,
        event: { type, data },
      },
    });
  process.stdin.on('data', (chunk) => {
    pending = Buffer.concat([pending, chunk]);
    for (;;) {
      const end = pending.indexOf('\r\n\r\n');
      if (end < 0) break;
      const length = Number(/Content-Length: (\d+)/i.exec(pending.subarray(0, end).toString())[1]);
      if (pending.length < end + 4 + length) break;
      const message = JSON.parse(pending.subarray(end + 4, end + 4 + length));
      pending = pending.subarray(end + 4 + length);
      let result = {};
      if (message.method === 'connect') result = { protocolVersion: 3 };
      if (message.method === 'session.create' || message.method === 'session.resume') {
        session = message.params.sessionId;
        result = { sessionId: session };
      }
      if (message.method === 'session.send') {
        event('assistant.message', { content: 'commentary-before' });
        for (const failed of [false, true]) {
          const id = failed ? 'native-fail' : 'native-ok';
          const call = { toolCallId: id, toolName: 'fixture-shell', arguments: input(id) };
          event('tool.execution_start', call);
          event('tool.execution_start', call);
          event('tool.execution_partial_result', {
            toolCallId: id,
            partialOutput: 'ignored-cumulative',
          });
          const complete = {
            toolCallId: id,
            success: !failed,
            result: { content: output(id) },
            ...(failed ? { error: { message: 'native-tool-error' } } : {}),
          };
          event('tool.execution_complete', complete);
          event('tool.execution_complete', complete);
        }
        event('assistant.message', { content: response });
        result = { messageId: 'final' };
      }
      if (message.method === 'session.detach') result = { success: true };
      send({ id: message.id, result });
    }
  });
} else {
  let native;
  let started = false;
  const run = () => {
    if (started) return;
    started = true;
    if (harness === 'claude') {
      emit({ type: 'system', subtype: 'init', session_id: 'fixture-session' });
      emit({
        type: 'stream_event',
        event: {
          type: 'content_block_delta',
          index: 0,
          delta: { type: 'text_delta', text: 'commentary-before' },
        },
      });
    }
    const step = (update) => emit({ event: 'step_update', step_update: update });
    if (harness === 'antigravity') {
      emit({ event: 'init', conversation_id: 'fixture-session', init: {} });
      step({ step_type: 'agent_response', state: 'DONE', text_delta: 'commentary-before' });
    }
    for (const failed of [false, true]) {
      const id = failed ? 'native-fail' : 'native-ok';
      if (harness === 'claude') {
        emit({
          type: 'stream_event',
          event: {
            type: 'content_block_start',
            index: 1,
            content_block: { type: 'tool_use', id, name: 'fixture-shell', input: {} },
          },
        });
        emit({
          type: 'stream_event',
          event: {
            type: 'content_block_delta',
            index: 1,
            delta: { type: 'input_json_delta', partial_json: JSON.stringify(input(id)) },
          },
        });
        const call = {
          type: 'assistant',
          message: {
            content: [
              { type: 'text', text: 'commentary-before' },
              { type: 'tool_use', id, name: 'fixture-shell', input: input(id) },
            ],
          },
        };
        emit(call);
        emit(call);
        const result = {
          type: 'user',
          message: {
            content: [
              { type: 'tool_result', tool_use_id: id, content: output(id), is_error: failed },
            ],
          },
        };
        emit(result);
        emit(result);
      } else if (harness === 'antigravity') {
        const tool = { step_index: failed ? 4 : 2, step_type: 'tool', tool_name: 'fixture-shell' };
        const call = { ...tool, state: 'ACTIVE', tool_info: { parameters: input(id) } };
        step(call);
        step(call);
        const settled = failed
          ? { state: 'ERROR', tool_info: { error: { type: 'TOOL_ERROR', message: output(id) } } }
          : { state: 'DONE', tool_info: { output: output(id) } };
        step({ ...tool, ...settled });
        step({ ...tool, ...settled });
      } else if (harness === 'pi') {
        emit({ type: 'message_start', message: { role: 'assistant' } });
        emit({ type: 'message_end', message: { role: 'assistant', stopReason: 'toolUse' } });
        const call = {
          type: 'tool_execution_start',
          toolCallId: 'reused-native-id',
          toolName: 'fixture-shell',
          args: input(id),
        };
        emit(call);
        emit(call);
        emit({
          type: 'tool_execution_update',
          toolCallId: 'reused-native-id',
          partialResult: 'ignored-cumulative',
        });
        const result = {
          type: 'tool_execution_end',
          toolCallId: 'reused-native-id',
          toolName: 'fixture-shell',
          result: { content: [{ type: 'text', text: output(id) }], details: { credential } },
          isError: failed,
        };
        emit(result);
        emit(result);
      } else {
        const item = {
          id,
          type: 'commandExecution',
          command: input(id).command,
          status: 'in_progress',
        };
        native('item/started', { item });
        native('item/started', { item });
        native('item/updated', { item: { ...item, aggregatedOutput: 'ignored-cumulative' } });
        const complete = {
          method: 'item/completed',
          item: {
            ...item,
            aggregatedOutput: output(id),
            status: failed ? 'failed' : 'completed',
            exitCode: failed ? 1 : 0,
          },
        };
        native(complete.method, { item: complete.item });
        native(complete.method, { item: complete.item });
        const collab = {
          id: `collab-${id}`,
          type: 'collabAgentToolCall',
          tool: failed ? 'wait' : 'spawn_agent',
          senderThreadId: 'fixture-parent',
          receiverThreadIds: ['fixture-child'],
          prompt: failed ? null : `inspect-critical.rs ${credential}`,
          agentsStates: {},
          status: 'in_progress',
        };
        native('item/started', { item: collab });
        native('item/started', { item: collab });
        native('item/updated', { item: { ...collab, prompt: 'ignored-cumulative' } });
        const collabComplete = {
          method: 'item/completed',
          item: {
            ...collab,
            status: failed ? 'failed' : 'completed',
            agentsStates: {
              'fixture-child': {
                status: failed ? 'errored' : 'completed',
                message: `collab-result-${id} ${credential}`,
              },
            },
          },
        };
        native(collabComplete.method, { item: collabComplete.item });
        native(collabComplete.method, { item: collabComplete.item });
      }
    }
    if (harness === 'claude') {
      emit({
        type: 'result',
        subtype: 'success',
        session_id: 'fixture-session',
        structured_output: { response: null },
      });
    } else if (harness === 'antigravity') {
      emit({
        event: 'result',
        result: { conversation_id: 'fixture-session', status: 'SUCCESS', response },
      });
    } else if (harness === 'pi') {
      emit({ type: 'message_start', message: { role: 'assistant' } });
      emit({
        type: 'message_update',
        assistantMessageEvent: { type: 'text_delta', delta: response },
      });
      emit({
        type: 'message_end',
        message: {
          role: 'assistant',
          content: [{ type: 'text', text: response }],
          stopReason: 'stop',
        },
      });
    } else {
      const search = {
        id: 'native-web',
        type: 'webSearch',
        query: 'first-query ...',
        action: { type: 'search', queries: ['first-query', `second-query ${credential}`] },
      };
      for (const type of ['item/started', 'item/started', 'item/completed', 'item/completed']) {
        native(type, { item: search });
      }
      native('item/completed', { item: { type: 'agentMessage', id: 'answer', text: response } });
      native('turn/completed', { turn: { id: 'fixture-turn', status: 'completed' } });
    }
    process.stdout.write('', () => process.exit(0));
  };
  if (harness === 'codex')
    require('./harness.cjs').serve(({ event }) => {
      native = event;
      run();
    });
  else {
    process.stdin.resume();
    process.stdin.once(['claude', 'antigravity'].includes(harness) ? 'data' : 'end', run);
  }
}
function input(id) {
  return {
    command: `command-${id} ${credential} ` + '界'.repeat(9000) + ' input-tail',
    credential,
  };
}
function output(id) {
  return `result-${id} ${credential} ` + 'é'.repeat(9000) + ' result-tail';
}
