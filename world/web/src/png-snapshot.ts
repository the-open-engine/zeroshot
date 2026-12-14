/** One-shot PNG capture. Rasterization is on demand; PNG encoding and saving are asynchronous. */
import { recTokens } from './capture-labels';
import { downloadRecording, showSaveStatus } from './download-recording';
import { compositeSnapshot, snapshotName, snapshotScope, snapshotSize } from './snapshot-composite';
import type { PrefStore } from './store';
import { fmtIsoDay } from './time';
import { replayEpoch } from './timeline-state';
import type { AppState } from './world-types';

interface SnapshotActions {
  paint(canvas: HTMLCanvasElement, dpr: number): void;
  closeMenus(): void;
  changed(): void;
  saveRecording?(blob: Blob, filename: string): Promise<void>;
  showSaveStatus?(message: string): void;
}

export function encodePng(canvas: HTMLCanvasElement): Promise<Blob> {
  return new Promise((resolve, reject) => {
    canvas.toBlob(blob => blob ? resolve(blob) : reject(new Error('PNG encoding failed.')), 'image/png');
  });
}

export function createPngSnapshot(state: AppState, prefs: PrefStore, actions: SnapshotActions) {
  const save = actions.saveRecording ?? (async (blob: Blob, name: string) => { downloadRecording(blob, name); });
  const report = actions.showSaveStatus ?? showSaveStatus;
  function available() { return state.capabilities.recording && !!state.world && !state.loading && !state.tlRecording && !state.snapshotBusy; }
  function setStamp(enabled: boolean) {
    state.snapshotStamp = enabled;
    prefs.writeBool('zf.snapshotStamp', enabled);
    actions.changed();
  }
  async function capture() {
    if (!available()) return;
    state.snapshotBusy = true;
    actions.closeMenus();
    actions.changed();
    let canvas: HTMLCanvasElement | undefined;
    try {
      // Export at physical screen density even when the live phone canvas is capped at 1x.
      const size = snapshotSize(state.cam.w, state.cam.h, window.devicePixelRatio);
      const scope = snapshotScope(state);
      const date = fmtIsoDay(state.tlLive ? Date.now() : (replayEpoch(state) ?? Date.now()));
      canvas = document.createElement('canvas');
      canvas.width = size.width; canvas.height = size.height;
      const ctx = canvas.getContext('2d');
      if (!ctx) throw new Error('Canvas capture is unavailable.');
      // Finish the scene and labels synchronously so a replay tick cannot mix two moments.
      actions.paint(canvas, size.dpr);
      compositeSnapshot(ctx, { ...size, labels: state.lastPlacedLabels, tokens: recTokens(state),
        stamp: state.snapshotStamp ? `${scope} · ${date}` : undefined });
      const blob = await encodePng(canvas);
      canvas.width = canvas.height = 0;
      await save(blob, snapshotName(scope, date));
    } catch (error) {
      report(`Could not save PNG. ${error instanceof Error ? error.message : String(error)}`);
    } finally {
      if (canvas) canvas.width = canvas.height = 0;
      state.snapshotBusy = false;
      actions.changed();
    }
  }
  return { capture, available, setStamp };
}
