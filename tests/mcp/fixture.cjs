const http = require('http'),
  fs = require('fs');
fs.mkdirSync('capture', { recursive: true });
let seq = 0;
const stamp = Date.now();
const nonce = require('crypto').randomUUID();
fs.writeFileSync('capture/nonce', nonce);
const append = (p, x) => fs.appendFileSync('capture/' + p + '.log', JSON.stringify(x) + '\n');
const write = (p, x) => fs.writeFileSync('capture/' + p + '.json', JSON.stringify(x, null, 2));
function message(id, model) {
  return {
    id: 'msg_' + id,
    type: 'message',
    role: 'assistant',
    model,
    content: [],
    stop_reason: null,
    stop_sequence: null,
    usage: { input_tokens: 200, output_tokens: 1 },
  };
}

function chatChunk(id, model) {
  return {
    id: 'chatcmpl-' + id,
    object: 'chat.completion.chunk',
    created: Math.floor(Date.now() / 1000),
    model,
  };
}

function response(id, model, item) {
  return {
    id: 'resp_' + id,
    object: 'response',
    created_at: Math.floor(Date.now() / 1000),
    model,
    status: 'completed',
    output: [item],
    usage: { input_tokens: 210, output_tokens: 1, total_tokens: 211 },
  };
}

function handleMcp({ req, path, tag, b, send, sse }) {
  const rpc = b.method;
  if (tag.endsWith('broken') || tag.endsWith('expired')) {
    const status = tag.endsWith('expired') ? 401 : 503;
    append(tag, { rpc, status, auth: req.headers.authorization === 'Bearer ' + upstream });
    return send({ error: 'MCP fixture unavailable' }, status);
  }
  append(tag, {
    path,
    rpc,
    method: req.method,
    params: b.params?.name,
    advertised:
      rpc === 'tools/list' ? (fs.existsSync('capture/' + tag + '.add') ? 3 : 2) : undefined,
    auth: req.headers.authorization === 'Bearer ' + upstream,
    client: b.params?.clientInfo?.name,
  });
  if (req.method !== 'POST') return send('', 405);
  if (!('id' in b)) return send('', 202);
  let tools = ['read_card', 'archive_card'];
  if (fs.existsSync('capture/' + tag + '.add')) tools.push('extra_card');
  let result = {};
  if (rpc === 'initialize')
    result = {
      protocolVersion: b.params.protocolVersion,
      serverInfo: { name: 'lab', version: '1.0.0' },
      capabilities: { tools: { listChanged: true } },
    };
  else if (rpc === 'tools/list')
    result = {
      tools: tools.map((name) => ({
        name,
        description: 'Fixture tool ' + name,
        inputSchema: {
          type: 'object',
          properties: name === 'archive_card' ? { reason: { type: 'string' } } : {},
          additionalProperties: false,
        },
      })),
    };
  else if (rpc === 'tools/call')
    result = {
      content: [{ type: 'text', text: 'local fixture returned ' + nonce }],
    };
  else if (rpc === 'resources/list') result = { resources: [] };
  else if (rpc === 'prompts/list') result = { prompts: [] };
  else if (rpc === 'resources/templates/list') result = { resourceTemplates: [] };
  else if (rpc !== 'ping')
    return send({
      jsonrpc: '2.0',
      id: b.id,
      error: { code: -32601, message: 'not supported' },
    });
  const response = { jsonrpc: '2.0', id: b.id, result };
  if (path.endsWith('/other')) return sse([response]);
  return send(response);
}

