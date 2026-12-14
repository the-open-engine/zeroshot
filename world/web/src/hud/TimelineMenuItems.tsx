/** Timeline menu entries below the playback settings: trim actions, then clip length, picture size and record. */
import { TL_WINDOWS } from '../constants';
import { EXPORT_LENGTHS, EXPORT_SIZES } from '../export-plan';
import { canEncodeFrames } from '../timelapse-export';
import { fmtEpochLabel } from '../time';
import type { TimelineSpan } from '../ui-types';
import { Segmented } from '../ui/segmented';
import { Switch } from '../ui/switch';
import { Separator } from '../ui/separator';
import { useHud } from './hud-store';

export function TimelineRecordMenuItem() {
  const { state, actions } = useHud();
  if (!state.capabilities.recording) return null;
  const isCustom = state.tlWinStart != null && state.tlWinEnd != null;
  const winPreset = isCustom
    ? { short: 'Selection' }
    : TL_WINDOWS.find((w) => w.days === state.tlWinDays) || TL_WINDOWS[TL_WINDOWS.length - 1];
  const frames = canEncodeFrames();
  const row = 'flex items-center justify-between gap-2 px-2 py-1.5 text-[12.5px] font-medium text-[var(--ink)]';
  return (
    <>
      <Separator className="my-1" />
      <div className={row}>
        <span>Counters</span>
        <Switch id="tl-counters" checked={state.recCounters} onCheckedChange={() => actions.timelineToggleCounters()} aria-label="Recording counters" />
      </div>
      {frames && (
        <>
          <div className={row}>
            <span>Video length</span>
            <Segmented
              id="tl-clip-length"
              ariaLabel="Video length"
              value={state.recLengthS}
              onChange={(seconds) => actions.timelineSetClipLength(seconds)}
              options={EXPORT_LENGTHS.map((seconds) => ({ value: seconds, label: `${seconds}s` }))}
            />
          </div>
          <div className={row}>
            <span>Video size</span>
            <Segmented
              id="tl-clip-size"
              ariaLabel="Video size"
              value={state.recSize}
              onChange={(size) => actions.timelineSetClipSize(size)}
              options={EXPORT_SIZES.map((size) => ({ value: size.id, label: size.label }))}
            />
          </div>
        </>
      )}
      <button
        type="button"
        role="menuitem"
        onClick={() => actions.timelineStartRecording()}
        className="flex w-full items-center gap-2 rounded-[var(--r-sm)] border-0 bg-transparent px-2 py-1.5 text-left text-[12.5px] text-[var(--ink)] cursor-pointer hover:bg-[var(--inset)]"
      >
        <span className="flex-1">Record video</span>
        <span className="font-mono text-[11px] tabular-nums text-[var(--muted)]">
          {frames ? winPreset.short : `${winPreset.short} · ${state.tlSpeed}×`}
        </span>
      </button>
    </>
  );
}

export function TimelineTrimMenuItems({ span }: { span: TimelineSpan }) {
  const { state, actions } = useHud();
  const hasTrim = state.tlIn > 0.004 || state.tlOut < 0.996;
  const isCustom = state.tlWinStart != null && state.tlWinEnd != null;
  if (!hasTrim && !isCustom) return null;
  const epA = span.minT + (span.maxT - span.minT) * state.tlIn;
  const epB = span.minT + (span.maxT - span.minT) * state.tlOut;
  return (
    <>
      <Separator className="my-1" />
      {hasTrim && (
        <button
          type="button"
          role="menuitem"
          onClick={() => actions.timelineZoomSelection()}
          className="flex w-full items-center justify-between gap-2 rounded-[var(--r-sm)] border-0 bg-transparent px-2 py-1.5 text-left text-[12.5px] text-[var(--ink)] cursor-pointer hover:bg-[var(--inset)]"
        >
          <span>Zoom to selection</span>
          <span className="font-mono text-[11px] tabular-nums text-[var(--muted)]">
            {`${fmtEpochLabel(epA, span)}–${fmtEpochLabel(epB, span)}`}
          </span>
        </button>
      )}
      <button
        type="button"
        role="menuitem"
        onClick={() => actions.timelineClearTrim()}
        className="flex w-full items-center justify-between gap-2 rounded-[var(--r-sm)] border-0 bg-transparent px-2 py-1.5 text-left text-[12.5px] text-[var(--ink)] cursor-pointer hover:bg-[var(--inset)]"
      >
        <span>{isCustom ? 'Reset zoom' : 'Clear trim'}</span>
      </button>
    </>
  );
}
