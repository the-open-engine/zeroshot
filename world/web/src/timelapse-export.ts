/** Frame-by-frame timelapse export: every video frame is one exact replay moment, however long it takes to paint. */
import { cameraman, type ShotPlan } from './cameraman.js';
import { closingOpacity, openingTitle } from './clip-feedback.js';
import { OPEN_S } from './director.js';
import { EXPORT_FPS, EXPOSURE_S, exportFrameCount, exportPose, exportSize, exposureMs, movingFrames, type ExportSize } from './export-plan.js';
import type { RenderFormat, RenderPace, ResolvedRenderHud } from './render-types.js';
import { timelineSpan } from './timeline-state.js';
import type { ReplayClock } from './replay-types.js';
import type { RecorderActions } from './ui-types.js';
import type { FrameEncoder } from './video-export.js';
import type { Dissolve } from './film-dissolve.js';
import { planClip, type ClipPlan } from './replay-plan.js';
import type { DrillDownTarget } from './drill-down.js';
import type { AppState } from './world-types.js';

/** Real time allowed for ground tiles and village unfolds to load before a frame is taken anyway. */
const PREROLL_MS = 6000;
const FRAME_SETTLE_MS = 1500;

export interface ExportStage {
  canvas: HTMLCanvasElement;
  state: AppState;
  actions: RecorderActions;
  /** Size the composited capture canvas to the map canvas and return it. */
  capture(): HTMLCanvasElement;
  cancelled(): boolean;
  reducedMotion?(): boolean;
  /** Fades out what changes at once between two frames; `compose` lays the frame over the map again once it has. */
  dissolve?: Dissolve;
  compose?(): void;
}

export interface TimelapseExportOptions {
  size?: ExportSize;
  fps?: number;
  durationS?: number;
  format?: RenderFormat;
  pace?: RenderPace;
  quietShare?: number;
  endHoldS?: number;
  exposureS?: number;
  hud?: ResolvedRenderHud;
  logoImage?: HTMLImageElement;
  stillAt?: number;
  reducedMotion?: boolean;
  reveal?: boolean;
  drillDown?: DrillDownTarget;
  customShots?: ShotPlan & { count: number };
  placeLabelAt?(progress: number): string | undefined;
  onFrame?(index: number, blob: Blob): Promise<void>;
  onThumbnail?(blob: Blob): Promise<void>;
  onProgress?(done: number, total: number): void;
  onPlanned?(plan: ClipPlan, frames: number): void;
  planOnly?: boolean;
}

export function canEncodeFrames() {
  return typeof globalThis.VideoEncoder === 'function';
}

const sleep = (ms: number) => new Promise<void>(resolve => setTimeout(resolve, ms));
/** Lets clicks and paints through between frames; unlike timers it is not throttled in background tabs. */
function nextTask() {
  return new Promise<void>(resolve => {
    const channel = new MessageChannel();
    channel.port1.onmessage = () => { channel.port1.close(); resolve(); };
    channel.port2.postMessage(0);
  });
}

/** Borrow the map canvas at the video's size. Returns the function that hands it back. */
export function enterExportView(canvas: HTMLCanvasElement, state: AppState, size: ExportSize) {
  const cam = state.cam;
  const saved = { x: cam.x, y: cam.y, scale: cam.scale, w: cam.w, h: cam.h, dpr: cam.dpr, targetX: cam.targetX, targetY: cam.targetY, targetScale: cam.targetScale };
  const pixels = { w: canvas.width, h: canvas.height };
  cam.poseOwnedByExport = true;
  Object.assign(cam, exportPose(cam, size), { w: size.w, h: size.h, dpr: size.dpr });
  cam.targetX = cam.x; cam.targetY = cam.y; cam.targetScale = cam.scale;
  canvas.width = size.w * size.dpr; canvas.height = size.h * size.dpr;
  canvas.classList.add('exporting');
  return () => {
    cam.poseOwnedByExport = false;
    Object.assign(cam, saved);
    canvas.width = pixels.w; canvas.height = pixels.h;
    canvas.classList.remove('exporting');
  };
}

async function paintSettled(stage: ExportStage, ms: number, wallMs: number, budgetMs: number) {
  const deadline = performance.now() + budgetMs;
  for (;;) {
    stage.actions.renderPlaybackFrame(ms, false, wallMs);
    if (!stage.state.sceneSettling || performance.now() >= deadline) return;
    await sleep(16);
  }
}

function canvasToPngBlob(canvas: HTMLCanvasElement): Promise<Blob> {
  return new Promise((resolve, reject) => {
    canvas.toBlob(blob => {
      if (blob) resolve(blob);
      else reject(new Error('Could not encode PNG frame from canvas.'));
    }, 'image/png');
  });
}

