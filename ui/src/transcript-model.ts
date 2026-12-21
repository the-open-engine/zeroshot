import type { Invocation } from './run-history';

/**
 * A transcript as a person reads it. The ledger keeps what an agent printed as text lines: one
 * line when a tool is called and another when it returns, the harness's own bookkeeping, and the
 * step's returned record a second time. This model joins a call with its result, names what the
 * call did, and sets bookkeeping apart, so the reading order is what the agent said and did.
 *
 * The line formats are the harness adapters' text records, not a schema. Anything this does not
 * recognise stays a plain note with its text unchanged, so nothing recorded is ever dropped.
 */
export type LogLine = Invocation['logs'][number];

export type ToolState = 'running' | 'done' | 'failed';

export type ToolItem = {
  kind: 'tool';
  key: number;
  timestamp?: number;
  /** When its result was recorded. */
  endTimestamp?: number;
  tool: string;
  state: ToolState;
  /** What the call did, as a verb: Ran, Read, Edited. */
  verb: string;
  /** What it did it to: the command, the file, the search. */
  subject: string;
  /** The call's recorded input, as written. */
  input: string;
  /** The recorded result. Absent while the call is still running. */
  output?: string;
  /** A command's exit code, when the harness recorded one. */
  exit?: number;
  /** A command shows its subject in the monospace face. */
  command: boolean;
};

export type TranscriptItem =
  | { kind: 'message'; key: number; timestamp?: number; text: string }
  | ToolItem
  | { kind: 'thinking'; key: number; timestamp?: number; text: string }
  | {
      kind: 'note';
      key: number;
      timestamp?: number;
      text: string;
      level: 'info' | 'error';
      /**
       * Bookkeeping a reader rarely wants: versions, turn markers, rate-limit status, and the
       * step's returned record, which its Result already shows.
       */
      background: boolean;
      /** The step's returned record, as the harness logged its hand-over. */
      returned?: true;
    };

const TOOL_LINE = /^(.+?) tool (call|completed): (.*?) id=(\S*) status=([^\n]*)(?:\n([\s\S]*))?$/;
const EXIT = /\bexit=(-?\d+)\b/;

const BACKGROUND = [
  /^[A-Za-z][A-Za-z ]* version: /,
  /^[A-Za-z]+ rate limit: status=allowed\b/,
  /^[A-Za-z]+ turn (started|completed)$/,
  /^[A-Za-z]+ session(?: id)?: /,
  /^Creating workspace checkpoint$/,
  /^Workspace checkpoint capture completed$/,
  /^Preparing execution environment$/,
];

/** The tool a harness uses to hand back the step's structured result. */
const RESULT_TOOLS = new Set(['StructuredOutput', 'structured_output']);

/**
 * The step handing back its result, as a reader would say it: each returned field on a line of
 * its own instead of the harness's call line with the record as escaped JSON behind it.
 */
function returnedText(phase: string, payload: string): string {
  if (phase !== 'call') return 'The result was recorded.';
  let record: unknown;
  try {
    record = JSON.parse(payload);
  } catch {
    return `Handed back its result\n${payload}`.trim();
  }
  // Claude Code wraps the record in a single "response" field.
  const fields = Object.entries(record && typeof record === 'object' ? record : {});
  const [only] = fields;
  const value =
    fields.length === 1 && only[0] === 'response' && only[1] && typeof only[1] === 'object'
      ? only[1]
      : record;
  if (!value || typeof value !== 'object' || Array.isArray(value))
    return `Handed back its result\n${typeof value === 'string' ? value : payload}`.trim();
  return [
    'Handed back its result',
    ...Object.entries(value).map(
      ([name, field]) => `${name}: ${typeof field === 'string' ? field : JSON.stringify(field)}`
    ),
  ].join('\n');
}

