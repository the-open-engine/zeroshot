import {
  createContext,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import { ChevronRight, Search, X } from 'lucide-react';
import type { Invocation } from './run-history';
import { Prose } from './Prose';
import {
  filterItems,
  isProblem,
  itemText,
  matchCount,
  matchSpans,
  readTranscript,
  shortPath,
  shownInput,
  toolOutcome,
  workspaceRoots,
  type ToolItem,
  type TranscriptFilter,
  type TranscriptItem,
} from './transcript-model';
import {
  atTranscriptBottom,
  transcriptRange,
  TRANSCRIPT_PAGE_SIZE,
  type TranscriptWindow,
} from './transcript-window';

/** A search the page around a transcript is running, which every transcript on it joins. */
export const TranscriptSearch = createContext('');

const FILTERS: { id: TranscriptFilter; label: string }[] = [
  { id: 'all', label: 'All' },
  { id: 'messages', label: 'Messages' },
  { id: 'actions', label: 'Actions' },
  { id: 'problems', label: 'Problems' },
];

/**
 * What a step printed while it worked, as a reader follows it: what the agent said, and each thing
 * it did on one line with its result behind it. Bookkeeping stays out of the way until asked for,
 * and a search looks through all of it.
 */
export function Transcript({
  logs,
  title = 'Transcript',
  follow = false,
  onReadingChange,
  titled = true,
}: {
  logs: Invocation['logs'];
  title?: string;
  follow?: boolean;
  onReadingChange?: (reading: boolean) => void;
  /** False inside a section that already names it; the title still labels the entries. */
  titled?: boolean;
}) {
  const pageQuery = useContext(TranscriptSearch);
  const [ownQuery, setOwnQuery] = useState<string>();
  // The page's search fills the field until the reader types here or clears it; a new search of
  // the page fills it again.
  useEffect(() => setOwnQuery(undefined), [pageQuery]);
  const query = ownQuery ?? pageQuery;
  const [filter, setFilter] = useState<TranscriptFilter>('all');
  const [background, setBackground] = useState(false);
  const [window, setWindow] = useState<TranscriptWindow>({
    start: 0,
    count: TRANSCRIPT_PAGE_SIZE,
    atBottom: true,
  });
  const scrollBox = useRef<HTMLDivElement>(null);
  const items = useMemo(() => readTranscript(logs), [logs]);
  const roots = useMemo(() => workspaceRoots(items), [items]);
  const counts = useMemo(
    () => ({
      messages: items.filter((item) => item.kind === 'message').length,
      actions: items.filter((item) => item.kind === 'tool').length,
      problems: items.filter(isProblem).length,
      background: items.filter((item) => item.kind === 'note' && item.background).length,
    }),
    [items]
  );
  // With nothing but bookkeeping recorded (the run's own log), bookkeeping is the transcript.
  const onlyBackground = counts.background === items.length;
  const filtered = useMemo(
    () => filterItems(items, { filter, query, background: background || onlyBackground, roots }),
    [items, filter, query, background, onlyBackground, roots]
  );
  const matches = useMemo(
    () => filtered.reduce((sum, item) => sum + matchCount(itemText(item, roots), query), 0),
    [filtered, query, roots]
  );
  const { start, end } = transcriptRange(filtered.length, window, follow);
  const lastKey = filtered.at(-1)?.key;
  const lastLog = logs.at(-1)?.index;
  useEffect(() => onReadingChange?.(!window.atBottom), [window.atBottom, onReadingChange]);

  useLayoutEffect(() => {
    // Remember a clamped window after seeking backward, including an empty prefix.
    setWindow((current) => (current.start === start ? current : { ...current, start }));
    if (follow && window.atBottom && scrollBox.current) {
      scrollBox.current.scrollTop = scrollBox.current.scrollHeight;
    }
  }, [follow, window.atBottom, start, end, lastKey, lastLog, filter, query]);

  // A search is read from its first match down, not from the end where a live step is followed.
  useLayoutEffect(() => {
    if (!query.trim()) return;
    setWindow((current) => ({ ...current, start: 0, atBottom: false }));
    if (scrollBox.current) scrollBox.current.scrollTop = 0;
  }, [query]);

  const pin = () => setWindow((current) => ({ ...current, start, atBottom: false }));
  const rewind = () =>
    setWindow((current) => ({ ...current, start: 0, count: TRANSCRIPT_PAGE_SIZE }));
  const searching = query.trim().length > 0;
  const searchable = items.length > 3 || searching;
  const filters = FILTERS.filter(
    (entry) => entry.id === 'all' || counts[entry.id as 'messages' | 'actions' | 'problems'] > 0
  );
  const hiddenBackground = !searching && !background && !onlyBackground ? counts.background : 0;

  return (
    <section className={`history-transcript ${titled ? '' : 'untitled'}`}>
      {titled && (
        <div className="transcript-heading">
          <h3>
            {title} <span>{logs.length}</span>
          </h3>
        </div>
      )}
      {searchable && (
        <div className="transcript-tools">
          <label className="transcript-search">
            <Search size={14} aria-hidden="true" />
            <input
              type="search"
              aria-label={`Search ${title.toLowerCase()}`}
              placeholder="Search"
              value={query}
              onChange={(event) => {
                setOwnQuery(event.target.value);
                rewind();
              }}
              onKeyDown={(event) => {
                if (event.key === 'Escape' && query) {
                  event.stopPropagation();
                  setOwnQuery('');
                }
              }}
            />
            {searching && (
              <>
                <span className="transcript-matches" role="status">
                  {matches ? `${matches} ${matches === 1 ? 'match' : 'matches'}` : 'No matches'}
                </span>
                <button
                  type="button"
                  className="icon-button"
                  aria-label="Clear search"
                  title="Clear search"
                  onClick={() => setOwnQuery('')}
                >
                  <X size={14} />
                </button>
              </>
            )}
          </label>
          {!searching && filters.length > 2 && (
            <div
              className="transcript-filter"
              role="group"
              aria-label={`Show in ${title.toLowerCase()}`}
            >
              {filters.map((entry) => (
                <button
                  key={entry.id}
                  type="button"
                  aria-pressed={filter === entry.id}
                  onClick={() => {
                    setFilter(entry.id);
                    rewind();
                  }}
                >
                  {entry.label}
                  {entry.id !== 'all' && (
                    <span>{counts[entry.id as 'messages' | 'actions' | 'problems']}</span>
                  )}
                </button>
              ))}
            </div>
          )}
        </div>
      )}
      <div
        ref={scrollBox}
        className="transcript-scroll"
        role="region"
        aria-label={`${title} entries`}
        tabIndex={0}
        onScroll={(event) => {
          const atBottom = atTranscriptBottom(event.currentTarget);
          setWindow((current) =>
            current.atBottom === atBottom && current.start === start
              ? current
              : { ...current, start, atBottom }
          );
        }}
      >
        {start > 0 && (
          <button
            className="text-button history-more"
            onClick={() =>
              setWindow((current) => ({
                start: Math.max(0, start - TRANSCRIPT_PAGE_SIZE),
                count: current.count + Math.min(start, TRANSCRIPT_PAGE_SIZE),
                atBottom: false,
              }))
            }
          >
            Show earlier entries ({start})
          </button>
        )}
        {!filtered.length && (
          <p className="history-muted">
            {searching
              ? `Nothing in this ${title.toLowerCase()} matches “${query.trim()}”.`
              : filter === 'all'
                ? 'No output recorded at this point.'
                : `No ${filter} recorded at this point.`}
          </p>
        )}
        {filtered.slice(start, end).map((item) => (
          <Entry key={item.key} item={item} query={query} roots={roots} read={pin} />
        ))}
        {filtered.length > end && (
          <button
            className="text-button history-more"
            onClick={() =>
              setWindow((current) => ({
                start,
                count: current.count + TRANSCRIPT_PAGE_SIZE,
                atBottom: false,
              }))
            }
          >
            Show more entries ({filtered.length - end})
          </button>
        )}
      </div>
      {(hiddenBackground > 0 || (background && counts.background > 0 && !onlyBackground)) &&
        !searching && (
          <button
            type="button"
            className="text-button transcript-background"
            title="Session start, rate-limit notices and the result the step handed back"
            aria-pressed={background}
            onClick={() => setBackground(!background)}
          >
            {background
              ? 'Hide routine lines'
              : `Show ${hiddenBackground} routine ${hiddenBackground === 1 ? 'line' : 'lines'}`}
          </button>
        )}
    </section>
  );
}

function clock(timestamp?: number) {
  return timestamp === undefined
    ? undefined
    : new Date(timestamp).toLocaleTimeString(undefined, {
        hour: '2-digit',
        minute: '2-digit',
        second: '2-digit',
      });
}

function Entry({
  item,
  query,
  roots,
  read,
}: {
  item: TranscriptItem;
  query: string;
  roots: readonly string[];
  read: () => void;
}) {
  if (item.kind === 'tool')
    return <ToolEntry item={item} query={query} roots={roots} read={read} />;
  const time = clock(item.timestamp);
  if (item.kind === 'message')
    return (
      <article className="transcript-entry entry-message stream-output">
        <div className="transcript-said">
          {matchCount(item.text, query) > 0 ? (
            <p className="transcript-plain">
              <Marked text={item.text} query={query} />
            </p>
          ) : (
            <Prose text={item.text} />
          )}
        </div>
        {time && <time>{time}</time>}
      </article>
    );
  if (item.kind === 'thinking')
    return (
      <article className="transcript-entry entry-thinking">
        <div className="transcript-said">
          <span className="transcript-label">Thinking</span>
          <p className="transcript-plain">
            <Marked text={item.text} query={query} />
          </p>
        </div>
        {time && <time>{time}</time>}
      </article>
    );
  return (
    <article
      className={`transcript-entry entry-note ${item.level === 'error' ? 'stream-error' : 'stream-system'}`}
    >
      <LongText text={item.text} query={query} read={read} />
      {time && <time>{time}</time>}
    </article>
  );
}

function ToolEntry({
  item,
  query,
  roots,
  read,
}: {
  item: ToolItem;
  query: string;
  roots: readonly string[];
  read: () => void;
}) {
  const subject = item.command ? item.subject : shortPath(item.subject, roots);
  // A match the one-line summary does not show is inside the call: open it.
  const hiddenMatch =
    matchCount(itemText(item, roots), query) > matchCount(firstLineOf(subject), query);
  const [chosen, setChosen] = useState<boolean>();
  // A new search opens the calls it matches inside, also one the reader closed before.
  useEffect(() => setChosen(undefined), [query]);
  const open = chosen ?? hiddenMatch;
  const outcome = toolOutcome(item);
  const seconds =
    item.timestamp !== undefined && item.endTimestamp !== undefined
      ? Math.round((item.endTimestamp - item.timestamp) / 1000)
      : undefined;
  const multiline = subject.includes('\n') || subject.length > 110;
  return (
    <article className={`transcript-entry entry-tool state-${item.state} ${open ? 'open' : ''}`}>
      <button
        type="button"
        className="transcript-tool-head"
        aria-expanded={open}
        onClick={() => {
          read();
          setChosen(!open);
        }}
      >
        <ChevronRight className="transcript-chevron" size={13} aria-hidden="true" />
        <span className={`run-dot state-${toolDot(item)}`} aria-hidden="true" />
        <span className="transcript-tool-line">
          <span className="transcript-verb">{item.verb}</span>{' '}
          <span className={item.command ? 'transcript-command' : 'transcript-subject'}>
            <Marked text={firstLineOf(subject)} query={query} />
            {multiline && !open && ' …'}
          </span>
        </span>
        <span className="transcript-tool-meta">
          {item.state === 'failed' && <span className="transcript-failed">Failed</span>}
          {item.state === 'running' && <span>Running</span>}
          {seconds !== undefined && seconds >= 1 && <span>{seconds}s</span>}
        </span>
      </button>
      {!open && outcome && item.state !== 'running' && (
        <p className={`transcript-outcome ${item.state === 'failed' ? 'failed' : ''}`}>
          <Marked text={outcome} query={query} />
        </p>
      )}
      {open && (
        <div className="transcript-tool-body">
          {item.command
            ? multiline && (
                <Block label="Command">
                  <LongText text={subject} query={query} read={read} />
                </Block>
              )
            : item.input.trim() && (
                <Block
                  label={
                    item.verb === 'Edited' ? 'Change' : item.verb === 'Wrote' ? 'Content' : 'Input'
                  }
                >
                  <ToolInput item={item} query={query} read={read} />
                </Block>
              )}
          {item.output !== undefined && (
            <Block label={item.command ? 'Output' : 'Result'}>
              {item.output.trim() ? (
                <LongText text={item.output} query={query} read={read} />
              ) : (
                <p className="history-muted">Nothing printed.</p>
              )}
            </Block>
          )}
          {item.exit !== undefined && item.exit !== 0 && (
            <p className="transcript-exit">Exit code {item.exit}</p>
          )}
        </div>
      )}
    </article>
  );
}

function toolDot(item: ToolItem) {
  return item.state === 'failed' ? 'failed' : item.state === 'running' ? 'running' : 'succeeded';
}

function firstLineOf(text: string) {
  const line = text.split('\n', 1)[0];
  return line.length > 160 ? `${line.slice(0, 160)}…` : line;
}

function Block({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="transcript-block">
      <span className="transcript-label">{label}</span>
      {children}
    </div>
  );
}

/** An edit reads as what went out and what came in; other inputs as their named values. */
function ToolInput({ item, query, read }: { item: ToolItem; query: string; read: () => void }) {
  const input = shownInput(item);
  if (input.kind === 'none') return null;
  if (input.kind === 'text') return <LongText text={input.text} query={query} read={read} />;
  if (input.kind === 'change')
    return (
      <div className="transcript-diff">
        {input.before && (
          <pre className="diff-removed">
            <Marked text={input.before} query={query} />
          </pre>
        )}
        <pre className="diff-added">
          <LongLines text={input.after} query={query} read={read} />
        </pre>
      </div>
    );
  return (
    <dl className="transcript-input">
      {input.fields.map(([name, text]) => (
        <div key={name}>
          <dt>{name.replaceAll('_', ' ')}</dt>
          <dd>
            <Marked text={text} query={query} />
          </dd>
        </div>
      ))}
    </dl>
  );
}

const PREVIEW_LINES = 14;
const PREVIEW_CHARACTERS = 1600;

/** Long text opens on its first lines; a search opens it on the lines that match instead. */
function LongText({ text, query, read }: { text: string; query: string; read: () => void }) {
  return (
    <pre>
      <LongLines text={text} query={query} read={read} />
    </pre>
  );
}

function LongLines({ text, query, read }: { text: string; query: string; read: () => void }) {
  const [expanded, setExpanded] = useState(false);
  const lines = useMemo(() => text.replace(/\n+$/, '').split('\n'), [text]);
  const long = lines.length > PREVIEW_LINES || text.length > PREVIEW_CHARACTERS;
  const searched = query.trim().length > 0;
  const toggle = (
    <button
      type="button"
      className="text-button transcript-more"
      onClick={() => {
        read();
        setExpanded(!expanded);
      }}
    >
      {expanded
        ? 'Show less'
        : `Show all ${lines.length.toLocaleString()} ${lines.length === 1 ? 'line' : 'lines'}`}
    </button>
  );
  if (!long || expanded)
    return (
      <>
        <Marked text={lines.join('\n')} query={query} />
        {long && toggle}
      </>
    );
  if (searched) {
    // Only the matching lines, each with the line before and after it.
    const keep = new Set<number>();
    lines.forEach((line, index) => {
      if (matchCount(line, query) > 0)
        for (const near of [index - 1, index, index + 1])
          if (near >= 0 && near < lines.length) keep.add(near);
    });
    // Every line is near a match (one long line, say): all of it is what the reader asked for.
    if (keep.size === lines.length) return <Marked text={lines.join('\n')} query={query} />;
    if (keep.size) {
      const shown = [...keep].sort((a, b) => a - b);
      return (
        <>
          {shown.map((index, position) => (
            <span key={index}>
              {position > 0 && shown[position - 1] !== index - 1 && (
                <span className="transcript-gap">{'⋯\n'}</span>
              )}
              <Marked text={`${lines[index]}\n`} query={query} />
            </span>
          ))}
          {toggle}
        </>
      );
    }
  }
  const preview = lines
    .slice(0, PREVIEW_LINES - 4)
    .join('\n')
    .slice(0, PREVIEW_CHARACTERS);
  return (
    <>
      <Marked text={preview} query={query} />
      {'\n…\n'}
      {toggle}
    </>
  );
}

/** Text with every occurrence of the search marked. Recorded text is never read as HTML. */
export function Marked({ text, query }: { text: string; query: string }) {
  const spans = matchSpans(text, query);
  if (!spans.length) return <>{text}</>;
  const parts: ReactNode[] = [];
  let from = 0;
  for (const [start, end] of spans) {
    if (start > from) parts.push(text.slice(from, start));
    parts.push(<mark key={start}>{text.slice(start, end)}</mark>);
    from = end;
  }
  parts.push(text.slice(from));
  return <>{parts}</>;
}
