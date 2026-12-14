/** Pure timestamp parsing, date/clock formatting, and view-epoch-aware relative durations. */
import type { CrewMember } from './activity-types.js';

export function parseTsMs(val: string | number | null | undefined) {
  if (val == null || val === '') return null;
  if (typeof val === 'number') return isFinite(val) ? (val < 1e12 ? val * 1000 : val) : null;
  const ms = Date.parse(val);
  return isFinite(ms) ? ms : null;
}

export function fmtDate(ms: number) {
  return new Date(ms).toLocaleDateString([], { month: 'short', day: 'numeric', year: 'numeric' });
}

export function fmtDateShort(ms: number) {
  return new Date(ms).toLocaleDateString([], { month: 'short', day: 'numeric' });
}

export function fmtClockSec(ms: number) {
  const s = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
}

export function fmtIsoDay(ms: number) {
  const d = new Date(ms);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
}

export function fmtEpochLabel(ep: number, span: { minT: number, maxT: number } | null) {
  const d = new Date(ep);
  if (span && (span.maxT - span.minT) <= 2 * 86400000) {
    const hm = `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
    const sameDay = new Date(span.minT).toDateString() === new Date(span.maxT).toDateString();
    return sameDay ? hm : `${fmtDateShort(ep)}, ${hm}`;
  }
  const sameYear = span && new Date(span.minT).getFullYear() === new Date(span.maxT).getFullYear();
  return sameYear ? fmtDateShort(ep) : fmtDate(ep);
}

export function fmtAgeDays(days: number | null) {
  if (days == null || !isFinite(days)) return '';
  if (days < 1) return 'today';
  if (days < 45) return `${Math.round(days)}d ago`;
  if (days < 365) return `${Math.round(days / 30)}mo ago`;
  return `${(days / 365).toFixed(1).replace(/\.0$/, '')}y ago`;
}

export function ago(iso: string | null | undefined, nowMs = Date.now()) {
  if (!iso) return 'never';
  const m = Math.max(0, Math.round((nowMs - Date.parse(iso)) / 60000));
  if (m < 1) return 'now';
  if (m < 60) return m + 'm ago';
  if (m < 2880) return Math.round(m / 60) + 'h ago';
  return Math.round(m / 1440) + 'd ago';
}

export function since(iso: string | null | undefined, nowMs = Date.now()) {
  if (!iso) return '0m';
  const m = Math.max(0, Math.round((nowMs - Date.parse(iso)) / 60000));
  if (m < 60) return m + 'm';
  if (m < 2880) return Math.round(m / 60) + 'h';
  return Math.round(m / 1440) + 'd';
}

export function clockShort(iso: string | number) {
  return new Date(iso).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', hour12: false });
}

export function timeOf(value: string | number) {
  return new Date(value).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false });
}

export function stationElapsed(start: string, finish: string | null | undefined, nowMs = Date.now()) {
  const endMs = finish ? Date.parse(finish) : nowMs;
  const seconds = Math.floor((endMs - Date.parse(start)) / 1000);
  if (!Number.isFinite(seconds) || seconds < 0) return '';
  if (seconds < 60) return seconds + 's';
  const minutes = Math.floor(seconds / 60);
  return minutes < 60 ? minutes + 'm' : Math.floor(minutes / 60) + 'h ' + (minutes % 60) + 'm';
}

/** Minutes since last activity relative to `nowMs` (view-epoch aware during replay). */
export function quiet(m: Pick<CrewMember, "recent" | "started" | "active">, nowMs = Date.now()) {
  const last = (m.recent || []).slice(-1)[0];
  const at = last ? last.at : m.started;
  if (!m.active || !at) return 0;
  const mins = Math.round((nowMs - Date.parse(at)) / 60000);
  return mins >= 10 ? mins : 0;
}
