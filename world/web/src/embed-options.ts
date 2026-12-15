/** Opt-in embed showcase options, focus-gated wheel zoom, and autoplay/visibility playback lifecycle. */

export type ChromeMode = 'full' | 'minimal';
export type ScrollZoomMode = 'always' | 'focus';

export interface EmbedOptions {
  autoplay: boolean;
  loop: boolean;
  chrome: ChromeMode;
  scrollZoom: ScrollZoomMode;
}

function parseBoolFlag(raw: string | null, fallback = false) {
  if (raw === '1' || raw === 'true') return true;
  if (raw === '0' || raw === 'false') return false;
  return fallback;
}

function parseChromeMode(raw: string | null): ChromeMode {
  return raw === 'minimal' ? 'minimal' : 'full';
}

function parseScrollZoomMode(raw: string | null): ScrollZoomMode {
  return raw === 'focus' ? 'focus' : 'always';
}

/** Parse opt-in showcase query parameters; absent params keep the default full embed behavior. */
export function parseEmbedOptions(search = ''): EmbedOptions {
  const params = new URLSearchParams(search);
  return {
    autoplay: parseBoolFlag(params.get('autoplay'), false),
    loop: parseBoolFlag(params.get('loop'), false),
    chrome: parseChromeMode(params.get('chrome') ?? params.get('hud')),
    scrollZoom: parseScrollZoomMode(params.get('scrollZoom')),
  };
}

export interface WheelModifiers {
  ctrlKey?: boolean;
  metaKey?: boolean;
}

export interface ScrollZoomGuard {
  allowsWheel(modifiers?: WheelModifiers): boolean;
  unlock(): void;
  lock(): void;
  isUnlocked(): boolean;
}

/** Gate wheel zoom behind canvas focus/click when scrollZoom=focus so host page scrolling is never trapped. */
export function createScrollZoomGuard(mode: ScrollZoomMode): ScrollZoomGuard {
  let unlocked = mode !== 'focus';
  return {
    allowsWheel(modifiers?: WheelModifiers) {
      if (mode !== 'focus') return true;
      return unlocked || Boolean(modifiers?.ctrlKey || modifiers?.metaKey);
    },
    unlock() {
      if (mode === 'focus') unlocked = true;
    },
    lock() {
      if (mode === 'focus') unlocked = false;
    },
    isUnlocked() {
      return mode !== 'focus' || unlocked;
    },
  };
}

export interface EmbedPlaybackDeps {
  autoplay: boolean;
  hasTimeline(): boolean;
  isTimelineReady?: () => boolean;
  whenTimelineReady?: (onReady: () => void) => () => void;
  isReducedMotion(): boolean;
  isPlaying(): boolean;
  isScrubbing(): boolean;
  isRecording(): boolean;
  setHostPaused(paused: boolean): void;
  startFromBeginning(): void;
  resumePlayback(): void;
  pausePlayback(): void;
  suspendRendering(): void;
  resumeRendering(): void;
}

/** Coordinate first-snapshot autoplay and host-driven visibility pause/resume without racing manual controls. */
export function createEmbedPlaybackController(deps: EmbedPlaybackDeps) {
  let autoplayHandled = false;
  let hostPaused = false;
  let resumeOnHostVisible = false;
  let pendingStartFromBeginning = false;
  let cancelReadyWait: (() => void) | null = null;
  let disposed = false;

  const isReady = () => (deps.isTimelineReady ? deps.isTimelineReady() : true);

  function stopWaiting() {
    if (!cancelReadyWait) return;
    const cancel = cancelReadyWait;
    cancelReadyWait = null;
    cancel();
  }

  function startOrWait(fromBeginning: boolean) {
    if (disposed || deps.isReducedMotion() || deps.isPlaying() || deps.isScrubbing() || deps.isRecording() || !deps.hasTimeline()) {
      return;
    }
    if (hostPaused) {
      resumeOnHostVisible = true;
      if (fromBeginning) pendingStartFromBeginning = true;
      return;
    }
    if (!isReady()) {
      if (fromBeginning) pendingStartFromBeginning = true;
      if (!cancelReadyWait && deps.whenTimelineReady) {
        cancelReadyWait = deps.whenTimelineReady(() => {
          cancelReadyWait = null;
          if (disposed || !isReady()) return;
          const startFresh = pendingStartFromBeginning;
          pendingStartFromBeginning = false;
          startOrWait(startFresh);
        });
      }
      return;
    }
    pendingStartFromBeginning = false;
    if (fromBeginning) deps.startFromBeginning();
    else deps.resumePlayback();
  }

  return {
    isHostPaused: () => hostPaused,
    onStatusLoaded(loading: boolean) {
      if (disposed || autoplayHandled || !deps.autoplay || loading || !deps.hasTimeline()) return;
      autoplayHandled = true;
      if (deps.isReducedMotion() || deps.isPlaying() || deps.isScrubbing() || deps.isRecording()) return;
      startOrWait(true);
    },
    onHostVisibility(paused: boolean) {
      if (disposed || paused === hostPaused) return;
      hostPaused = paused;
      deps.setHostPaused(paused);
      if (paused) {
        if (cancelReadyWait) {
          stopWaiting();
          resumeOnHostVisible = true;
        }
        if (deps.isPlaying() && !deps.isRecording()) {
          resumeOnHostVisible = true;
          deps.pausePlayback();
        }
        deps.suspendRendering();
        return;
      }
      if (resumeOnHostVisible) {
        resumeOnHostVisible = false;
        const startFresh = pendingStartFromBeginning;
        if (!deps.isPlaying() && !deps.isRecording() && !deps.isReducedMotion() && deps.hasTimeline()) {
          startOrWait(startFresh);
          return;
        }
      }
      deps.resumeRendering();
    },
    dispose() {
      disposed = true;
      stopWaiting();
    },
  };
}