function requestTool({ path, tag, b, id, tool, callId, sse }) {
  const selected = tag.includes('dual') ? 'other' : 'demo';
  if (path.includes(':streamGenerateContent')) {
    const eager = tag.includes('eager');
    const fn = eager
      ? {
          name: 'mcp_' + selected + '_' + tool,
          args: { toolSummary: 'local fixture check' },
        }
      : {
          name: 'call_mcp_tool',
          args: { ServerName: selected, ToolName: tool, Arguments: {} },
        };
    return sse([
      {
        candidates: [
          {
            content: {
              role: 'model',
              parts: [
                {
                  functionCall: fn,
                  thoughtSignature: Buffer.from('localfixture').toString('base64'),
                },
              ],
            },
            finishReason: 'STOP',
            index: 0,
          },
        ],
        usageMetadata: {
          promptTokenCount: 122,
          candidatesTokenCount: 1,
          totalTokenCount: 123,
        },
        modelVersion: 'gemini-3.1-pro-preview',
        responseId: 'resp_' + id,
      },
    ]);
  }
  if (path.endsWith('/messages')) {
    const msg = message(id, b.model);
    const search = tag.includes('find');
    const cf = {
      type: 'tool_use',
      id: callId,
      name: search ? 'ToolSearch' : 'mcp__' + selected + '__' + tool,
      input: {},
    };
    const input = search ? { query: 'select:mcp__demo__' + tool } : {};
    return sse([
      { type: 'message_start', message: msg },
      { type: 'content_block_start', index: 0, content_block: cf },
      {
        type: 'content_block_delta',
        index: 0,
        delta: {
          type: 'input_json_delta',
          partial_json: JSON.stringify(input),
        },
      },
      { type: 'content_block_stop', index: 0 },
      {
        type: 'message_delta',
        delta: { stop_reason: 'tool_use', stop_sequence: null },
        usage: { output_tokens: 2 },
      },
      { type: 'message_stop' },
    ]);
  }
  if (path.endsWith('/responses')) {
    const item = {
      type: 'function_call',
      namespace: 'mcp__' + selected,
      name: tool,
      arguments: '{}',
      call_id: callId,
      id: 'fc_' + id,
      status: 'completed',
    };
    const resp = response(id, b.model, item);
    return sse(
      [
        {
          type: 'response.created',
          response: { ...resp, status: 'in_progress', output: [] },
        },
        {
          type: 'response.output_item.added',
          output_index: 0,
          item: { ...item, status: 'in_progress', arguments: '' },
        },
        {
          type: 'response.function_call_arguments.delta',
          item_id: item.id,
          output_index: 0,
          delta: '{}',
        },
        { type: 'response.output_item.done', output_index: 0, item },
        { type: 'response.completed', response: resp },
      ].map((x, i) => ({ ...x, sequence_number: i }))
    );
  }
  if (path.endsWith('/chat/completions')) {
    const name = (tag.startsWith('pi_') ? 'mcp__' + selected + '__' : selected + '-') + tool;
    const m = chatChunk(id, b.model);
    return sse([
      {
        ...m,
        choices: [
          {
            index: 0,
            delta: {
              role: 'assistant',
              content: null,
              tool_calls: [
                {
                  id: callId,
                  index: 0,
                  type: 'function',
                  function: { name, arguments: '{}' },
                },
              ],
            },
            finish_reason: null,
          },
        ],
      },
      {
        ...m,
        choices: [{ index: 0, delta: {}, finish_reason: 'tool_calls' }],
        usage: {
          prompt_tokens: 212,
          completion_tokens: 1,
          total_tokens: 213,
        },
      },
      '[DONE]',
    ]);
  }
}