export function transcriptItems(logs: readonly LogLine[]): TranscriptItem[] {
  const items: TranscriptItem[] = [];
  const open = new Map<string, ToolItem>();
  for (const log of logs) {
    const base = { key: log.index, timestamp: log.timestamp };
    const background = (text = log.text): TranscriptItem => ({
      ...base,
      kind: 'note',
      level: 'info',
      background: true,
      text,
    });
    const tool = log.stream === 'output' ? null : TOOL_LINE.exec(log.text);
    if (tool) {
      const [, , phase, name, id, status, payload = ''] = tool;
      if (RESULT_TOOLS.has(name)) {
        items.push({
          ...background(returnedText(phase, payload)),
          ...(phase === 'call' ? { returned: true as const } : {}),
        } as TranscriptItem);
        continue;
      }
      const exitMatch = EXIT.exec(status);
      const exit = exitMatch ? Number(exitMatch[1]) : undefined;
      const paired = id && id !== 'unknown';
      if (phase === 'call') {
        const item: ToolItem = {
          ...base,
          kind: 'tool',
          tool: name,
          state: 'running',
          input: payload,
          ...describeTool(name, payload),
        };
        items.push(item);
        if (paired) open.set(id, item);
        continue;
      }
      const state: ToolState = failedStatus(status, exit) ? 'failed' : 'done';
      const call = paired ? open.get(id) : undefined;
      if (call) {
        call.state = state;
        call.output = payload;
        call.exit = exit;
        call.endTimestamp = log.timestamp;
        open.delete(id);
        continue;
      }
      // A result whose call was not recorded: an earlier page, or a harness that skipped it.
      items.push({
        ...base,
        kind: 'tool',
        tool: name,
        state,
        input: '',
        output: payload,
        exit,
        ...describeTool(name, ''),
      });
      continue;
    }
    if (log.stream === 'output') {
      items.push(
        isReturnedRecord(log.text) ? background() : { ...base, kind: 'message', text: log.text }
      );
      continue;
    }
    const reasoning = /^[A-Za-z]+ reasoning(?: [a-z]+)?: ([\s\S]+)$/.exec(log.text);
    if (reasoning) {
      items.push({ ...base, kind: 'thinking', text: reasoning[1] });
      continue;
    }
    items.push({
      ...base,
      kind: 'note',
      level: log.stream === 'error' ? 'error' : 'info',
      background:
        log.stream !== 'error' &&
        (BACKGROUND.some((pattern) => pattern.test(log.text)) || isReturnedRecord(log.text)),
      text: log.text,
    });
  }
  return items;
}

function failedStatus(status: string, exit: number | undefined) {
  if (exit !== undefined) return exit !== 0;
  return /^(error|failed|failure|cancelled|canceled|timeout|timed_out)\b/.test(status.trim());
}

