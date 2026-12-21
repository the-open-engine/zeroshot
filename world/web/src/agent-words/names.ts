/**
 * The one owner of how an agent's file, title and short spans read, for its map pill, its tooltip and the inspector:
 * `auth.ts`, `Refactor inspector`, `14m`.
 */
import type { ExternalAgent } from '../factory-types.js';
import { parseTsMs } from '../time.js';
import { baseName } from '../village-grouping.js';

const COMPACT_PREFIX_RE = /^(?:[•·]\s*)?context compacted(?:\s*[•·]\s*\d+\s*[smhd]?)?\s*(?:[—–:\-•·]\s*)?/i;
const LEADING_BULLET_RE = /^[•·]+\s*/;
const FILE_TOKEN_RE = /(?:^|[\s:])(\/?(?:[\w.@~-]+\/)*[\w.@-]+\.[a-z0-9]{1,8})(?=$|\s|["'`),:;])/i;

/** The session's own title without compaction banners and bullet noise, or `fallback` when nothing else is left. */
export function cleanAgentTitle(raw?: string | null, fallback = 'Agent') {
  const base = String(raw || '').replace(/\s+/g, ' ').trim();
  return base.replace(COMPACT_PREFIX_RE, '').replace(LEADING_BULLET_RE, '').trim() || fallback;
}

/** The file it works on, by name only: its published file, else the first path in its action. */
export function agentFileName(a: Pick<ExternalAgent, 'file' | 'action'>, filePath?: string) {
  return pathName(filePath || a.file || a.action?.match(FILE_TOKEN_RE)?.[1]);
}

/** A path's last component, for either slash. */
export function pathName(path?: string | null) {
  return baseName(String(path || '').trim().replace(/\\/g, '/').replace(/\/+$/, ''));
}

/** `14m`, `2h`, `3d`: the one short span format for pills, tooltips and the inspector. */
export function shortSpan(mins: number) {
  if (mins < 60) return `${mins}m`;
  if (mins < 2880) return `${Math.round(mins / 60)}h`;
  return `${Math.round(mins / 1440)}d`;
}

/** Whole minutes from `iso` to `nowMs`, or null without a timestamp. */
export function minutesSince(iso: string | null | undefined, nowMs: number) {
  const at = parseTsMs(iso);
  return at == null ? null : Math.max(0, Math.round((nowMs - at) / 60_000));
}

/** Compact non-wrapping age: `now`, `20m`, `2h`, `3d`; empty without a timestamp. */
export function shortAgo(iso: string | null | undefined, nowMs: number) {
  const mins = minutesSince(iso, nowMs);
  if (mins == null) return '';
  return mins < 1 ? 'now' : shortSpan(mins);
}

/** `running tests` becomes `Running tests`. */
export const capital = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);