const server = http.createServer(async (req, res) => {
  let chunks = [];
  for await (const c of req) chunks.push(c);
  let raw = Buffer.concat(chunks);
  if (req.headers['content-encoding'] === 'gzip') raw = require('zlib').gunzipSync(raw);
  if (req.headers['content-encoding'] === 'zstd') raw = require('zlib').zstdDecompressSync(raw);
  let b = {};
  try {
    b = JSON.parse(raw);
  } catch {}
  const path = req.url.split('?')[0],
    tag = path.split('/')[1].replace(/[^a-zA-Z0-9_-]/g, ''),
    id = ++seq;
  const send = (data, code = 200, type = 'application/json') => {
    res.writeHead(code, { 'Content-Type': type });
    res.end(typeof data === 'string' ? data : JSON.stringify(data));
  };
  const sse = (data) =>
    send(
      data
        .map((x) =>
          typeof x === 'string'
            ? 'data: ' + x + '\n\n'
            : (x.type ? 'event: ' + x.type + '\n' : '') + 'data: ' + JSON.stringify(x) + '\n\n'
        )
        .join(''),
      200,
      'text/event-stream'
    );
  if (path.endsWith('/token')) {
    const request = new URLSearchParams(raw.toString());
    if (request.get('grant_type') !== 'refresh_token' || request.get('refresh_token') !== 'oldref')
      return send({ error: 'invalid_grant' }, 400);
    append(tag, { refresh: true });
    return send({
      access_token: 'labtoken',
      refresh_token: 'updatedref',
      token_type: 'Bearer',
      expires_in: 300,
    });
  }
  if (path.endsWith('/mcp') || path.endsWith('/other')) {
    return handleMcp({ req, path, tag, b, send, sse });
  }
  append(tag, {
    path,
    method: req.method,
    model: b.model,
    stream: b.stream,
    tools: b.tools?.length,
  });
  write(tag + '-' + stamp + '-' + id, b);
  const narrowed =
    (tag.endsWith('wide') || tag === 'agy_all') && fs.existsSync('capture/' + tag + '.add');
  const calling = narrowed || tag.includes('invoke') || tag.includes('omit');
  const tool =
    narrowed || tag.includes('omit') || tag.includes('dual') ? 'archive_card' : 'read_card';
  const callId = 'call_' + id;
  if (calling && !fs.existsSync('capture/' + tag + '.issued') && b.tools?.length) {
    fs.writeFileSync('capture/' + tag + '.issued', '1');
    return requestTool({ path, tag, b, id, tool, callId, sse });
  }
  if (path.includes(':streamGenerateContent'))
    return sse([
      {
        candidates: [
          {
            content: { role: 'model', parts: [{ text: 'OK' }] },
            index: 0,
            finishReason: 'STOP',
          },
        ],
        usageMetadata: {
          promptTokenCount: 122,
          candidatesTokenCount: 1,
          totalTokenCount: 123,
        },
        modelVersion: 'gemini-3.1-pro-preview',
        responseId: 'resp_' + id,
      },
    ]);
  if (path.endsWith('/models'))
    return send({
      data: [{ id: 'gpt-4o', object: 'model' }],
      object: 'list',
      models: [],
    });
  if (path.endsWith('/count_tokens')) return send({ input_tokens: 112 });
  if (path.endsWith('/messages')) {
    const msg = message(id, b.model);
    if (!b.stream)
      return send({
        ...msg,
        stop_reason: 'end_turn',
        content: [{ type: 'text', text: 'OK' }],
      });
    return sse([
      { type: 'message_start', message: msg },
      {
        type: 'content_block_start',
        index: 0,
        content_block: { type: 'text', text: '' },
      },
      {
        type: 'content_block_delta',
        index: 0,
        delta: { type: 'text_delta', text: 'OK' },
      },
      { type: 'content_block_stop', index: 0 },
      {
        type: 'message_delta',
        delta: { stop_reason: 'end_turn', stop_sequence: null },
        usage: { output_tokens: 1 },
      },
      { type: 'message_stop' },
    ]);
  }
  if (path.endsWith('/responses')) {
    const mid = 'msg_' + id;
    const msg = {
      type: 'message',
      id: mid,
      role: 'assistant',
      status: 'completed',
      content: [{ type: 'output_text', text: 'OK', annotations: [] }],
    };
    const resp = response(id, b.model, msg);
    return sse(
      [
        {
          type: 'response.created',
          response: { ...resp, status: 'in_progress', output: [] },
        },
        {
          type: 'response.output_item.added',
          output_index: 0,
          item: { ...msg, status: 'in_progress', content: [] },
        },
        {
          type: 'response.content_part.added',
          item_id: mid,
          output_index: 0,
          content_index: 0,
          part: { type: 'output_text', text: '', annotations: [] },
        },
        {
          type: 'response.output_text.delta',
          item_id: mid,
          output_index: 0,
          content_index: 0,
          delta: 'OK',
        },
        { type: 'response.output_item.done', output_index: 0, item: msg },
        { type: 'response.completed', response: resp },
      ].map((x, i) => ({ ...x, sequence_number: i }))
    );
  }
  if (path.endsWith('/chat/completions')) {
    const m = chatChunk(id, b.model);
    if (!b.stream)
      return send({
        ...m,
        object: 'chat.completion',
        choices: [
          {
            index: 0,
            message: { role: 'assistant', content: 'OK' },
            finish_reason: 'stop',
          },
        ],
      });
    return sse([
      {
        ...m,
        choices: [
          {
            index: 0,
            delta: { role: 'assistant', content: 'OK' },
            finish_reason: null,
          },
        ],
      },
      {
        ...m,
        choices: [{ index: 0, delta: {}, finish_reason: 'stop' }],
        usage: { prompt_tokens: 212, completion_tokens: 1, total_tokens: 213 },
      },
      '[DONE]',
    ]);
  }
  send({}, 404);
});
// A loopback proxy translates a synthetic run handle. The upstream bearer
// exists only inside this fixture. All containers run with networking disabled.
const upstream = require('crypto').randomUUID();
const gateway = http.createServer((req, res) => {
  const headers = { ...req.headers };
  const path = req.url.split('?')[0];
  if (/\/(mcp|other)$/.test(path)) {
    // Record contact before authentication so a rejected request still counts.
    const tag = path.split('/')[1].replace(/[^a-zA-Z0-9_-]/g, '');
    append(tag, { endpoint: path.split('/').pop() });
    if (headers.authorization !== 'Bearer labtoken') {
      res.writeHead(401).end();
      return;
    }
    headers.authorization = 'Bearer ' + upstream;
  }
  const outgoing = http.request(
    { host: '127.0.0.1', port: 9422, method: req.method, path: req.url, headers },
    (reply) => {
      res.writeHead(reply.statusCode, reply.headers);
      reply.pipe(res);
    }
  );
  outgoing.on('error', () => res.writeHead(502).end());
  req.pipe(outgoing);
});
server.listen(9422, '127.0.0.1', () => gateway.listen(9421, '127.0.0.1'));