/** The step's own returned record, printed again by the harness after its last message. */
function isReturnedRecord(text: string) {
  const trimmed = text.trimStart();
  if (!trimmed.startsWith('{')) return false;
  try {
    const value = JSON.parse(trimmed);
    return (
      !!value &&
      typeof value === 'object' &&
      ('response' in value || 'signals' in value || 'diagnostic' in value)
    );
  } catch {
    // A long record is cut in the middle by the harness, so it no longer parses.
    return /^\{"(response|diagnostic|signals)":/.test(trimmed);
  }
}

function parseInput(payload: string): Record<string, unknown> | undefined {
  const trimmed = payload.trim();
  if (!trimmed.startsWith('{')) return undefined;
  try {
    const value = JSON.parse(trimmed);
    return value && typeof value === 'object' && !Array.isArray(value) ? value : undefined;
  } catch {
    return undefined;
  }
}

const text = (value: unknown) => (typeof value === 'string' && value ? value : undefined);

/** `/bin/bash -lc 'npm test'` is the harness's wrapper; the agent ran `npm test`. */
export function unwrapShell(command: string) {
  const wrapped = /^(?:\/usr)?(?:\/bin\/)?(?:ba|z)?sh\s+-l?c\s+([\s\S]+)$/.exec(command.trim());
  if (!wrapped) return command.trim();
  const inner = wrapped[1].trim();
  const quote = inner[0];
  if ((quote === "'" || quote === '"') && inner.at(-1) === quote && inner.length > 1) {
    const body = inner.slice(1, -1);
    return quote === "'" ? body.replaceAll(`'"'"'`, "'").replaceAll(`'\\''`, "'") : body;
  }
  return inner;
}

type Described = Pick<ToolItem, 'verb' | 'subject' | 'command'>;

const VERBS: Record<string, { verb: string; keys: string[]; command?: boolean }> = {};
function verbs(names: string, verb: string, keys: string, command = false) {
  for (const name of names.split(' ')) VERBS[name] = { verb, keys: keys.split(' '), command };
}
verbs(
  'Bash bash shell run_command command_execution exec_command',
  'Ran',
  'command cmd CommandLine',
  true
);
verbs('Read read read_file view_file', 'Read', 'file_path path AbsolutePath');
verbs(
  'Edit MultiEdit edit replace_file_content NotebookEdit',
  'Edited',
  'file_path path TargetFile notebook_path'
);
verbs('Write write write_to_file create_file', 'Wrote', 'file_path path TargetFile');
verbs('Glob glob find_by_name LS list_dir', 'Listed', 'pattern path Pattern DirectoryPath');
verbs('WebFetch web_fetch read_url_content', 'Fetched', 'url Url');
verbs('WebSearch web_search search_web', 'Searched the web for', 'query');
verbs(
  'Task Agent invoke_subagent collab_tool_call',
  'Asked a helper agent',
  'description prompt Task'
);
verbs('Skill', 'Used skill', 'skill name');

function describeTool(name: string, payload: string): Described {
  const input = parseInput(payload);
  const first = (keys: readonly string[]) => {
    for (const key of keys) {
      const value = text(input?.[key]);
      if (value) return value;
    }
    return undefined;
  };
  const known = VERBS[name];
  if (known) {
    const subject = first(known.keys) ?? (input ? firstLine(payload) : payload.trim());
    return {
      verb: known.verb,
      subject: known.command ? unwrapShell(subject) : subject,
      command: !!known.command,
    };
  }
  if (['Grep', 'grep', 'grep_search'].includes(name)) {
    const where = first(['path', 'SearchPath', 'glob']);
    const pattern = first(['pattern', 'Query', 'query']) ?? firstLine(payload);
    return {
      verb: 'Searched for',
      subject: where ? `${pattern} in ${where}` : pattern,
      command: false,
    };
  }
  if (['file_change', 'apply_patch'].includes(name))
    return {
      verb: 'Changed files',
      subject: changedPaths(input) ?? firstLine(payload),
      command: false,
    };
  if (['TodoWrite', 'todo_list', 'update_plan'].includes(name))
    return { verb: 'Updated its plan', subject: '', command: false };
  return {
    verb: `Used ${toolLabel(name)}`,
    subject:
      first(['command', 'file_path', 'path', 'url', 'query', 'pattern', 'description']) ??
      firstLine(payload),
    command: false,
  };
}

function changedPaths(input: Record<string, unknown> | undefined) {
  const changes = input?.changes;
  if (!Array.isArray(changes)) return undefined;
  const paths = changes.map((change) => text((change as { path?: unknown })?.path)).filter(Boolean);
  return paths.length ? paths.join(', ') : undefined;
}

function firstLine(value: string) {
  return value.trim().split('\n', 1)[0] ?? '';
}

/** `mcp__github__create_issue` reads as "github create issue". */
function toolLabel(name: string) {
  return (
    name
      .replace(/^mcp__/, '')
      .replaceAll('__', ' ')
      .replaceAll('_', ' ')
      .trim() || 'a tool'
  );
}

/** A path inside the run's folder reads from that folder; the machine's prefix is noise. */
export function shortPath(path: string, roots: readonly string[]) {
  for (const root of roots) if (path.startsWith(`${root}/`)) return path.slice(root.length + 1);
  return path;
}

/** The folder the agent worked in, read from the absolute paths of the files it touched. */
export function workspaceRoots(items: readonly TranscriptItem[]): string[] {
  const paths = items.flatMap((item) =>
    item.kind === 'tool' && !item.command && item.subject.startsWith('/') ? [item.subject] : []
  );
  if (paths.length < 2) return [];
  let shared = paths[0].split('/').slice(0, -1);
  for (const path of paths.slice(1)) {
    const parts = path.split('/');
    let length = 0;
    while (length < shared.length && shared[length] === parts[length]) length += 1;
    shared = shared.slice(0, length);
  }
  // `/home/me` is not a workspace; a real one sits at least three folders deep.
  return shared.length > 3 ? [shared.join('/')] : [];
}

/** What a tool call left behind, in a few words: the last line a command printed, a file's size. */
export function toolOutcome(item: ToolItem): string {
  if (item.state === 'running') return 'Running';
  const output = item.output?.trim() ?? '';
  if (item.command) {
    // The last line that says something: a closing brace or a rule of dashes tells a reader nothing.
    const last =
      output
        .split('\n')
        .filter((line) => /[\p{L}\p{N}]{2}/u.test(line))
        .at(-1)
        ?.trim() ?? '';
    if (item.state === 'failed')
      return [item.exit !== undefined ? `Exit ${item.exit}` : 'Failed', last]
        .filter(Boolean)
        .join(' · ');
    return last;
  }
  if (item.state === 'failed') return firstLine(output) || 'Failed';
  if (item.verb === 'Read' && output) return `${output.split('\n').length} lines`;
  return '';
}

/** A call's input as the transcript shows it. A command's input is its subject, shown above. */
export type ShownInput =
  | { kind: 'none' }
  /** Input that is not a record of named values, as written. */
  | { kind: 'text'; text: string }
  /** An edit: what went out and what came in. A new file has only what came in. */
  | { kind: 'change'; before?: string; after: string }
  /** Each named value that holds something, as text. */
  | { kind: 'fields'; fields: [name: string, text: string][] };

export function shownInput(item: ToolItem): ShownInput {
  if (item.command || !item.input.trim()) return { kind: 'none' };
  let input: Record<string, unknown> | undefined;
  try {
    const parsed = JSON.parse(item.input);
    if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) input = parsed;
  } catch {
    /* Shown as written. */
  }
  if (!input) return { kind: 'text', text: item.input };
  const before = input.old_string,
    after = input.new_string ?? input.content;
  if (typeof after === 'string' && (typeof before === 'string' || item.verb === 'Wrote'))
    return {
      kind: 'change',
      before: typeof before === 'string' && before ? before : undefined,
      after,
    };
  return {
    kind: 'fields',
    fields: Object.entries(input)
      .filter(([, value]) => value !== undefined && value !== null && value !== '')
      .map(([name, value]) => [
        name,
        typeof value === 'string' ? value : JSON.stringify(value, null, 2),
      ]),
  };
}

