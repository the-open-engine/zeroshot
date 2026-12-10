const fs = require('node:fs');
const readline = require('node:readline');
const { spawn } = require('node:child_process');
const emit = (value) => process.stdout.write(JSON.stringify(value) + '\n');
if (process.argv.includes('--version')) {
  console.log('codex-cli 0.155.0');
} else if (process.argv.includes('app-server')) {
  readline.createInterface({ input: process.stdin }).on('line', (line) => {
    const request = JSON.parse(line);
    if (request.method === 'initialize') emit({ id: request.id, result: {} });
    if (request.method === 'config/read') emit({ id: request.id, result: {
      config: { sandbox_mode: 'workspace-write', approval_policy: 'never', permissions: null,
        active_permissions: null, sandbox_workspace_write: null, projects: null }, origins: {}, layers: []
    } });
    if (request.method === 'configRequirements/read') emit({ id: request.id, result: { requirements: null } });
  });
} else {
  if (!['fixture-key', 'fresh-fixture-key'].includes(process.env.CODEX_API_KEY) || process.env.UNDECLARED_SECRET) process.exit(41);
  const mode = process.env.FIXTURE_MODE;
  const model = process.argv[process.argv.indexOf('--model') + 1];
  if (process.env.RESUME_RECEIPTS) {
    fs.appendFileSync(process.env.RESUME_RECEIPTS, JSON.stringify({
      node: process.env.ZEROSHOT_NODE_NAME, model, args: process.argv.slice(2),
      credential: process.env.CODEX_API_KEY
    }) + '\n');
  }
  const completedStep = process.argv.includes('completed-step');
  if (process.env.FIXTURE_RECEIPTS) fs.appendFileSync(process.env.FIXTURE_RECEIPTS, completedStep ? 'completed\n' : 'worker\n');
    if (mode === 'volume') {
      for (let i = 0; i < 256; i++) emit({ type: 'item.completed', item: {
        type: 'command_execution', command: 'fixture', aggregated_output: 'x'.repeat(16384), exit_code: 0
      } });
    }
  let inputBytes = 0;
  let prompt = "";
  process.stdin.on('data', (chunk) => { inputBytes += chunk.length; prompt += chunk; });
  process.stdin.on('end', () => {
    if (mode === 'postmortem-env') {
      const node = process.env.ZEROSHOT_NODE_NAME;
      fs.appendFileSync('environment.ndjson', JSON.stringify({
        node, runId: process.env.ZEROSHOT_RUN_ID, execution: process.env.ZEROSHOT_EXECUTION_REF
      }) + '\n');
      emit({ type: 'thread.started', thread_id: 'fixture-' + node });
      emit({ type: 'item.completed', item: { type: 'agent_message', text: JSON.stringify({
        response: node === 'worker' ? null : {
          output: node.endsWith('_maintenance') ? { decisions: [] } : { lessons: [] },
          signals: {}, diagnostic: null
        }
      }) } });
      emit({ type: 'turn.completed', usage: { input_tokens: 1, output_tokens: 1 } });
      return;
    }
    if (process.env.REVIEW_RECEIPTS) {
      fs.appendFileSync(process.env.REVIEW_RECEIPTS, 'review\n');
      emit({ type: 'thread.started', thread_id: 'review-session' });
      emit({ type: 'item.completed', item: { type: 'agent_message', text: JSON.stringify({
        response: { output: null, signals: { done: mode === 'review-finish' ? 'yes' : 'no' }, diagnostic: null }
      }) } });
      emit({ type: 'turn.completed', usage: { input_tokens: 5, output_tokens: 2 } });
      return;
    }
    if (completedStep) fs.writeFileSync('completed.txt', 'retained work');
    if (mode === 'fail' || model === 'retired-model') process.exit(1);
    if (model === 'requires-completed-work' && !fs.existsSync('completed.txt')) process.exit(44);
    if (process.env.RESUME_RECEIPTS && process.env.ZEROSHOT_NODE_NAME === 'worker' && !prompt.includes('preserved-output')) process.exit(43);
    if (mode === 'volume' && inputBytes < 256 * 1024) process.exit(42);
    fs.writeFileSync('mutation.txt', 'native worker ran');
    emit({ type: 'thread.started', thread_id: 'portable-session' });
    if (!completedStep && (mode === 'block' || mode === 'block-quiet')) {
      const child = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], { stdio: 'ignore' });
      fs.writeFileSync('child.pid', String(child.pid));
      if (mode === 'block-quiet') {
        emit({ type: 'turn.started' });
        setInterval(() => {}, 1000);
      } else {
        setInterval(() => emit({ type: 'turn.started' }), 50);
      }
      return;
    }
    const correction = mode === 'correction' && !process.argv.includes('resume');
    if (process.argv.includes('resume')) fs.writeFileSync('resumed.txt', 'same session');
    const finish = () => {
      emit({ type: 'item.completed', item: {
        type: 'agent_message', text: correction ? 'invalid-json' : JSON.stringify({ response: process.env.ZEROSHOT_NODE_NAME === 'prerequisite' ? { saved: 'preserved-output' } : null })
      } });
      process.stdout.write(JSON.stringify({ type: 'turn.completed', usage: { input_tokens: 5, output_tokens: 2 } }));
    };
    if (mode === 'suspend-complete') {
      fs.writeFileSync('suspend-ready', 'ready');
      const timer = setInterval(() => {
        if (fs.existsSync('release')) { clearInterval(timer); finish(); }
      }, 20);
    } else finish();
  });
}
