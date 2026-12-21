"""Serve the adapter's existing shell transcript corpus through private app-server stdio.

The corpus exercises output, redaction, correction, environment and containment. Protocol-specific
fixtures use native messages directly in app_server.rs; no product code accepts exec events.
"""
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import threading

args = sys.argv[1:]
if args == ['--version']:
    os.execl('/bin/sh', 'sh', '-c', source, 'codex-fixture', *args)
with tempfile.NamedTemporaryFile(mode='w', dir=os.environ['TMPDIR'], suffix='.sh', delete=False) as script:
    script.write(source)
fixture = script.name
os.chmod(fixture, 0o700)
candidates = [value for value in re.findall(r'"thread_id"\s*:\s*"([^"$]+)"', source) if '%' not in value]
thread_id = os.environ.get('THREAD_ID') or next(iter(candidates), 'thread-123' if 'THREAD_ID-thread-123' in source else 'fixture-thread')
turn_id = 'fixture-turn'

def emit(value):
    print(json.dumps(value, separators=(',', ':')), flush=True)

def native_usage(value):
    return {'inputTokens': value.get('input_tokens'), 'outputTokens': value.get('output_tokens'),
            'cachedInputTokens': value.get('cached_input_tokens'), 'cacheWriteInputTokens': value.get('cache_write_input_tokens')}

def stream(process):
    for line in process.stdout:
        try:
            event = json.loads(line)
        except ValueError:
            sys.stdout.write(line)
            sys.stdout.flush()
            continue
        kind = event.get('type')
        params = {'threadId': thread_id, 'turnId': turn_id}
        if kind == 'thread.started':
            emit({'method': 'thread/started', 'params': {'thread': {'id': event['thread_id']}}})
            continue
        if 'usage' in event:
            emit({'method': 'thread/tokenUsage/updated', 'params': {**params, 'tokenUsage': {'total': native_usage(event['usage'])}}})
        if kind in ('turn.started', 'turn.completed', 'turn.failed'):
            status = {'turn.started': 'inProgress', 'turn.completed': 'completed', 'turn.failed': 'failed'}[kind]
            params['turn'] = {'id': turn_id, 'status': status, 'error': event.get('error')}
            emit({'method': 'turn/started' if kind == 'turn.started' else 'turn/completed', 'params': params})
        elif kind == 'error':
            emit({'method': 'error', 'params': {**params, 'willRetry': True, 'error': event.get('error', {'message': event.get('message')})}})
        elif kind and kind.startswith('item.'):
            item = event['item']
            rename = {'agent_message': 'agentMessage', 'command_execution': 'commandExecution', 'file_change': 'fileChange',
                      'mcp_tool_call': 'mcpToolCall', 'collab_tool_call': 'collabAgentToolCall', 'web_search': 'webSearch'}
            item['type'] = rename.get(item['type'], item['type'])
            for old, new in [('aggregated_output', 'aggregatedOutput'), ('exit_code', 'exitCode'),
                             ('sender_thread_id', 'senderThreadId'), ('receiver_thread_ids', 'receiverThreadIds'), ('agents_states', 'agentsStates')]:
                if old in item:
                    item[new] = item.pop(old)
            emit({'method': kind.replace('.', '/'), 'params': {**params, 'item': item}})
    code = process.wait()
    os._exit(code if code >= 0 else 1)

buffered = []
for line in sys.stdin:
    request = json.loads(line)
    buffered.append(line)
    method = request['method']
    if method == 'initialize':
        emit({'id': request['id'], 'result': {}})
    elif method == 'account/login/start':
        assert 'cli_auth_credentials_store="ephemeral"' in args
        emit({'id':request['id'],'result':{'type':'apiKey'}})
    elif method in ('config/read', 'configRequirements/read'):
        # Configuration corpus keeps its native request responder, including deliberate hangs.
        environment = {**os.environ, 'CODEX_FIXTURE_INSPECTION': 'true'}
        process = subprocess.Popen([fixture, *args], stdin=subprocess.PIPE, env=environment, text=True, errors='replace')
        threading.Thread(target=lambda: os._exit(process.wait()), daemon=True).start()
        process.stdin.write(''.join(buffered))
        process.stdin.flush()
        for rest in sys.stdin:
            process.stdin.write(rest)
            process.stdin.flush()
        process.stdin.close()
        sys.exit(process.wait())
    elif method in ('thread/start', 'thread/resume'):
        resumed = method == 'thread/resume'
        if resumed:
            thread_id = request['params']['threadId']
        if 'CAPTURE_PATH' in os.environ:
            with open(os.environ['CAPTURE_PATH'], 'a') as capture:
                capture.write(f'rpc={method}\n')
                if resumed: capture.write(f'thread={thread_id}\n')
        emit({'id': request['id'], 'result': {'thread': {'id': thread_id}}})
    elif method == 'turn/start':
        emit({'id': request['id'], 'result': {'turn': {'id': turn_id, 'status': 'inProgress'}}})
        with tempfile.NamedTemporaryFile(mode='w', dir=os.environ['TMPDIR'], delete=False) as schema:
            json.dump(request['params']['outputSchema'], schema)
        environment = {**os.environ, 'CODEX_FIXTURE_SCHEMA': schema.name, 'CODEX_FIXTURE_RESUMED': str(resumed).lower(), 'CODEX_FIXTURE_REQUEST': 'thread/resume' if resumed else 'thread/start', 'CODEX_FIXTURE_THREAD': thread_id}
        process = subprocess.Popen([fixture, *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=environment, text=True, errors='replace')
        threading.Thread(target=stream, args=(process,), daemon=True).start()
        process.stdin.write(request['params']['input'][0]['text'])
        process.stdin.close()
    elif method == 'turn/interrupt':
        emit({'id': request['id'], 'result': {}})
        emit({'method': 'turn/completed', 'params': {'threadId': thread_id, 'turn': {'id': turn_id, 'status': 'interrupted'}}})
