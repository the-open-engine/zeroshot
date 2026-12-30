#!/usr/bin/env python3
import json
import os
import pathlib
import sys
import time

def emit(value):
    print(json.dumps(value, separators=(',', ':')), flush=True)

def notice(method, **values):
    emit({'method': method, 'params': {'threadId': 'native-thread', 'turnId': 'native-turn', **values}})

def usage(value):
    notice('thread/tokenUsage/updated', tokenUsage={'total': {'inputTokens': value, 'cachedInputTokens': 20,
        'cacheWriteInputTokens': 10, 'outputTokens': value // 10}, 'last': {'inputTokens': 9999}})

scenario = os.environ.get('SCENARIO', 'success')
for line in sys.stdin:
    request = json.loads(line)
    method = request['method']
    if method == 'initialize':
        emit({'id': request['id'], 'result': {}})
    elif method == 'config/read':
        emit({'id': request['id'], 'result': {'config': {'sandbox_mode': 'workspace-write', 'approval_policy': 'never'}, 'origins': {}, 'layers': []}})
    elif method == 'configRequirements/read':
        emit({'id': request['id'], 'result': {'requirements': None}})
    elif method == 'account/login/start':
        assert 'cli_auth_credentials_store="ephemeral"' in sys.argv
        if scenario == 'chatgpt-refresh':
            assert request['params']['type'] == 'chatgptAuthTokens'
            initial = request['params']['accessToken']
            emit({'id': request['id'], 'result': {'type': 'chatgptAuthTokens'}})
        else:
            emit({'id':request['id'],'result':{'type':'apiKey'}})
    elif method in ('thread/start', 'thread/resume'):
        if scenario == 'rateLimitExceeded' and method == 'thread/resume':
            assert request['params']['threadId'] == 'native-thread'
            scenario = 'success'
        thread = {} if scenario == 'missing-thread' else {'id': 'foreign-thread' if scenario == 'changed-thread' and method == 'thread/resume' else 'native-thread'}
        resumed = method == 'thread/resume'
        confirmed = False
        emit({'id': request['id'], 'result': {'thread': thread, 'modelProvider': 'openai'}})
        if scenario == 'input-failure':
            # The first byte of the name request is not evidence of a blocked prompt.
            assert json.loads(sys.stdin.readline())['method'] == 'thread/name/set'
            # Hold the large turn request until the caller cancels. Failing input first can
            # legitimately finish this attempt and start continuation before cancellation.
            assert sys.stdin.read(1)
            with open(os.environ['PID_PATH'], 'a') as receipt:
                receipt.write(str(os.getpid()) + '\n')
            while not pathlib.Path(os.environ['PID_PATH'] + '.release').exists():
                time.sleep(.01)
            os.close(sys.stdin.fileno())
            while True:
                time.sleep(60)
        if scenario == 'large-prompt':
            emit({'method':'diagnostic/burst','params':{'text':'x' * 5242880}})
    elif method == 'account/rateLimits/read':
        assert scenario in ('subscription', 'lost-verification')
        if resumed and scenario == 'lost-verification':
            sys.exit(23)
        assert request['params']['threadId'] == 'native-thread'
        confirmed = resumed
        emit({'id': request['id'], 'result': {
            'accountId': 'private-account', 'ordinaryUsageAllowed': resumed,
            'rateLimits': {'limitId': 'codex', 'primary': {
                'usedPercent': 0 if resumed else 100, 'resetsAt': int(time.time()) + 3,
            }},
        }})
    elif method == 'turn/start':
        if scenario in ('subscription', 'lost-verification'):
            if resumed:
                assert confirmed and request['params']['input'][0]['text'] == 'Continue'
                scenario = 'success'
            else:
                assert not pathlib.Path(os.environ['CAPTURE_PATH']).exists()
        with open(os.environ['CAPTURE_PATH'], 'a') as capture:
            capture.write(str(len(request['params']['input'][0]['text'].encode())) if scenario == 'large-prompt' else json.dumps(request) + '\n')
        if scenario == 'reject-start' and not resumed:
            emit({'id': request['id'], 'error': {'code': -32603, 'message': 'temporary failure'}})
            continue
        emit({'id': request['id'], 'result': {'turn': {'id': 'native-turn'}}})
        notice('turn/started', turn={'id': 'native-turn', 'status': 'inProgress'})
        if scenario == 'chatgpt-refresh':
            emit({'id': 'rotate', 'method': 'account/chatgptAuthTokens/refresh',
                  'params': {'reason': 'unauthorized', 'previousAccountId': 'one'}})
            reply = json.loads(sys.stdin.readline())
            assert reply['id'] == 'rotate'
            tokens = initial + ' ' + reply['result']['accessToken']
            notice('item/completed', item={'type': 'agentMessage', 'id': 'echo', 'text': 'live ' + tokens})
            print('diagnostic ' + tokens, file=sys.stderr, flush=True)
            notice('turn/completed', turn={'id': 'native-turn', 'status': 'failed',
                                          'error': {'message': 'failed ' + tokens, 'codexErrorInfo': 'unauthorized'}})
            sys.exit(1)
        if scenario == 'malformed':
            print('not-json', flush=True)
            time.sleep(60)
        if scenario == 'foreign':
            emit({'method': 'turn/completed', 'params': {'threadId': 'someone-else', 'turn': {'id': 'native-turn', 'status': 'completed'}}})
            sys.exit(0)
        if scenario == 'exit':
            sys.exit(23)
        if scenario in ('usage', 'interrupt'):
            usage(120)
            usage(100)  # a corrected snapshot replaces its predecessor
            pathlib.Path(os.environ['CAPTURE_PATH'] + '.ready').write_text('ready')
            if scenario == 'usage':
                while not pathlib.Path(os.environ['CAPTURE_PATH'] + '.release').exists():
                    time.sleep(.01)
                usage(130)
                usage(130)
            else:
                continue
        error = {'message': 'native reset at 3pm credential-value', 'additionalDetails': 'No date or timezone', 'codexErrorInfo': scenario}
        if scenario in ('subscription', 'lost-verification'):
            error['codexErrorInfo'] = 'usageLimitExceeded'
            notice('turn/completed', turn={'id': 'native-turn', 'status': 'failed', 'error': error})
            usage(120)
        elif scenario in ('usageLimitExceeded', 'unauthorized', 'modelNotFound', 'other', 'rateLimitExceeded', 'changed-thread'):
            notice('turn/completed', turn={'id': 'native-turn', 'status': 'failed', 'error': error})
        else:
            if scenario in ('retry', 'unknown-recovery'):
                error['codexErrorInfo'] = 'usageLimitExceeded' if scenario == 'retry' else 'other'
                notice('error', error=error, willRetry=True)
            notice('item/completed', item={'type': 'agentMessage', 'id': 'answer', 'text': '{"response":{"answer":42}}'})
            notice('turn/completed', turn={'id': 'native-turn', 'status': 'completed'})
    elif method == 'turn/interrupt':
        pathlib.Path(os.environ['CAPTURE_PATH'] + '.interrupted').write_text(json.dumps(request))
        usage(110)
        emit({'id': request['id'], 'result': {}})
        notice('turn/completed', turn={'id': 'native-turn', 'status': 'interrupted'})
