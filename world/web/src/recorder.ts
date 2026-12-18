/** Studio-grade composited in-browser timelapse video recorder. */
import { factoryLabel } from './factory-types.js';
import { factoryById } from './repository-bindings.js';
import { drawReplayCaptions, usesReplayCaptions } from './replay-captions';
import { drawTimelapseHud } from './recording-hud';
import { drawClipOverlay } from './timelapse-hud';
import { drawCaptureLabels, recTokens } from './capture-labels';
import type { RecorderActions } from './ui-types.js';
import type { AppState } from './world-types.js';
import { fmtIsoDay } from './time.js';
import { timelineSpan } from './timeline-state.js';
import { canEncodeFrames, exportTimelapse, type TimelapseExportOptions } from './timelapse-export.js';
import { createDissolve, type Dissolve } from './film-dissolve.js';
import { EXPORT_FPS } from './export-plan.js';
import { downloadRecording } from './download-recording';

const MIME_CANDIDATES = [
  { mime: 'video/mp4;codecs=avc1.42E01E', ext: 'mp4' },
  { mime: 'video/mp4;codecs=avc1', ext: 'mp4' },
  { mime: 'video/mp4', ext: 'mp4' },
  { mime: 'video/webm;codecs=vp9', ext: 'webm' },
  { mime: 'video/webm;codecs=vp8', ext: 'webm' },
  { mime: 'video/webm', ext: 'webm' },
];

export function pickRecorderMime(recorder: Pick<typeof MediaRecorder, 'isTypeSupported'> | null = globalThis.MediaRecorder) {
  if (!recorder) return null;
  for (const c of MIME_CANDIDATES) {
    try { if (recorder.isTypeSupported(c.mime)) return c; } catch {}
  }
  return { mime: '', ext: 'webm' };
}



interface Capture { canvas: HTMLCanvasElement | null; ctx: CanvasRenderingContext2D | null; recorder: MediaRecorder | null; stream: MediaStream | null;
  chunks: Blob[]; mime: ReturnType<typeof pickRecorderMime>; fileMeta: { scopeSlug: string; startSlug: string; endSlug: string } | null;
  /** While a video is exported frame by frame, what fades sudden changes out. */
  dissolve?: Dissolve | null }
export function compositeRecorderFrame(rec: Pick<Capture, 'canvas' | 'ctx' | 'dissolve'>, canvas: HTMLCanvasElement, state: AppState) {
  if (!state.tlRecording || !rec.canvas || !rec.ctx) return;
  const rw = rec.canvas.width;
  const rh = rec.canvas.height;
  rec.ctx.setTransform(1, 0, 0, 1, 0, 0);
  rec.ctx.drawImage(canvas, 0, 0, rw, rh);
  rec.ctx.setTransform(rw / Math.max(1, state.cam.w), 0, 0, rh / Math.max(1, state.cam.h), 0, 0);
  // Blend terrain and roofs only. Previous-frame lettering would ghost through moving signs.
  rec.dissolve?.blend(rec.ctx, state.cam, { w: state.cam.w, h: state.cam.h });
  if (state.labelMode !== 'off') drawCaptureLabels(rec.ctx, state.lastPlacedLabels, recTokens(state));
  // Labels Off hides the date in browser exports. Scripted renders have explicit overlay controls.
  if (state.labelMode === 'off' && !state.shot?.hud) return;
  if (usesReplayCaptions(state)) return drawReplayCaptions(rec.ctx, state, state.cam);
  rec.ctx.textBaseline = 'middle';
  drawTimelapseHud(rec.ctx, state, state.cam);
  if (state.shot?.hud) drawClipOverlay(rec.ctx, state, state.cam);
}

function recordingName(meta: NonNullable<Capture['fileMeta']>, ext: string) {
  return `zeroshot-world-${meta.scopeSlug}-${meta.startSlug}-to-${meta.endSlug}.${ext}`;
}