function createSinglePngSink(canvas: HTMLCanvasElement): FrameEncoder {
  let blob: Blob | null = null;
  return {
    ext: 'png',
    async add() { blob = await canvasToPngBlob(canvas); },
    async finish() {
      if (!blob) throw new Error('The PNG exporter produced no frame.');
      return blob;
    },
    async cancel() { blob = null; },
  };
}

function createFramesSink(canvas: HTMLCanvasElement, onFrame: (index: number, blob: Blob) => Promise<void>): FrameEncoder {
  return {
    ext: 'frames',
    async add(index: number) { await onFrame(index, await canvasToPngBlob(canvas)); },
    async finish() { return new Blob(); },
    async cancel() {},
  };
}

interface EncodeRun {
  frames: number;
  fps: number;
  exposureS: number;
  endHoldS?: number;
  plan: ClipPlan;
  capture: HTMLCanvasElement;
  options?: TimelapseExportOptions;
  /** Replay moment of every frame, filled on first use for the clip clock. */
  frameMs?: number[];
}

/** The clip's clock at `frame`: a moment reached just before the closing hold still plays out its brief effects. */
function exportClock(stage: ExportStage, run: EncodeRun, frame: number): ReplayClock | undefined {
  const span = timelineSpan(stage.state);
  if (!span || stage.reducedMotion?.()) return undefined;
  run.frameMs ??= Array.from({ length: run.frames }, (_, f) => span.minT + (span.maxT - span.minT) * run.plan.frac(f));
  return { kind: 'frames', frame, fps: run.fps, frameMs: run.frameMs };
}

function aimFrame(state: AppState, run: EncodeRun, film: ReturnType<typeof cameraman> | undefined, i: number) {
  const { frames, fps, plan, options } = run;
  const move = movingFrames(frames, fps, run.endHoldS);
  const openS = Math.min(OPEN_S, Math.max(0.8, (move / fps) * 0.35));
  const progress = i / Math.max(1, frames - 1);
  if (film && (options?.customShots || (state.followAction && !state.followSuspended))) {
    film(progress * (plan.shots!.count - 1));
  }
  const shot = (state.shot ??= { subjects: new Set(), gliding: false });
  shot.floaters = plan.floaters?.(i);
  shot.opening = openingTitle(i / fps, openS);
  shot.ending = closingOpacity(i, move, fps, options?.hud?.summary ? frames - 1 : undefined);
  shot.card = plan.card;
  shot.hud = options?.hud;
  shot.placeLabel = options?.placeLabelAt?.(progress);
  shot.logoImage = options?.logoImage;
}

async function encodeStillFrame(stage: ExportStage, encoder: FrameEncoder, run: EncodeRun) {
  const { state } = stage;
  const { frames, plan, options } = run;
  const at = Math.max(0, Math.min(1, options?.stillAt ?? 1));
  const idx = Math.round(at * Math.max(1, frames - 1));
  const span = timelineSpan(state);
  const film = plan.shots ? cameraman(state, plan.shots) : undefined;
  state.tlFrac = span ? plan.frac(idx) : 1;
  state.tlExposureMs = 0;
  state.tlClock = exportClock(stage, run, idx);
  state.tlLive = !span;
  aimFrame(state, run, film, idx);
  if (state.shot) { state.shot.opening = 0; state.shot.ending = 0; }
  await paintSettled(stage, state.recStartMs, Date.now(), PREROLL_MS);
  await encoder.add(0);
  options?.onProgress?.(1, 1);
}

async function stepExportFrame(
  stage: ExportStage,
  encoder: FrameEncoder,
  run: EncodeRun,
  ctx: { film?: ReturnType<typeof cameraman>; t0: number; wall0: number; thumbFrame: number; i: number },
) {
  const { state } = stage;
  const { frames, fps, exposureS, plan, options, capture } = run;
  const span = timelineSpan(state);
  if (!span) return false;
  state.tlFrac = plan.frac(ctx.i);
  state.tlExposureMs = exposureMs(frame => span.minT + (span.maxT - span.minT) * plan.frac(frame), ctx.i, fps, exposureS);
  state.tlClock = exportClock(stage, run, ctx.i);
  state.tlLive = false;
  aimFrame(state, run, ctx.film, ctx.i);
  const dt = (ctx.i * 1000) / fps;
  await paintSettled(stage, ctx.t0 + dt, ctx.wall0 + dt, FRAME_SETTLE_MS);
  if (stage.dissolve?.settle(ctx.i)) stage.compose?.();
  await encoder.add(ctx.i);
  if (ctx.i === ctx.thumbFrame && options?.onThumbnail) await options.onThumbnail(await canvasToPngBlob(capture));
  stage.dissolve?.next();
  state.recProgress = (ctx.i + 1) / frames;
  options?.onProgress?.(ctx.i + 1, frames);
  await nextTask();
  return true;
}

