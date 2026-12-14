import type * as React from 'react';

export interface TimelineHudActions {
  timelineSeek(fraction: number): void;
  timelinePlayToggle(): void;
  timelineSelectWindow(days: number): void;
  timelineReset(): void;
  replayRelease(id: import('../repository-bindings').TownId): void;
  timelineSetSpeed(speed: number): void;
  timelineToggleLoop(): void;
  timelineToggleFollow(): void;
  timelineResumeFollow(): void;
  timelineToggleCounters(): void;
  timelineZoomSelection(): void;
  timelineClearTrim(): void;
  timelineSetClipLength(seconds: number): void;
  timelineSetClipSize(size: string): void;
  timelineStartRecording(): void;
  timelineStopRecording(): void;
  timelinePointerDown(ev: React.PointerEvent<HTMLDivElement>, mode: 'in' | 'out' | 'thumb'): void;
  timelinePointerMove(ev: React.PointerEvent<HTMLDivElement>): void;
  timelinePointerUp(ev: React.PointerEvent<HTMLDivElement>): void;
  timelineDoubleClick(): void;
}
