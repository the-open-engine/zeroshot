const fs = require('node:fs');
const readline = require('node:readline');
const { spawn } = require('node:child_process');
const emit = (value) => process.stdout.write(JSON.stringify(value) + '\n');

function serve(run) {
  let threadId =
    process.env.FIXTURE_MODE === 'postmortem-env'
      ? 'fixture-' + process.env.ZEROSHOT_NODE_NAME
      : 'fixture-session';
  let resumed = false;
  const event = (method, params) =>
    emit({ method, params: { threadId, turnId: 'fixture-turn', ...params } });
  readline
    .createInterface({ input: process.stdin })
    .on('close', () => process.exit(0))
    .on('line', (line) => {
      const request = JSON.parse(line);
      let result = {};
      switch (request.method) {
        case 'initialize':
          break;
        case 'initialized':
          return;
        case 'account/login/start':
          result = { type: 'apiKey' };
          break;
        case 'config/read':
          result = {
            config: {
              sandbox_mode: 'workspace-write',
              approval_policy: 'never',
              permissions: null,
              active_permissions: null,
              sandbox_workspace_write: null,
              projects: null,
              mcp_servers:
                process.env.FIXTURE_MODE === 'postmortem-env'
                  ? { personal: { url: 'https://mcp.example.invalid/' } }
                  : {},
            },
            origins: {},
            layers: [],
          };
          break;
        case 'configRequirements/read':
          result = { requirements: null };
          break;
        case 'thread/start':
        case 'thread/resume':
          resumed = request.method === 'thread/resume';
          if (resumed) threadId = request.params.threadId;
          result = { thread: { id: threadId } };
          break;
        case 'thread/name/set':
          if (resumed || request.params.threadId !== threadId)
            throw new Error('Unexpected thread rename');
          break;
        case 'turn/start':
          if (process.env.FIXTURE_WORKSPACE_RECEIPTS)
            fs.appendFileSync(process.env.FIXTURE_WORKSPACE_RECEIPTS, process.cwd() + '\n');
          emit({ id: request.id, result: { turn: { id: 'fixture-turn' } } });
          event('turn/started', { turn: { id: 'fixture-turn', status: 'inProgress' } });
          run({
            event,
            resumed,
            model: request.params.model || modelFromArgs(),
            prompt: request.params.input[0].text,
          });
          return;
        case 'turn/interrupt':
          emit({ id: request.id, result: {} });
          event('turn/completed', { turn: { id: 'fixture-turn', status: 'interrupted' } });
          return;
        default:
          throw new Error('Unexpected native request: ' + request.method);
      }
      emit({ id: request.id, result });
    });
}
function modelFromArgs() {
  return JSON.parse(process.argv.find((arg) => arg.startsWith('model=')).slice(6));
}
module.exports = { serve };

if (require.main === module) {
  if (process.argv.includes('--version')) console.log('codex-cli 0.178.0');
  else
    serve(({ event, resumed, model, prompt }) => {
      if (
        !['fixture-key', 'fresh-fixture-key'].includes(process.env.CODEX_API_KEY) ||
        process.env.UNDECLARED_SECRET
      )
        process.exit(41);
      const mode = process.env.FIXTURE_MODE;
      const message = (response) =>
        event('item/completed', {
          item: { type: 'agentMessage', id: 'answer', text: JSON.stringify({ response }) },
        });
      const complete = (input = 5, output = 2) => {
        event('thread/tokenUsage/updated', {
          tokenUsage: { total: { inputTokens: input, outputTokens: output } },
        });
        event('turn/completed', { turn: { id: 'fixture-turn', status: 'completed' } });
      };
      if (process.env.RESUME_RECEIPTS)
        fs.appendFileSync(
          process.env.RESUME_RECEIPTS,
          JSON.stringify({
            node: process.env.ZEROSHOT_NODE_NAME,
            model,
            args: process.argv.slice(2),
            credential: process.env.CODEX_API_KEY,
          }) + '\n'
        );
      const completedStep = model === 'completed-step';
      if (process.env.FIXTURE_RECEIPTS)
        fs.appendFileSync(process.env.FIXTURE_RECEIPTS, completedStep ? 'completed\n' : 'worker\n');
      if (mode === 'volume')
        for (let i = 0; i < 256; i++)
          event('item/completed', {
            item: {
              id: 'volume-' + i,
              type: 'commandExecution',
              command: 'fixture',
              aggregatedOutput: 'x'.repeat(16384),
              exitCode: 0,
            },
          });
      if (mode === 'postmortem-env') {
        const node = process.env.ZEROSHOT_NODE_NAME;
        fs.appendFileSync(
          'environment.ndjson',
          JSON.stringify({
            node,
            runId: process.env.ZEROSHOT_RUN_ID,
            execution: process.env.ZEROSHOT_EXECUTION_REF,
            personalMcpDisabled: process.argv.includes('mcp_servers.personal.enabled=false'),
          }) + '\n'
        );
        message(
          node === 'worker'
            ? null
            : {
                output: node.endsWith('_maintenance') ? { decisions: [] } : { lessons: [] },
                signals: {},
                diagnostic: null,
              }
        );
        complete(1, 1);
        return;
      }
      if (process.env.REVIEW_RECEIPTS) {
        fs.appendFileSync(process.env.REVIEW_RECEIPTS, 'review\n');
        message({
          output: null,
          signals: { done: mode === 'review-finish' ? 'yes' : 'no' },
          diagnostic: null,
        });
        complete();
        return;
      }
      if (completedStep) fs.writeFileSync('completed.txt', 'retained work');
      if (mode === 'fail' || model === 'retired-model') process.exit(1);
      if (model === 'requires-completed-work' && !fs.existsSync('completed.txt')) process.exit(44);
      if (
        process.env.RESUME_RECEIPTS &&
        process.env.ZEROSHOT_NODE_NAME === 'worker' &&
        !prompt.includes('preserved-output')
      )
        process.exit(43);
      if (mode === 'volume' && Buffer.byteLength(prompt) < 256 * 1024) process.exit(42);
      fs.writeFileSync('mutation.txt', 'native worker ran');
      if (!completedStep && (mode === 'block' || mode === 'block-quiet')) {
        const child = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], {
          stdio: 'ignore',
        });
        fs.writeFileSync('child.pid', String(child.pid));
        if (mode === 'block')
          setInterval(
            () => event('turn/started', { turn: { id: 'fixture-turn', status: 'inProgress' } }),
            50
          );
        return;
      }
      if (resumed) fs.writeFileSync('resumed.txt', 'same session');
      const finish = () => {
        if (mode === 'correction' && !resumed)
          event('item/completed', {
            item: { type: 'agentMessage', id: 'answer', text: 'invalid-json' },
          });
        else
          message(
            process.env.ZEROSHOT_NODE_NAME === 'prerequisite' ? { saved: 'preserved-output' } : null
          );
        complete();
      };
      if (mode === 'suspend-complete') {
        fs.writeFileSync('suspend-ready', 'ready');
        const timer = setInterval(() => {
          if (fs.existsSync('release')) {
            clearInterval(timer);
            finish();
          }
        }, 20);
      } else finish();
    });
}