async function encodeFrames(stage: ExportStage, encoder: FrameEncoder, run: EncodeRun) {
  if (run.options?.format === 'png') {
    await encodeStillFrame(stage, encoder, run);
    return;
  }
  const { state } = stage;
  const { frames, fps, plan, options } = run;
  const t0 = state.recStartMs;
  const wall0 = Date.now();
  const thumbFrame = options?.onThumbnail ? Math.round(movingFrames(frames, fps, run.endHoldS) * 0.75) : -1;
  const film = plan.shots ? cameraman(state, plan.shots) : undefined;
  state.tlFrac = plan.frac(0);
  aimFrame(state, run, film, 0);
  await paintSettled(stage, t0, wall0, PREROLL_MS);
  let done = 0;
  // A clip stopped early still keeps what was rendered, so the first frame always lands.
  for (let i = 0; i < frames && !(done > 0 && stage.cancelled()); i++) {
    if (!await stepExportFrame(stage, encoder, run, { film, t0, wall0, thumbFrame, i })) break;
    done = i + 1;
  }
  if (!done) throw new Error('The timeline has nothing to render.');
}

async function openSink(
  capture: HTMLCanvasElement,
  size: ExportSize,
  fps: number,
  options?: TimelapseExportOptions,
): Promise<FrameEncoder | null> {
  if (options?.format === 'png') return createSinglePngSink(capture);
  if (options?.format === 'gif') {
    const { createGifEncoder } = await import('./gif-encoder.js');
    return createGifEncoder(capture, fps);
  }
  if (options?.format === 'frames') {
    if (!options.onFrame) throw new Error('frames export requires an onFrame callback');
    return createFramesSink(capture, options.onFrame);
  }
  const { openFrameEncoder } = await import('./video-export.js');
  return openFrameEncoder(capture, { fps, bitrate: size.bitrate, format: options?.format });
}

function buildExportPlan(stage: ExportStage, frames: number, fps: number, options?: TimelapseExportOptions) {
  return planClip(stage, frames, { w: stage.state.cam.w, h: stage.state.cam.h }, false, {
    reveal: options?.reveal ?? !options?.hud,
    drillDown: options?.drillDown,
    fps, pace: options?.pace, quietShare: options?.quietShare, endHoldS: options?.endHoldS,
    exposureS: options?.exposureS, enableFloaters: options?.hud?.floaters ?? false, customShots: options?.customShots,
  });
}

function cleanupExport(state: AppState, actions: RecorderActions, leave: () => void) {
  leave();
  state.followSuspended = false;
  state.tlRecording = false; state.recProgress = null; state.shot = undefined; state.tlExposureMs = undefined; state.tlClock = undefined;
  actions.resizeViewport?.();
  actions.syncTimelineUI();
  actions.redraw();
}

async function runExportBody(
  stage: ExportStage,
  size: ExportSize,
  fps: number,
  frames: number,
  options?: TimelapseExportOptions,
) {
  let encoder: FrameEncoder | null = null;
  try {
    const plan = buildExportPlan(stage, frames, fps, options);
    options?.onPlanned?.(plan, frames);
    if (options?.planOnly) return { blob: new Blob(), ext: options.format ?? 'mp4', frames };
    const capture = stage.capture();
    encoder = await openSink(capture, size, fps, options);
    if (!encoder) return 'unsupported' as const;
    await encodeFrames(stage, encoder, { frames, fps, exposureS: options?.exposureS ?? EXPOSURE_S, endHoldS: options?.endHoldS, plan, capture, options });
    const blob = await encoder.finish();
    const ext = encoder.ext;
    encoder = null;
    return { blob, ext, frames: options?.format === 'png' ? 1 : frames };
  } finally {
    if (encoder) await encoder.cancel().catch(() => {});
  }
}

/** Resolves with the finished video, or 'unsupported' when this browser cannot encode frames at this size. */
export async function exportTimelapse(
  stage: ExportStage,
  options?: TimelapseExportOptions,
): Promise<{ blob: Blob; ext: string; frames: number } | 'unsupported'> {
  const { canvas, state, actions } = stage;
  const size = options?.size ?? exportSize(state.recSize);
  const fps = options?.fps ?? EXPORT_FPS;
  const frames = exportFrameCount(options?.durationS ?? state.recLengthS, fps);
  state.followSuspended = false; state.recProgress = 0;
  const leave = enterExportView(canvas, state, size);
  state.tlRecording = true; state.recStartMs = performance.now();
  state.tlFrac = state.tlIn; state.tlLive = false;
  actions.syncTimelineUI();
  try {
    return await runExportBody(stage, size, fps, frames, options);
  } finally {
    cleanupExport(state, actions, leave);
  }
}