/**
 * Everything a search may match in an item, as one string: the text the transcript shows for it,
 * so every match counted is one a reader can find marked. Paths read from `roots`, as shown.
 */
export function itemText(item: TranscriptItem, roots: readonly string[] = []): string {
  if (item.kind !== 'tool') return item.text;
  const input = shownInput(item);
  const shown =
    input.kind === 'text'
      ? [input.text]
      : input.kind === 'change'
        ? [input.before ?? '', input.after]
        : input.kind === 'fields'
          ? input.fields.map(([, text]) => text)
          : [];
  const subject = item.command ? item.subject : shortPath(item.subject, roots);
  // The headline shows the subject's first line; an opened command shows a long one in full.
  const command = item.command && longSubject(subject) ? [subject] : [];
  return [headline(subject), ...command, ...shown, item.output ?? ''].join('\n');
}

/** Up to this many entries holding at most this much text are read at a glance, not searched. */
const GLANCE_ENTRIES = 3;
const GLANCE_TEXT = 1200;

/** Whether a transcript holds more than a glance takes in: many entries, or a few long ones. */
export function worthSearching(items: readonly TranscriptItem[], roots: readonly string[] = []) {
  if (items.length > GLANCE_ENTRIES) return true;
  let length = 0;
  return items.some((item) => (length += itemText(item, roots).length) > GLANCE_TEXT);
}

