/** Floating timeline playback capsule, scrub rail, trim handles, and options popover. */
import * as React from 'react';
import { Pause, Play } from 'lucide-react';
import { fmtEpochLabel } from '../time';
import { replayEpoch, timelineSpan } from '../timeline-state';
import type { TimelineSpan } from '../ui-types';
import type { AppState } from '../world-types';
import { Button } from '../ui/button';
import { cn } from '../ui/cn';
import { Separator } from '../ui/separator';
import { useHud } from './hud-store';
import { TimelineActivity } from './TimelineActivity';
import { TimelineOptionsMenu } from './TimelineMenu';
import { releaseLabel } from '../release-replay';

function statusInfo(state: AppState, span: TimelineSpan, minimal = false) {
  if (!minimal && (state.tlDragMode === 'in' || state.tlDragMode === 'out')) {
    const frac = state.tlDragMode === 'in' ? state.tlIn : state.tlOut;
    const boundEp = span.minT + (span.maxT - span.minT) * frac;
    return {
      title: 'Trim boundary',
      content: (
        <>
          <span className="font-medium text-[var(--muted)]">{state.tlDragMode === 'in' ? 'In' : 'Out'}</span>{' '}
          {fmtEpochLabel(boundEp, span)}
        </>
      ),
    };
  }
  const dateLabel = fmtEpochLabel(replayEpoch(state, span)!, span);
  return {
    title: minimal ? 'Jump to latest' : 'Reset range and go to the end',
    content: minimal ? (
      <span className="shrink-0 text-[min(1em,3.6vw)]">{dateLabel}</span>
    ) : (
      <>
        <span className="hidden truncate font-semibold text-[var(--accent)] sm:inline">{state.releaseReplay?.release ? `Release ${state.releaseReplay.release.latestTag}` : 'Replay'}</span>
        <span className="shrink-0">{dateLabel}</span>
      </>
    ),
  };
}

function timelineKeyPosition(key: string, pos: number) {
  if (key === 'Home') return 0;
  if (key === 'End') return 1;
  const delta: Record<string, number> = { ArrowLeft: -0.01, ArrowRight: 0.01, ArrowDown: -0.01, ArrowUp: 0.01, PageDown: -0.1, PageUp: 0.1 };
  return key in delta ? pos + delta[key] : null;
}

function TimelineSlider({ span, pos }: { span: TimelineSpan; pos: number }) {
  const { state, actions } = useHud();
  return (
      <div id="tl-slider" role="slider" tabIndex={0} aria-label="History playhead"
        aria-valuemin={0} aria-valuemax={1000} aria-valuenow={Math.round(pos * 1000)}
        aria-valuetext={fmtEpochLabel(span.minT + pos * (span.maxT - span.minT), span)}
        className="absolute inset-x-0 top-0 h-[calc(50%+8px)] rounded-sm focus-visible:outline-2 focus-visible:outline-[var(--accent)]"
        onKeyDown={ev => {
          const next = timelineKeyPosition(ev.key, pos);
          if (next == null) return;
          ev.preventDefault(); ev.stopPropagation(); actions.timelineSeek(next);
        }} />
  );
}

function TimelineScrubTrack({ span, minimal = false }: { span: TimelineSpan; minimal?: boolean }) {
  const { state, actions } = useHud();
  const pos = state.tlFrac;
  const trimmed = !minimal && (state.tlIn > 0.004 || state.tlOut < 0.996);
  const progStart = Math.min(pos, state.tlIn);
  const progWidth = Math.max(pos, state.tlIn) - progStart;
  const progCls = state.tlRecording ? 'h-[4px] bg-[var(--bad)]' : trimmed ? 'h-[4px] bg-[var(--ok)]' : 'h-[3px] bg-[var(--tl-fill)]';

  return (
    <div
      id="tl-track"
      role="group"
      tabIndex={-1}
      aria-label="History timeline"
      onPointerDown={(ev) => {
        const id = (ev.target as HTMLElement).id;
        const mode = !minimal && id === 'tl-in' ? 'in' : !minimal && id === 'tl-out' ? 'out' : 'thumb';
        actions.timelinePointerDown(ev, mode);
      }}
      onPointerMove={(ev) => actions.timelinePointerMove(ev)}
      onPointerUp={(ev) => actions.timelinePointerUp(ev)}
      onPointerCancel={(ev) => actions.timelinePointerUp(ev)}
      onDoubleClick={minimal ? undefined : () => actions.timelineDoubleClick()}
      className={cn('relative mx-1 h-7 w-[clamp(196px,32vw,540px)] min-w-12 shrink cursor-pointer touch-none', trimmed && 'trimmed')}
    >
      <TimelineActivity span={span} />
      <TimelineSlider span={span} pos={pos} />
      <div className="pointer-events-none absolute inset-x-0 top-1/2 h-[3px] -translate-y-1/2 rounded-full bg-[var(--tl-rail)]" />
      <div
        id="tl-range-fill"
        className={cn('pointer-events-none absolute top-1/2 -translate-y-1/2 rounded-full', trimmed ? 'h-[4px] bg-[var(--ok-soft)]' : 'h-[3px] bg-[var(--tl-rail)]')}
        style={{ left: `${(state.tlIn * 100).toFixed(2)}%`, width: `${((state.tlOut - state.tlIn) * 100).toFixed(2)}%` }}
      />
      <div
        id="tl-progress"
        className={cn('pointer-events-none absolute top-1/2 -translate-y-1/2 rounded-full', progCls)}
        style={{ left: `${(progStart * 100).toFixed(2)}%`, width: `${(progWidth * 100).toFixed(2)}%` }}
      />
      {!minimal && <div id="tl-in" data-tip="Trim start" data-tip-kbd="[" className={cn('tl-handle in', state.tlDragMode === 'in' && 'dragging')} style={{ left: `${(state.tlIn * 100).toFixed(2)}%` }} />}
      {!minimal && <div id="tl-out" data-tip="Trim end" data-tip-kbd="]" className={cn('tl-handle out', state.tlDragMode === 'out' && 'dragging')} style={{ left: `${(state.tlOut * 100).toFixed(2)}%` }} />}
      <div
        id="tl-thumb"
        className={cn(
          'absolute top-1/2 z-3 h-3 w-3 -translate-x-1/2 -translate-y-1/2 rounded-full border-2',
          'border-[var(--surface-lit)] bg-[var(--ink)] shadow-[0_1px_4px_var(--shadow),0_0_0_1px_var(--line-strong)]',
          'cursor-grab transition-[transform,background-color] duration-120',
          state.tlDragMode === 'thumb' && 'dragging cursor-grabbing',
        )}
        style={{ left: `${(pos * 100).toFixed(2)}%` }}
      />
    </div>
  );
}