async function downloadRecorderBlob(rec: Capture, save?: (blob: Blob, name: string) => Promise<void>) {
  const chunks = rec.chunks;
  const meta = rec.fileMeta;
  const mime = rec.recorder?.mimeType || chunks[0]?.type || rec.mime?.mime || 'video/webm';
  const ext = mime.includes('mp4') ? 'mp4' : 'webm';
  rec.chunks = [];
  releaseCapture(rec);
  if (!chunks.length || !meta) throw new Error('The recorder produced no video. Try another codec or browser.');
  const blob = new Blob(chunks, { type: mime });
  const name = recordingName(meta, ext);
  if (save) await save(blob, name);
  else downloadRecording(blob, name);
}

function releaseCapture(rec: Capture) {
  rec.stream?.getTracks().forEach(track => track.stop());
  rec.stream = null;
  rec.recorder = null;
}

function prepareRecorderCanvas(rec: Capture, canvas: HTMLCanvasElement, maxWidth = 2560) {
  if (!rec.canvas) { rec.canvas = document.createElement('canvas'); rec.ctx = rec.canvas.getContext('2d'); }
  const scaleDown = canvas.width > maxWidth ? (maxWidth / canvas.width) : 1;
  rec.canvas.width = Math.max(2, Math.floor(canvas.width * scaleDown) & ~1);
  rec.canvas.height = Math.max(2, Math.floor(canvas.height * scaleDown) & ~1);
  return rec.canvas;
}

function openMediaRecorder(rec: Capture, canvas: HTMLCanvasElement, mimeInfo: NonNullable<ReturnType<typeof pickRecorderMime>>) {
  rec.stream = canvas.captureStream(60);
  const opts = mimeInfo.mime ? { videoBitsPerSecond: 12_000_000, mimeType: mimeInfo.mime } : { videoBitsPerSecond: 12_000_000 };
  try { rec.recorder = new MediaRecorder(rec.stream, opts); } catch { rec.recorder = new MediaRecorder(rec.stream); }
  rec.recorder.ondataavailable = ev => { if (ev.data && ev.data.size > 0) rec.chunks.push(ev.data); };
  return rec.recorder;
}

function captureMeta(state: AppState, span: NonNullable<ReturnType<typeof timelineSpan>>) {
  const epStart = span.minT + (span.maxT - span.minT) * state.tlIn;
  const epEnd = span.minT + (span.maxT - span.minT) * state.tlOut;
  const scopeName = factoryLabel(state.releaseReplay?.factory || factoryById(state.factories, state.focusTownId)) || 'world';
  const release = state.releaseReplay?.release;
  const name = release ? `${scopeName}-${release.previousTag}-to-${release.latestTag}` : scopeName;
  return { scopeSlug: name.replace(/[^a-z0-9_-]+/gi, '-').slice(0, 160).toLowerCase(), startSlug: fmtIsoDay(epStart), endSlug: fmtIsoDay(epEnd) };
}

async function runCustomExport(
  rec: Capture,
  stage: { canvas: HTMLCanvasElement; state: AppState; actions: RecorderActions; frameExport: { running: boolean; stop: boolean } },
  options: TimelapseExportOptions,
  useDissolve: boolean,
) {
  const { canvas, state, actions, frameExport } = stage;
  frameExport.running = true; frameExport.stop = false;
  actions.closeMenus();
  if (state.tlPlaying) actions.stopReplay();
  rec.dissolve = useDissolve ? createDissolve(() => document.createElement('canvas'), options.fps ?? EXPORT_FPS) : null;
  try {
    return await exportTimelapse({
      canvas, state, actions, reducedMotion: () => options.reducedMotion ?? actions.isReducedMotion?.() ?? false,
      capture: () => prepareRecorderCanvas(rec, canvas, Infinity),
      cancelled: () => frameExport.stop,
      dissolve: rec.dissolve ?? undefined,
      compose: () => compositeRecorderFrame(rec, canvas, state),
    }, options);
  } finally { frameExport.running = false; rec.dissolve = null; }
}

