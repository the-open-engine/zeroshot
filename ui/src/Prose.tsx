import type { ReactNode } from 'react';

/**
 * Recorded prose, read the way its author wrote it: headings, lists, bold and code spans from the
 * Markdown agents commonly return. Everything is built as React text nodes, so recorded strings
 * are never interpreted as HTML and links are never made clickable.
 */
export function Prose({ text }: { text: string }) {
  return <div className="prose">{blocks(text)}</div>;
}

type Block =
  | { kind: 'heading'; text: string }
  | { kind: 'paragraph'; lines: string[] }
  | { kind: 'list'; ordered: boolean; items: string[] }
  | { kind: 'code'; lines: string[] };

const bullet = /^\s*[-*•]\s+(.*)$/;
const numbered = /^\s*\d+[.)]\s+(.*)$/;

function blocks(text: string): ReactNode[] {
  const parsed: Block[] = [];
  let fence: string[] | undefined;
  for (const line of text.replace(/\r\n?/g, '\n').split('\n')) {
    if (/^\s*```/.test(line)) {
      if (fence) parsed.push({ kind: 'code', lines: fence });
      fence = fence ? undefined : [];
      continue;
    }
    if (fence) {
      fence.push(line);
      continue;
    }
    const last = parsed.at(-1);
    const heading = /^\s{0,3}#{1,6}\s+(.*)$/.exec(line);
    const item = bullet.exec(line) ?? numbered.exec(line);
    if (!line.trim()) parsed.push({ kind: 'paragraph', lines: [] });
    else if (heading) parsed.push({ kind: 'heading', text: heading[1] });
    else if (item) {
      const ordered = !bullet.test(line);
      if (last?.kind === 'list' && last.ordered === ordered) last.items.push(item[1]);
      else parsed.push({ kind: 'list', ordered, items: [item[1]] });
    } else if (last?.kind === 'list' && /^\s+\S/.test(line))
      // A wrapped line continues the item above it.
      last.items[last.items.length - 1] += ` ${line.trim()}`;
    else if (last?.kind === 'paragraph') last.lines.push(line);
    else parsed.push({ kind: 'paragraph', lines: [line] });
  }
  if (fence) parsed.push({ kind: 'code', lines: fence });
  return parsed
    .filter((block) => block.kind !== 'paragraph' || block.lines.length > 0)
    .map((block, index) => {
      if (block.kind === 'heading') return <h4 key={index}>{inline(block.text)}</h4>;
      if (block.kind === 'code') return <pre key={index}>{block.lines.join('\n')}</pre>;
      if (block.kind === 'list') {
        const List = block.ordered ? 'ol' : 'ul';
        return (
          <List key={index}>
            {block.items.map((item, position) => (
              <li key={position}>{inline(item)}</li>
            ))}
          </List>
        );
      }
      return paragraph(block.lines, index);
    });
}

// A name, a colon, then a space or nothing: `https://…` and `localhost:8080` stay text.
const field = /^([A-Za-z][A-Za-z0-9_]*):(?:\s+(.*))?$/;

/** Lines of `name: value` in a row read as a small table of facts; the rest stays a paragraph. */
function paragraph(lines: string[], key: number): ReactNode {
  const parts: ReactNode[] = [];
  let text: string[] = [];
  let facts: RegExpExecArray[] = [];
  const flush = () => {
    if (facts.length === 1) text.push(facts[0][0]);
    if (text.length) parts.push(<p key={parts.length}>{inline(text.join('\n'))}</p>);
    if (facts.length > 1)
      parts.push(
        <dl key={parts.length}>
          {facts.map((fact, index) => (
            <div key={index}>
              <dt>{fact[1]}</dt>
              <dd>{fact[2] ? inline(fact[2]) : <span className="prose-none">none</span>}</dd>
            </div>
          ))}
        </dl>
      );
    text = [];
    facts = [];
  };
  for (const line of lines) {
    const fact = field.exec(line);
    if (fact) {
      if (text.length && !facts.length) flush();
      facts.push(fact);
    } else {
      if (facts.length) flush();
      text.push(line);
    }
  }
  flush();
  return (
    <div key={key} className="prose-part">
      {parts}
    </div>
  );
}

/** Bold first, then code spans inside and around it; anything unmatched stays literal text. */
function inline(text: string): ReactNode[] {
  return text
    .split(/(\*\*[^*\n]+\*\*)/g)
    .flatMap((part, index) =>
      part.length > 4 && part.startsWith('**') && part.endsWith('**')
        ? [<strong key={index}>{code(part.slice(2, -2), `${index}`)}</strong>]
        : code(part, `${index}`)
    );
}

function code(text: string, key: string): ReactNode[] {
  return text
    .split(/(`[^`\n]+`)/g)
    .map((part, index) =>
      part.length > 2 && part.startsWith('`') && part.endsWith('`') ? (
        <code key={`${key}:${index}`}>{part.slice(1, -1)}</code>
      ) : (
        part
      )
    );
}

/** One line of plain words from recorded prose, for a row that shows only its start. */
export function plainLine(text: string): string {
  return text
    .replace(/```[\s\S]*?```/g, ' ')
    .replace(/^\s{0,3}#{1,6}\s+/gm, '')
    .replace(/\*\*([^*\n]+)\*\*/g, '$1')
    .replace(/`([^`\n]+)`/g, '$1')
    .replace(/\s+/g, ' ')
    .trim();
}

/** A record's first sentence-like text, which usually says what it is about. */
export function firstProse(value: unknown): string | undefined {
  if (typeof value === 'string') return value.trim() || undefined;
  if (value && typeof value === 'object' && !Array.isArray(value))
    return Object.values(value).find(
      (field): field is string => typeof field === 'string' && /\s/.test(field.trim())
    );
  return undefined;
}

/**
 * A step's recorded result when it was printed as one JSON line: what it said, and what it
 * decided. Anything that is not such a record is returned as it was written.
 */
export function readRecordedResult(text: string): {
  message: string;
  decisions: string[];
  /** The decisions under the names the step gave them. */
  signals: Record<string, string>;
} {
  const trimmed = text.trim();
  if (trimmed.startsWith('{') && trimmed.endsWith('}')) {
    try {
      const record = JSON.parse(trimmed) as {
        diagnostic?: unknown;
        output?: unknown;
        signals?: unknown;
      };
      const message = firstProse(record.diagnostic) ?? firstProse(record.output);
      const signals = Object.fromEntries(
        Object.entries(
          record.signals && typeof record.signals === 'object' ? record.signals : {}
        ).filter((signal): signal is [string, string] => typeof signal[1] === 'string')
      );
      if (message) return { message, decisions: Object.values(signals), signals };
    } catch {
      // Not a recorded result; shown as written.
    }
  }
  return { message: text, decisions: [], signals: {} };
}