/** A call's subject as its headline shows it: the first line, cut short. */
export function headline(subject: string) {
  const line = subject.split('\n', 1)[0];
  return line.length > 160 ? `${line.slice(0, 160)}…` : line;
}

/** A subject the headline cannot show in full. */
export const longSubject = (subject: string) => subject.includes('\n') || subject.length > 110;

const escaped = (text: string) => text.replace(/[.*+?^${}()|[\]\\/]/g, '\\$&');
let lastPattern: { query: string; pattern: RegExp } | undefined;

/**
 * Where a search occurs in a text, ignoring case, as `[start, end)` positions in that same text.
 * Counting, the transcript's marks and the record's highlights all read positions from here, so
 * they agree even where lower case changes a text's length.
 */
export function matchSpans(text: string, query: string): [start: number, end: number][] {
  const needle = query.trim();
  if (!needle || !text) return [];
  if (lastPattern?.query !== needle)
    lastPattern = { query: needle, pattern: new RegExp(escaped(needle), 'giu') };
  return Array.from(text.matchAll(lastPattern.pattern), (match) => [
    match.index,
    match.index + match[0].length,
  ]);
}

export function matchCount(haystack: string, query: string): number {
  return matchSpans(haystack, query).length;
}

export type TranscriptFilter = 'all' | 'messages' | 'actions' | 'problems';

export function isProblem(item: TranscriptItem) {
  return (
    (item.kind === 'tool' && item.state === 'failed') ||
    (item.kind === 'note' && item.level === 'error')
  );
}

export function filterItems(
  items: readonly TranscriptItem[],
  options: {
    filter: TranscriptFilter;
    query: string;
    background: boolean;
    roots?: readonly string[];
  }
): TranscriptItem[] {
  const query = options.query.trim();
  return items.filter((item) => {
    // A search looks through everything recorded, bookkeeping included.
    if (query) return matchCount(itemText(item, options.roots), query) > 0;
    if (item.kind === 'note' && item.background && !options.background) return false;
    if (options.filter === 'messages') return item.kind === 'message';
    if (options.filter === 'actions') return item.kind === 'tool';
    if (options.filter === 'problems') return isProblem(item);
    return true;
  });
}

const PRESENT: Record<string, string> = {
  Ran: 'Running',
  Read: 'Reading',
  Edited: 'Editing',
  Wrote: 'Writing',
  Listed: 'Listing',
  Fetched: 'Fetching',
  'Changed files': 'Changing files',
  'Searched for': 'Searching for',
  'Searched the web for': 'Searching the web for',
  'Asked a helper agent': 'Asking a helper agent',
  'Updated its plan': 'Updating its plan',
};

/** What a step is doing right now, read from the end of its transcript. */
export function latestActivity(logs: readonly LogLine[]): string | undefined {
  const items = transcriptItems(logs.slice(-40));
  for (let index = items.length - 1; index >= 0; index -= 1) {
    const item = items[index];
    if (item.kind === 'tool') {
      const subject = item.command ? firstLine(item.subject) : item.subject.split('/').at(-1);
      const verb =
        item.state === 'running'
          ? (PRESENT[item.verb] ?? item.verb.replace(/^Used /, 'Using '))
          : item.verb;
      return [verb, subject].filter(Boolean).join(' ');
    }
    if (item.kind === 'message' || item.kind === 'thinking') return firstLine(item.text);
    if (!item.background) return firstLine(item.text);
  }
  return undefined;
}