export function createRecorder(canvas: HTMLCanvasElement, state: AppState, actions: RecorderActions) {
  const rec: Capture = { canvas: null, ctx: null, recorder: null, stream: null, chunks: [], mime: null, fileMeta: null };

  const frameExport = { running: false, stop: false };

  /** Render the clip frame by frame; browsers without a frame encoder record the live replay instead. */
  async function exportFrames(span: NonNullable<ReturnType<typeof timelineSpan>>) {
    const meta = captureMeta(state, span);
    frameExport.running = true; frameExport.stop = false;
    actions.closeMenus();
    if (state.tlPlaying) actions.stopReplay();
    rec.dissolve = createDissolve(() => document.createElement('canvas'), EXPORT_FPS);
    try {
      const video = await exportTimelapse({
        canvas, state, actions, reducedMotion: actions.isReducedMotion,
        capture: () => prepareRecorderCanvas(rec, canvas, Infinity),
        cancelled: () => frameExport.stop,
        dissolve: rec.dissolve,
        compose: () => compositeRecorderFrame(rec, canvas, state),
      });
      frameExport.running = false;
      if (video === 'unsupported') { recordLive(span); return; }
      await actions.saveRecording?.(video.blob, recordingName(meta, video.ext));
    } catch (error) {
      actions.onUnsupported(`Could not save video. ${String(error)}`);
    } finally { frameExport.running = false; rec.dissolve = null; }
  }

  function startRecording() {
    if (!state.capabilities.recording || rec.recorder || frameExport.running) return;
    const span = timelineSpan(state);
    if (!span) return;
    state.tlEpochMs = undefined;
    if (canEncodeFrames()) { void exportFrames(span); return; }
    recordLive(span);
  }

  function recordLive(span: NonNullable<ReturnType<typeof timelineSpan>>) {
    const mimeInfo = pickRecorderMime();
    if (!mimeInfo || typeof canvas.captureStream !== 'function') {
      actions.onUnsupported('Video recording is not supported in this browser.');
      return;
    }
    actions.closeMenus();
    if (state.tlPlaying) actions.stopReplay();
    const captureCanvas = prepareRecorderCanvas(rec, canvas);
    rec.mime = mimeInfo; rec.chunks = [];
    rec.fileMeta = captureMeta(state, span);
    try {
      const recorder = openMediaRecorder(rec, captureCanvas, mimeInfo);
      recorder.onstop = () => { void downloadRecorderBlob(rec, actions.saveRecording).catch(error => actions.onUnsupported(`Could not save video. ${String(error)}`)); };
      recorder.onerror = () => { stopRecording(); actions.onUnsupported('Video recording failed. Try another browser or a shorter clip.'); };
      recorder.start(250);
    } catch {
      releaseCapture(rec);
      actions.onUnsupported('The browser could not start video recording.');
      return;
    }
    state.tlRecording = true; state.recStartMs = performance.now();
    state.tlFrac = state.tlIn; state.tlLive = false;
    actions.startReplayLoop(true);
  }

  function stopRecording() {
    if (frameExport.running) { frameExport.stop = true; return; }
    if (!state.tlRecording) return;
    state.tlRecording = false;
    actions.stopReplay();
    if (rec.recorder && rec.recorder.state !== 'inactive') { try { rec.recorder.stop(); } catch {} }
    else if (rec.stream) { rec.stream.getTracks().forEach(tr => tr.stop()); rec.stream = null; }
    actions.syncTimelineUI();
    actions.redraw();
  }

  const exportCustom = (options: TimelapseExportOptions, useDissolve = true) =>
    runCustomExport(rec, { canvas, state, actions, frameExport }, options, useDissolve);

  return { startRecording, stopRecording, exportCustom, compositeFrame: () => compositeRecorderFrame(rec, canvas, state) };
}
