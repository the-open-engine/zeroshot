#!/usr/bin/env python3
import json, os, pathlib, re, sys
harness = 'HARNESS_NAME'
args = sys.argv[1:]
answer = json.dumps({'response': None})
expected = pathlib.Path('expected-id')
content = 'first-turn-content-only-in-provider-files'

def emit(value):
    print(json.dumps(value), flush=True)

def option(name, default=None):
    return args[args.index(name)+1] if name in args else default

def address(identifier, path, resumed):
    path = pathlib.Path(path)
    if expected.exists():
        assert resumed and identifier == expected.read_text(), (identifier, resumed)
        assert path.read_text() == content, path
    else:
        assert not resumed
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(content)
    pathlib.Path('address.json').write_text(json.dumps({'id':identifier, 'content':path.read_text(), 'path':str(path)}))

if harness == 'opencode' and args[:2] == ['auth', 'export']:
    print('[]', flush=True)
    sys.exit(0)
if harness == 'opencode' and args[:2] == ['auth', 'import']:
    sys.stdin.read()
    sys.exit(0)
if harness == 'codex':
    identifier = 'checkpoint-thread'
    for line in sys.stdin:
        request = json.loads(line)
        method = request['method']
        if method == 'initialize':
            emit({'id':request['id'],'result':{}})
        elif method in ('config/read', 'configRequirements/read'):
            emit({'id':request['id'],'error':{'code':-32601,'message':'not supported'}})
        elif method == 'account/login/start':
            emit({'id':request['id'],'result':{'type':'apiKey'}})
        elif method in ('thread/start', 'thread/resume'):
            resumed = method == 'thread/resume'
            address(identifier, pathlib.Path(os.environ['CODEX_HOME'])/'sessions/2026/11/14'/f'rollout-{identifier}.jsonl', resumed)
            emit({'id':request['id'],'result':{'thread':{'id':identifier}}})
        elif method == 'turn/start':
            emit({'id':request['id'],'result':{'turn':{'id':'turn'}}})
            emit({'method':'item/completed','params':{'threadId':identifier,'turnId':'turn','item':{'type':'agentMessage','text':answer}}})
            if not pathlib.Path('omit-usage').exists():
                emit({'method':'thread/tokenUsage/updated','params':{'threadId':identifier,'turnId':'turn','tokenUsage':{'total':{'inputTokens':130 if resumed else 100,'outputTokens':17 if resumed else 10}}}})
            emit({'method':'turn/completed','params':{'threadId':identifier,'turn':{'id':'turn','status':'completed'}}})
elif harness == 'claude':
    if args == ['--version']:
        print('2.1.318 (Claude Code)')
        sys.exit(0)
    if '--safe-mode' in args:
        for line in sys.stdin:
            request=json.loads(line)
            subtype=request.get('request',{}).get('subtype')
            data={'effective':{},'sources':[]} if subtype=='get_settings' else {'current_permission_mode':'default'}
            emit({'type':'control_response','response':{'subtype':'success','request_id':request['request_id'],'response':data}})
        sys.exit(0)
    # Like the real CLI with stream-json input: the prompt is one line and stdin stays open.
    sys.stdin.readline()
    identifier=option('--resume','checkpoint-session')
    home=pathlib.Path(os.environ.get('CLAUDE_CONFIG_DIR',str(pathlib.Path(os.environ['HOME'])/'.claude')))
    project=re.sub('[^a-zA-Z0-9]','-',os.getcwd())
    address(identifier,home/'projects'/project/f'{identifier}.jsonl','--resume' in args)
    emit({'type':'system','subtype':'init','session_id':identifier})
    emit({'type':'result','subtype':'success','is_error':False,'result':answer,'session_id':identifier})
elif harness == 'antigravity':
    # Like the real CLI with stream-json input: the prompt is one line and stdin stays open.
    sys.stdin.readline()
    identifier=option('--conversation','checkpoint-conversation')
    storage=pathlib.Path(os.environ['HOME'])/'.gemini/antigravity-cli'
    address(identifier,storage/'conversations'/f'{identifier}.db','--conversation' in args)
    emit({'event':'init','conversation_id':identifier,'init':{}})
    emit({'event':'result','result':{'conversation_id':identifier,'status':'SUCCESS','response':answer}})
