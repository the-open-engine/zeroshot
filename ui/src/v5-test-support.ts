import { createHash } from 'node:crypto';
import type { HistoryEvent, HistoryPage, RunDetail } from './run-history';
import { runDetailFixture } from './test-support';

/** Fixture positions deliberately have no useful client-side ordering. */
export const position = (sequence: number, occurrence = 'initial') =>
  `r5.${sequence}.${createHash('sha256').update(occurrence).digest('hex')}`;

export function v5Detail(id = 'run/selected'): RunDetail {
  return {
    ...runDetailFixture(id),
    version: 2,
    projectionVersion: 2,
    historyRevision: 1,
    definitionId: 'd5-fixture',
    definitionPosition: position(0),
    cursor: position(0),
    observation: { state: 'active' },
    history: { initialCursor: position(0), cursor: position(0), complete: false, limitations: [] },
  };
}
export function v5Page(id: string, events: HistoryEvent[] = [], after = position(0)): HistoryPage {
  const next = events.at(-1)?.cursor ?? after;
  return {
    version: 2,
    projectionVersion: 2,
    historyRevision: 1,
    runId: id,
    definitionPosition: position(0),
    headDefinitionPosition: position(0),
    afterCursor: after,
    events,
    nextCursor: next,
    headCursor: next,
    complete: true,
    finished: true,
    control: [],
    observation: { state: 'complete' },
  };
}
export function v5Event(sequence: number, event: HistoryEvent['event']): HistoryEvent {
  return { cursor: position(sequence), definitionPosition: position(0), event };
}