/** The last thing a finished step said in its own words, when it said anything. */
export function lastMessage(logs: readonly LogLine[]): string | undefined {
  const items = transcriptItems(logs.slice(-40));
  for (let index = items.length - 1; index >= 0; index -= 1) {
    const item = items[index];
    if (item.kind === 'message') return firstLine(item.text);
  }
  return undefined;
}

const read = new WeakMap<readonly LogLine[], TranscriptItem[]>();

/** One reading of a step's log, shared by its transcript, its summary and a search of the run. */
export function readTranscript(logs: readonly LogLine[]): TranscriptItem[] {
  let items = read.get(logs);
  if (!items) read.set(logs, (items = transcriptItems(logs)));
  return items;
}

/** How often a search occurs in everything a step printed. */
export function logMatches(logs: readonly LogLine[], query: string): number {
  if (!query.trim()) return 0;
  const items = readTranscript(logs);
  const roots = workspaceRoots(items);
  return items.reduce((sum, item) => sum + matchCount(itemText(item, roots), query), 0);
}

/** How often a search occurs in a recorded value: in every text and number it holds. */
export function valueMatches(value: unknown, query: string): number {
  if (value == null || !query.trim()) return 0;
  if (typeof value === 'object')
    return Object.values(value).reduce<number>((sum, field) => sum + valueMatches(field, query), 0);
  return matchCount(String(value), query);
}

/**
 * How often a search occurs in a step's whole record: what it was given, what it printed and
 * what it returned. A result the transcript already repeats is counted once, where it is read.
 * The harness logs a long result with its middle cut out, so only the matches the transcript
 * really holds are left out of the result's count.
 */
export function recordMatches(
  record: { logs: readonly LogLine[]; input?: unknown; result?: unknown },
  query: string
): number {
  if (!query.trim()) return 0;
  const repeated = readTranscript(record.logs).reduce(
    (sum, item) =>
      item.kind === 'note' && item.returned ? sum + matchCount(item.text, query) : sum,
    0
  );
  return (
    logMatches(record.logs, query) +
    valueMatches(record.input, query) +
    Math.max(0, valueMatches(record.result, query) - repeated)
  );
}

/** How often a search occurs in one attempt of a step: its record, with its result and notes. */
export const attemptMatches = (
  attempt: {
    logs: readonly LogLine[];
    input?: unknown;
    outcome?: { output?: unknown; diagnostic?: unknown };
  },
  query: string
) =>
  recordMatches(
    {
      logs: attempt.logs,
      input: attempt.input,
      result: [attempt.outcome?.output, attempt.outcome?.diagnostic],
    },
    query
  );

const plural = (count: number, one: string, many = `${one}s`) =>
  `${count} ${count === 1 ? one : many}`;

/** What a transcript holds, in a few words: "13 actions · 1 failed · 2 files edited". */
export function transcriptSummary(logs: readonly LogLine[]): string {
  const items = readTranscript(logs);
  const actions = items.filter((item) => item.kind === 'tool') as ToolItem[];
  const messages = items.filter((item) => item.kind === 'message').length;
  if (!actions.length && !messages) return plural(logs.length, 'line');
  const failed = actions.filter((item) => item.state === 'failed').length;
  const edited = editedFiles(items).length;
  return [
    actions.length ? plural(actions.length, 'action') : '',
    failed ? `${failed} failed` : '',
    edited ? `${plural(edited, 'file')} edited` : '',
    !actions.length && messages ? plural(messages, 'message') : '',
  ]
    .filter(Boolean)
    .join(' · ');
}

/** The files a step wrote through its editing tools, each once, in the order first touched. */
export function editedFiles(items: readonly TranscriptItem[]): string[] {
  const files = new Set<string>();
  for (const item of items) {
    // Only an edit that came back counts: one still running or refused changed nothing yet.
    if (item.kind !== 'tool' || item.state !== 'done') continue;
    if (item.verb === 'Edited' || item.verb === 'Wrote') files.add(item.subject);
    else if (item.verb === 'Changed files')
      for (const path of item.subject.split(', ')) if (path) files.add(path);
  }
  return [...files];
}