elif harness == 'pi':
    sys.stdin.read()
    identifier=option('--session-id')
    directory=pathlib.Path(option('--session-dir'))
    # Like Pi, find a session ID only among the sessions whose header names the working directory.
    def header(path):
        try:return json.loads(path.read_text().split('\n',1)[0])
        except ValueError:return {}
    found=[path for path in sorted(directory.glob('*.jsonl')) if header(path).get('id')==identifier and header(path).get('cwd')==os.getcwd()]
    if expected.exists():
        assert identifier==expected.read_text() and len(found)==1,(identifier,os.getcwd(),[path.read_text() for path in directory.glob('*.jsonl')])
        path=found[0]
    else:
        assert not found
        directory.mkdir(parents=True,exist_ok=True)
        path=directory/f'2026-11-14_{identifier}.jsonl'
        path.write_text(json.dumps({'type':'session','version':3,'id':identifier,'cwd':os.getcwd()})+'\n'+content)
    body=path.read_text().split('\n',1)[1]
    assert body==content,path
    pathlib.Path('address.json').write_text(json.dumps({'id':identifier,'content':body,'path':str(path)}))
    emit({'type':'session','id':identifier})
    emit({'type':'message_end','message':{'role':'assistant','content':[{'type':'text','text':answer}],'stopReason':'stop','usage':{'input':10,'output':2}}})
elif harness == 'opencode':
    import sqlite3
    database=pathlib.Path(os.environ['XDG_DATA_HOME'])/'opencode/opencode.db'
    database.parent.mkdir(parents=True,exist_ok=True)
    with sqlite3.connect(database) as conn:
        conn.executescript('CREATE TABLE IF NOT EXISTS session_v2(id TEXT PRIMARY KEY,directory TEXT,body TEXT); CREATE TABLE IF NOT EXISTS credential(value TEXT);')
        if args[:2] == ['session','export']:
            identifier=args[-1]
            body,=conn.execute('SELECT body FROM session_v2 WHERE id=?',(identifier,)).fetchone()
            emit({'info':{'id':identifier}, 'messages':[body]})
            sys.exit(0)
        if args[:2] == ['session','import']:
            data=json.loads(pathlib.Path(args[-1]).read_text())
            identifier=data['info']['id']
            conn.execute('INSERT INTO session_v2 VALUES(?,?,?)',(identifier,os.getcwd(),data['messages'][0]))
            conn.commit()
            print('Imported session: '+identifier)
            sys.exit(0)
        marker = pathlib.Path(os.environ['TMPDIR'])/'zeroshot-plugins'/'zeroshot-provider-auth.loaded'
        marker.parent.mkdir(parents=True,exist_ok=True)
        marker.touch()
        sys.stdin.read()
        identifier=option('--session','ses_checkpoint')
        if expected.exists():
            assert '--session' in args and identifier == expected.read_text()
            directory,body=conn.execute('SELECT directory,body FROM session_v2 WHERE id=?',(identifier,)).fetchone()
            assert directory==os.getcwd(),directory
        else:
            assert '--session' not in args
            body=content
            conn.execute('INSERT INTO session_v2 VALUES(?,?,?)',(identifier,os.getcwd(),body))
            conn.execute('INSERT INTO credential VALUES(?)',('credential-and-configuration-marker',))
    pathlib.Path('address.json').write_text(json.dumps({'id':identifier,'content':body,'path':str(database)}))
    emit({'type':'text','sessionID':identifier,'part':{'id':'text','messageID':'message','text':answer}})
    emit({'type':'step_finish','sessionID':identifier,'part':{'id':'finish','messageID':'message','reason':'stop','tokens':{'input':10,'output':2,'reasoning':0,'cache':{'read':0,'write':0}}}})
elif harness == 'hermes':
    emit({'type':'ready','protocol':1})
    init=json.loads(sys.stdin.readline())
    address(init['sessionId'],init['dbPath'],expected.exists())
    emit({'type':'initialized','sessionId':init['sessionId']})
    for line in sys.stdin:
        message=json.loads(line)
        if message['type']=='stop':
            emit({'type':'closed','clean':True})
            break
        emit({'type':'result','message':answer,'completed':True,'failed':False,'interrupted':False,'usage':{'input':10,'output':2}})
elif harness == 'copilot':
    def read():
        length=None
        while True:
            line=sys.stdin.buffer.readline()
            if not line:return None
            if line==b'\r\n':break
            key,value=line.decode().split(':',1)
            if key.lower()=='content-length':length=int(value)
        return json.loads(sys.stdin.buffer.read(length))
    def send(value):
        body=json.dumps({'jsonrpc':'2.0',**value}).encode()
        sys.stdout.buffer.write(f'Content-Length: {len(body)}\r\n\r\n'.encode()+body)
        sys.stdout.buffer.flush()
    while (message:=read()) is not None:
        method=message.get('method')
        params=message.get('params',{})
        if method=='connect':result={'protocolVersion':3}
        elif method in ('session.create','session.resume'):
            identifier=params['sessionId']
            address(identifier,pathlib.Path(os.environ['COPILOT_HOME'])/'session-state'/identifier/'events.jsonl',method=='session.resume')
            result={'sessionId':identifier}
        elif method=='session.send':
            send({'method':'session.event','params':{'sessionId':identifier,'event':{'type':'assistant.message','data':{'content':answer}}}})
            result={'messageId':'message'}
        elif method=='session.detach':result={'success':True}
        else:result={}
        if 'id' in message:send({'id':message['id'],'result':result})