function TimelinePlayButton() {
  const { state, actions } = useHud();
  return (
    <Button
      id="tl-play"
      variant="ghost"
      size="icon"
      aria-label="Play or pause"
      data-tip="Play / Pause"
      data-tip-kbd="Space"
      onClick={() => actions.timelinePlayToggle()}
      className="h-7 w-7 rounded-full bg-[var(--inset)] text-[var(--ink)] hover:border-transparent hover:bg-[var(--accent-soft)] hover:text-[var(--accent)]"
    >
      {state.tlPlaying ? (
        <Pause className="h-3 w-3 fill-current" aria-hidden="true" />
      ) : (
        <Play className="h-3 w-3 translate-x-[0.5px] fill-current" aria-hidden="true" />
      )}
    </Button>
  );
}

function TimelineStatusButton({
  status,
  onClick,
  minimal = false,
}: {
  status: ReturnType<typeof statusInfo> | null;
  onClick: () => void;
  minimal?: boolean;
}) {
  const { state } = useHud();
  if (!status) {
    const pending = state.loading || state.startupPreview || state.hydrating;
    return <span className="px-2 text-xs text-[var(--muted)]" role="status">
      {pending ? 'Loading history…' : 'No history in this view'}
    </span>;
  }
  const title = status.title;
  const cls = 'h-[26px] min-w-[68px] border-[var(--line)] bg-[var(--inset)] px-2.5 text-[var(--ink)] hover:border-[var(--accent)]';
  return (
    <button
      id="tl-status"
      type="button"
      data-tip={title}
      onClick={onClick}
      className={cn(
        'inline-flex flex-none cursor-pointer items-center justify-center gap-1.5 rounded-full border',
        'whitespace-nowrap text-[11.5px] font-medium tabular-nums transition-colors',
        // Size the date slot from the viewport, never from the current month or time.
        minimal ? 'w-36 max-w-[44vw]' : 'w-40 flex-initial',
        cls,
      )}
    >
      {status.content}
    </button>
  );
}

function ReleaseReplayBanner() {
  const { state, actions } = useHud();
  if (!state.releaseReplay?.release) return null;
  return <div id="release-replay" role="status"
    className="absolute bottom-full left-1/2 mb-2 flex -translate-x-1/2 items-center gap-2 whitespace-nowrap rounded-lg border border-[var(--line-strong)] bg-[var(--tl-bg)] px-3 py-2 text-xs text-[var(--ink)]">
    <span>{releaseLabel(state.releaseReplay)} · {state.releaseReplay.release.commits.length} commits</span>
    {state.capabilities.recording && <Button id="release-save" disabled={state.tlRecording}
      onClick={() => { state.recLengthS = 15; actions.timelineStartRecording(); }}>Save 15-second clip</Button>}
  </div>;
}

export function TimelineBar() {
  const { state, actions } = useHud();
  const minimal = state.chromeMode === 'minimal';
  const span = timelineSpan(state);
  if (minimal && !span) return null;
  const status = span ? statusInfo(state, span, minimal) : null;
  return (
    <div
      id="timeline-bar"
      aria-label="Settlement history timeline"
      onMouseDown={(ev) => ev.stopPropagation()}
      onPointerDown={(ev) => ev.stopPropagation()}
      className={cn(
        'absolute bottom-[calc(14px+var(--safe-bottom))] left-1/2 z-21 -translate-x-1/2 items-center select-none',
        'rounded-full border border-[var(--line-strong)] bg-[var(--tl-bg)] backdrop-blur-xl',
        'shadow-[0_14px_34px_-8px_var(--shadow),0_2px_8px_var(--shadow-soft)] transition-[border-color,box-shadow] duration-180',
        'expanded h-[40px] w-max max-w-[calc(100%-1rem)] gap-1.5 px-1.5',
        'flex', span && 'show',
        state.tlRecording && 'recording border-[var(--bad-border)] ring-2 ring-[var(--bad-soft)]',
      )}
    >
      {!minimal && <ReleaseReplayBanner />}
      {span && (
        <>
          <TimelinePlayButton />
          <TimelineScrubTrack span={span} minimal={minimal} />
        </>
      )}

      {!minimal && state.followSuspended && <button id="tl-resume-follow" type="button"
        onClick={() => actions.timelineResumeFollow()} title="Camera following paused after manual navigation"
        className="px-2 text-[11.5px] text-[var(--muted)] cursor-pointer hover:text-[var(--ink)]">
        Resume follow
      </button>}
      <TimelineStatusButton status={status} onClick={actions.timelineReset} minimal={minimal} />

      {!minimal && span && (
        <>
          <Separator orientation="vertical" className="h-4" />
          <TimelineOptionsMenu span={span} />
        </>
      )}
    </div>
  );
}
