import { createContext, useContext } from 'react';
import { humanize, type AnsweredBy, type PersonRequest } from './run-history';
import type { PendingHandoff } from './run-story';
import { RequestAttachments } from './PublishedFiles';
import { RecordedValue } from './RecordedValue';
import { smallestValue } from './schema';

/** The run lists' date and time format, local time; another year is named. */
const dateTime = new Intl.DateTimeFormat(undefined, {
  month: 'short',
  day: 'numeric',
  hour: '2-digit',
  minute: '2-digit',
});
const datedYear = new Intl.DateTimeFormat(undefined, {
  year: 'numeric',
  month: 'short',
  day: 'numeric',
  hour: '2-digit',
  minute: '2-digit',
});
const relative = new Intl.RelativeTimeFormat(undefined, { numeric: 'auto' });

export function formatMoment(ms: number, now = Date.now()) {
  const date = new Date(ms);
  return (date.getFullYear() === new Date(now).getFullYear() ? dateTime : datedYear).format(date);
}

/** A coarse distance ("in 6 days", "3 hours ago") for deadlines a person reads at a glance. */
export function fromNow(ms: number, now = Date.now()) {
  const seconds = (ms - now) / 1000;
  const units: [Intl.RelativeTimeFormatUnit, number][] = [
    ['day', 86_400],
    ['hour', 3_600],
    ['minute', 60],
  ];
  for (const [unit, size] of units)
    if (Math.abs(seconds) >= size) return relative.format(Math.round(seconds / size), unit);
  return relative.format(Math.round(seconds), 'second');
}

/** How long a person took; recorded request and answer times are exact. */
export function formatWait(ms: number) {
  const minutes = Math.round(ms / 60_000);
  if (minutes < 1) return 'under a minute';
  if (minutes < 60) return `${minutes} min`;
  const hours = Math.floor(minutes / 60);
  if (hours < 48) return `${hours} h ${String(minutes % 60).padStart(2, '0')} min`;
  return `${Math.round(hours / 24)} days`;
}

/**
 * Where the run that asked stands now. A question this run never saw answered still waits only
 * while the run is suspended for it; otherwise a successor took it over, or the run moved on.
 */
export type RequestContext = {
  /** The question is unresolved at the selected position. */
  waiting: boolean;
  pendingHandoff?: PendingHandoff;
  /** This question belongs to the current part and can receive an answer. */
  answerable?: boolean;
  /** Wall clock at the head, recorded time in replay, or unknown on untimed history. */
  now?: number;
  /** The run an answer or resume continued this one in. */
  successor?: string;
};

/** One line on where a request stands: answered, expired, handed off, closed or still waiting. */
export function requestStatus(request: PersonRequest, context: RequestContext, now = context.now) {
  const { resolution, createdAt, expiresAt } = request;
  if (resolution?.kind === 'answer')
    return resolution.at !== undefined && createdAt !== undefined
      ? `Answered after ${formatWait(resolution.at - createdAt)}`
      : 'Answered';
  if (resolution?.kind === 'unavailable') return 'Historical answer unavailable';
  if (resolution?.kind === 'expiry') return `No answer before ${formatMoment(expiresAt, now)}`;
  if (context.pendingHandoff) return 'Handed off';
  if (context.successor) return 'Continuing';
  const asked = createdAt !== undefined && formatMoment(createdAt, now);
  if (!context.waiting)
    return [asked && `Asked ${asked}`, 'closed without an answer'].filter(Boolean).join(' · ');
  if (now !== undefined && now >= expiresAt)
    return `Deadline passed ${formatMoment(expiresAt, now)} · no answer recorded in this run`;
  return [
    asked && `Waiting since ${asked}`,
    now === undefined ? `expires ${formatMoment(expiresAt)}` : `expires ${fromNow(expiresAt, now)}`,
  ]
    .filter(Boolean)
    .join(' · ');
}

/** A smallest answer file: the first allowed label of each choice, and a smallest output. */
export function answerExample(request: PersonRequest): string {
  const signals = Object.fromEntries(
    Object.entries(request.signals).map(([field, labels]) => [field, labels[0]])
  );
  const output = smallestValue(request.output);
  return JSON.stringify({ signals, output: output === undefined ? {} : output });
}

export const RunsPath = createContext<string | undefined>('#runs/local');

export function Answerer({ actor }: { actor?: AnsweredBy }) {
  const path = useContext(RunsPath);
  if (!path || actor?.kind !== 'run' || !actor.id) return actor?.displayName ?? 'Answerer unknown';
  const id = encodeURIComponent(actor.id);
  return (
    <a href={`${path}/${id}`} target={path.startsWith('/') ? '_top' : undefined}>
      {actor.displayName}
    </a>
  );
}

/** The issued question and its immutable accepted answer, including its answer-time label. */
export function PersonRequestView({
  request,
  runId,
  context,
}: {
  request: PersonRequest;
  /** The paused run an answer continues, for the command hint while waiting. */
  runId: string;
  context: RequestContext;
}) {
  const answer = request.resolution?.kind === 'answer' ? request.resolution : undefined;
  const fields = Object.entries(request.signals);
  const pending = !request.resolution;
  return (
    <div className="person-request">
      <blockquote>{request.text}</blockquote>
      {request.values && Object.keys(request.values).length > 0 && (
        <div className="request-values">
          <RecordedValue value={request.values} decodeJsonStrings={false} />
        </div>
      )}
      <RequestAttachments requestId={request.id} runId={request.runId ?? runId} />
      {fields.length > 0 && (
        <div className="request-options">
          {fields.map(([field, labels]) => (
            <span key={field} className="request-field">
              {fields.length > 1 ? (
                <span className="request-field-name">{humanize(field)}</span>
              ) : (
                // A lone option such as "Answered" would otherwise read as the request's state.
                pending && <span className="request-field-name">Possible answers</span>
              )}
              {labels.map((label) => {
                const chosen = answer?.signals[field] === label;
                return (
                  <span
                    key={label}
                    className={`request-option ${chosen ? 'chosen' : ''} ${answer && !chosen ? 'passed' : ''}`}
                  >
                    {humanize(label)}
                  </span>
                );
              })}
            </span>
          ))}
        </div>
      )}
      <p className="request-status">{requestStatus(request, context)}</p>
      {(answer || request.resolution?.kind === 'unavailable') && (
        <div className="request-answer">
          <p>
            Answered by <Answerer actor={answer?.answeredBy} />
          </p>
          {answer && (
            <RecordedValue
              value={{ signals: answer.signals, output: answer.output }}
              decodeJsonStrings={false}
            />
          )}
        </div>
      )}
      {pending &&
        context.answerable &&
        context.waiting &&
        !context.successor &&
        context.now !== undefined &&
        context.now < request.expiresAt && (
          <p className="request-hint">
            Answer with{' '}
            <code>
              zeroshot answer {runId} --request-id {request.id} --input answer.json
            </code>
            , where answer.json holds for example <code>{answerExample(request)}</code>
          </p>
        )}
    </div>
  );
}
