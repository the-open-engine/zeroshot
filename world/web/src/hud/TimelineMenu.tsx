import { factoryById, townIdOf } from '../repository-bindings';
/** Timeline options popover: range, speed, loop, trim and video recording. */
import { MoreHorizontal, Square } from 'lucide-react';
import { TL_SPEEDS, TL_WINDOWS } from '../constants';
import { fmtClockSec } from '../time';
import type { TimelineSpan } from '../ui-types';
import type { AppState } from '../world-types';
import { Button } from '../ui/button';
import { cn } from '../ui/cn';
import { Popover, PopoverContent, PopoverTrigger } from '../ui/popover';
import { Segmented } from '../ui/segmented';
import { Switch } from '../ui/switch';
import { useHud } from './hud-store';
import { TimelineRecordMenuItem, TimelineTrimMenuItems } from './TimelineMenuItems';

function timelineMoreTag(state: AppState) {
  const isCustom = state.tlWinStart != null && state.tlWinEnd != null;
  const rangeLabel = isCustom
    ? 'Trim'
    : state.tlWinDays > 0
      ? TL_WINDOWS.find((w) => w.days === state.tlWinDays)?.short || ''
      : '';
  const speedLabel = state.tlSpeed !== 1 ? `${state.tlSpeed}×` : '';
  return [rangeLabel, speedLabel].filter(Boolean).join(' · ');
}

function TimelineMoreLabel({ recording, recStartMs, progress, tag }: { recording: boolean; recStartMs: number; progress: number | null; tag: string }) {
  if (recording) {
    return (
      <>
        <Square className="rec-pulse h-2.5 w-2.5 fill-current" aria-hidden="true" />
        <span>{progress != null ? `${Math.floor(progress * 100)}%` : fmtClockSec(performance.now() - recStartMs)}</span>
      </>
    );
  }
  return tag ? <>{tag}</> : <MoreHorizontal className="h-4 w-4" aria-hidden="true" />;
}

function moreTip(state: AppState) {
  if (!state.tlRecording) return 'Playback options';
  return state.recProgress != null ? 'Stop and save what is rendered' : 'Stop recording';
}

function TimelineMoreTrigger({ open }: { open: boolean }) {
  const { state } = useHud();
  const tag = state.tlRecording ? '' : timelineMoreTag(state);
  const variant = state.tlRecording ? 'destructive' : tag ? 'secondary' : 'ghost';
  return (
    <PopoverTrigger asChild>
      <Button
        id="tl-more-btn"
        variant={variant}
        size={state.tlRecording ? 'sm' : 'icon'}
        aria-haspopup="menu"
        aria-expanded={open}
        aria-label="Playback and recording options"
        data-tip={moreTip(state)}
        data-tip-kbd={state.tlRecording ? 'Esc' : undefined}
        className={cn(
          'rounded-full tabular-nums',
          state.tlRecording && 'rec-on h-7 px-2.5',
          !state.tlRecording && tag && 'modified h-7 w-auto px-2.5 text-[11.5px]',
        )}
      >
        <TimelineMoreLabel recording={state.tlRecording} recStartMs={state.recStartMs} progress={state.recProgress} tag={tag} />
      </Button>
    </PopoverTrigger>
  );
}

export function TimelineOptionsMenu({ span }: { span: TimelineSpan }) {
  const { state, actions } = useHud();
  const open = state.activePop === 'tl-more';
  const town = state.focusTownId || (state.factories.length === 1 ? townIdOf(state.factories[0]) : '');
  const release = town && factoryById(state.factories, town)?.settlement?.releaseReplay;
  const isCustom = state.tlWinStart != null && state.tlWinEnd != null;
  return (
    <Popover
      open={open}
      onOpenChange={(next) => {
        if (state.tlRecording) { actions.timelineStopRecording(); return; }
        actions.toggleMenu(next ? 'tl-more' : null);
      }}
    >
      <TimelineMoreTrigger open={open} />
      <PopoverContent
        id="tl-more-pop"
        side="top"
        align="end"
        sideOffset={10}
        className="w-[272px] p-1.5"
        role="menu"
        aria-label="Playback and recording"
        onClick={(ev) => ev.stopPropagation()}
      >
        {town && release && !state.releaseReplay && <button className="w-full rounded-md px-2 py-2 text-left text-xs hover:bg-[var(--inset)]" onClick={() => actions.replayRelease(town)}>
          Replay {release.previousTag} → {release.latestTag}
        </button>}
        {state.releaseReplay && <button className="w-full px-2 py-2 text-left text-xs" onClick={actions.timelineReset}>All history</button>}
        <div className="flex items-center justify-between gap-2 px-2 py-1.5 text-[12.5px] font-medium text-[var(--ink)]">
          <span>Range</span>
          <Segmented
            id="tl-ranges"
            ariaLabel="Time range"
            value={isCustom ? null : state.tlWinDays}
            onChange={(days) => actions.timelineSelectWindow(days)}
            options={TL_WINDOWS.map((w) => ({
              value: w.days,
              label: w.short,
              title: w.label,
              dataAttr: { 'data-days': String(w.days) },
            }))}
          />
        </div>
        <div className="flex items-center justify-between gap-2 px-2 py-1.5 text-[12.5px] font-medium text-[var(--ink)]">
          <span>Speed</span>
          <Segmented
            value={state.tlSpeed}
            onChange={(sp) => actions.timelineSetSpeed(sp)}
            options={TL_SPEEDS.map((sp) => ({ value: sp, label: `${sp}×` }))}
          />
        </div>
        <div className="flex items-center justify-between gap-2.5 rounded-[var(--r-sm)] px-2 py-1.5 text-[12.5px] text-[var(--ink)]">
          <span>Loop playback</span>
          <Switch checked={state.tlLoop} onCheckedChange={() => actions.timelineToggleLoop()} aria-label="Loop playback" />
        </div>
        <div className="flex items-center justify-between gap-2.5 px-2 py-1.5 text-[12.5px] text-[var(--ink)]">
          <span>Follow action</span>
          <Switch id="tl-follow" checked={state.followAction} onCheckedChange={() => actions.timelineToggleFollow()} aria-label="Follow action" />
        </div>
        <TimelineTrimMenuItems span={span} />
        <TimelineRecordMenuItem />
      </PopoverContent>
    </Popover>
  );
}
