/** Headless CLI render driver activated by `?render=<token>`. */
import { factoryLabel } from './factory-types.js';
import { forEachScopedActivity } from './activity-model.js';
import type { RenderLoop, WorldApp } from './app-types.js';
import { FIT_ALL_MAX_SCALE, FOCUS_MAX_SCALE, boundsToCamera, type Bounds, type CameraPose } from './camera.js';
import { everythingOn } from './director.js';
import {
  candidateDrillPaths,
  DRILL_MIN_MOVING_S,
  selectDrillDownTarget,
  type DrillDownTarget,
} from './drill-down.js';
import { movingFrames } from './export-plan.js';
import { buildScriptedShots, normalizeRenderJob } from './render-spec.js';
import { findWardByPath, tileNamedWards, unwrapDominantContainer } from './village-tree.js';
import type { PlannedShotKey, RenderJobConfig, ResolvedShotTarget } from './render-types.js';
import type { ClipPlan } from './replay-plan.js';
import { townIdOf, type TownId } from './repository-bindings.js';
import { latestReleaseAt } from './layers/releases/model';
import { timelineExtent, timelineSpan } from './timeline-state.js';
import type { TimelapseExportOptions } from './timelapse-export.js';
import type { AppState, Compound } from './world-types.js';
import { dependenciesUnavailable, layoutProgress } from './village-layouts/controls.js';

const sleep = (ms: number) => new Promise<void>(resolve => setTimeout(resolve, ms));

function apiUrl(path: string, token: string) {
  return `${path}?token=${encodeURIComponent(token)}`;
}

async function postJson(path: string, token: string, payload: unknown) {
  const res = await fetch(apiUrl(path, token), {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload),
  });
  if (!res.ok) throw new Error(`Render server rejected ${path}: ${res.status}`);
}

async function postBinary(path: string, token: string, blob: Blob, headers: Record<string, string> = {}) {
  const res = await fetch(apiUrl(path, token), { method: 'POST', headers, body: blob });
  if (!res.ok) throw new Error(`Render server rejected ${path}: ${res.status}`);
}

async function waitSnapshotReady(state: AppState, timeoutMs = 20_000) {
  const deadline = performance.now() + timeoutMs;
  while (performance.now() < deadline) {
    if (!state.loading && !state.hydrating && !state.startupPreview && state.factories.length > 0) return;
    await sleep(25);
  }
  if (!state.factories.length || state.startupPreview) {
    throw new Error('Timed out waiting for world snapshot to load.');
  }
}

/** The bundled face every built-in skin draws labels and the HUD with. */
const MAP_FONT = '16px "Spline Sans"';

export const FONTS_MISSING_MESSAGE =
  'Chrome could not load the map fonts, so every label would render blank. ' +
  'Chrome on Linux needs fontconfig and at least one system font: install fontconfig ' +
  '(`sudo apt install fontconfig` or `sudo dnf install fontconfig`, which bring a default font) and try again.';

/** Wait for the bundled fonts, and refuse to render blank text when the browser cannot load them. */
async function waitFontsReady(require: boolean) {
  if (!document.fonts?.ready) return;
  const load = document.fonts.load(MAP_FONT).then(() => document.fonts.ready).catch(() => null);
  await Promise.race([load, sleep(3000)]);
  if (require && !document.fonts.check(MAP_FONT)) throw new Error(FONTS_MISSING_MESSAGE);
}

function matchFactory(state: AppState, query: string) {
  const lower = query.toLowerCase();
  return state.factories.find(f =>
    [f.factory, f.repoId, f.repoRoot].some(v => v && (v === query || v.toLowerCase() === lower)),
  );
}

function folderBounds(comp: Compound, district: Compound['districts'][number]) {
  const r = district.radius + 0.8;
  return {
    comp,
    bounds: { x1: district.x - r, y1: district.y - r, x2: district.x + r, y2: district.y + r, topZ: 48 },
    label: `${factoryLabel(comp.f)}/${district.name}`,
  };
}

function resolveFolderTarget(state: AppState, query: string): { comp: Compound; bounds: Bounds; label: string } | null {
  const lower = query.toLowerCase();
  const comps = state.world?.compounds || [];
  for (const comp of comps) {
    const repoKeys = [comp.f.factory, comp.f.repoId, comp.f.repoRoot].filter(Boolean) as string[];
    const hit = comp.districts.find(d => repoKeys.some(rk =>
      `${rk}/${d.name}`.toLowerCase() === lower || `${rk}:${d.name}`.toLowerCase() === lower,
    ));
    if (hit) return folderBounds(comp, hit);
  }
  const active = (state.focusTownId && comps.find(c => c.townId === state.focusTownId)) || (comps.length === 1 ? comps[0] : undefined);
  const district = active?.districts.find(d => d.name === query || d.name.toLowerCase() === lower);
  return active && district ? folderBounds(active, district) : null;
}

function allCompoundsBounds(state: AppState): Bounds | null {
  const comps = state.world?.compounds || [];
  if (!comps.length) return null;
  const map = new Map(comps.map(c => [c.townId, c.bounds]));
  return everythingOn(map);
}

function resolveTarget(state: AppState, target: string | undefined, viewport: { w: number; h: number }): ResolvedShotTarget {
  const all = allCompoundsBounds(state);
  if (!target || target === 'all') {
    if (!all) throw new Error('Map has no repositories to frame.');
    const subjects = (state.world?.compounds || []).map(c => c.townId);
    return { pose: boundsToCamera(all, viewport, FIT_ALL_MAX_SCALE), subjects };
  }
  const fac = matchFactory(state, target);
  if (fac) {
    const townId = townIdOf(fac);
    const comp = state.world?.compounds.find(c => c.townId === townId);
    if (!comp) throw new Error(`Repository is not visible on the map: ${target}`);
    return { pose: boundsToCamera(comp.bounds, viewport, FOCUS_MAX_SCALE), subjects: [townId], place: townId };
  }
  const folder = resolveFolderTarget(state, target);
  if (folder) {
    return { pose: boundsToCamera(folder.bounds, viewport, 2.2), subjects: [folder.comp.townId], place: folder.comp.townId, label: folder.label };
  }
  throw new Error(`Unknown render target: ${target}`);
}

function applyRelease(app: WorldApp, release: boolean | string) {
  const { state } = app;
  const target = typeof release === 'string'
    ? matchFactory(state, release)
    : state.factories.find(f => f.settlement?.releaseReplay) ?? state.factories[0];
  if (!target) throw new Error(`Unknown release repository: ${String(release)}`);
  if (!target.settlement?.releaseReplay) {
    throw new Error(`Repository ${factoryLabel(target)} has no release replay (needs at least two Git tags).`);
  }
  app.snapshots.showRelease(townIdOf(target));
}

function parseIsoOrThrow(name: string, raw: string) {
  const ms = Date.parse(raw);
  if (!Number.isFinite(ms)) throw new Error(`Invalid ${name} timestamp: ${raw}`);
  return ms;
}

function clampHistoricalEnd(state: AppState) {
  const liveActive = (state.externalAgents || []).some(a => a.state === 'working') || (state.expeditions || []).length > 0;
  if (liveActive) return;
  let minT = Infinity;
  let maxT = -Infinity;
  forEachScopedActivity(state, (_townId, fromMs, toMs) => {
    if (fromMs < minT) minT = fromMs;
    if (toMs > maxT) maxT = toMs;
  });
  const extent = timelineExtent(state);
  if (!extent || !Number.isFinite(minT) || !Number.isFinite(maxT)) return;
  // A release is usually tagged just after its last commit; the closing frame still flies it on the hall.
  maxT = Math.max(maxT, latestReleaseAt(state, extent.scoped.map(townIdOf)));
  // Avoid stretching archived/quiet repos across empty years up to today's wall clock.
  if (maxT - minT >= 60_000 && extent.maxT - maxT > 86_400_000) {
    state.tlWinStart = minT;
    state.tlWinEnd = maxT;
  }
}

export function applyTimeRange(state: AppState, job: RenderJobConfig) {
  state.tlWinStart = null;
  state.tlWinEnd = null;
  state.tlWinDays = 0;
  state.tlIn = 0;
  state.tlOut = 1;
  if (job.from || job.to) {
    const extent = timelineExtent(state);
    if (!extent) throw new Error('No historical timeline activity found to render.');
    const start = job.from ? parseIsoOrThrow('from', job.from) : extent.minT;
    const end = job.to ? parseIsoOrThrow('to', job.to) : extent.maxT;
    if (end <= start) throw new Error('Render --to timestamp must be after --from.');
    state.tlWinStart = start;
    state.tlWinEnd = end;
    return;
  }
  if (job.days && job.days > 0) {
    state.tlWinDays = job.days;
    return;
  }
  if (job.hud.summary) {
    // End at the last commit, even for a repo updated today. A very short history
    // gets the player's minimum playback window, without months of idle time.
    const history = timelineExtent({ ...state, lastAt: null });
    if (!history) throw new Error('No Git history found to render.');
    state.lastAt = new Date(Math.max(history.maxT, history.minT + 60_000)).toISOString();
    return;
  }
  if (!job.release) clampHistoricalEnd(state);
}

async function applyVisuals(app: WorldApp, job: RenderJobConfig) {
  const { state } = app;
  if (job.skinUrl) await app.skins.loadSkinUrl(job.skinUrl);
  else if (job.skin) {
    await app.skins.init();
    await app.skins.selectSkin(job.skin, false);
  }
  if (job.lighting) state.lightingMode = job.lighting;
  if (job.labels) {
    state.labelMode = job.labels;
    state.showAllLabels = job.labels === 'all';
  }
  if (job.villageLayout) state.villageLayout = job.villageLayout;
  state.recCounters = job.hud.counters;
}

function buildScriptCamera(state: AppState, job: RenderJobConfig, viewport: { w: number; h: number }) {
  const built = buildScriptedShots(job.shots!, shot => {
    if (shot.pose) return { pose: shot.pose, subjects: (state.world?.compounds || []).map(c => c.townId), label: shot.label };
    return resolveTarget(state, shot.target ?? job.focus, viewport);
  }, job.durationS, viewport);
  const placeLabelAt = (u: number) =>
    built.keyframes.reduce((best, k) => (k.at <= u ? k : best), built.keyframes[0])?.label;
  return { customShots: built.plan, keyframes: built.keyframes, placeLabelAt };
}

function buildStaticCamera(state: AppState, job: RenderJobConfig, viewport: { w: number; h: number }) {
  const fixed = job.camera === 'static' && job.pose
    ? { pose: job.pose, subjects: (state.world?.compounds || []).map(c => c.townId) }
    : resolveTarget(state, job.camera === 'overview' ? (job.focus ?? 'all') : job.focus, viewport);
  const customShots: NonNullable<TimelapseExportOptions['customShots']> = {
    count: 2,
    camera: () => fixed.pose,
    subject: () => fixed.subjects,
    place: fixed.place ? () => ({ townId: fixed.place!, shown: 1 }) : undefined,
  };
  return { customShots, placeLabelAt: fixed.label ? () => fixed.label : undefined };
}

function buildCameraOverride(
  state: AppState,
  job: RenderJobConfig,
  viewport: { w: number; h: number },
): { customShots?: TimelapseExportOptions['customShots']; keyframes?: PlannedShotKey[]; placeLabelAt?: (u: number) => string | undefined } {
  if (job.camera === 'auto' || job.camera === 'reveal') {
    state.followAction = job.followAction;
    return {};
  }
  state.followAction = false;
  if (job.camera === 'script' && job.shots?.length) return buildScriptCamera(state, job, viewport);
  return buildStaticCamera(state, job, viewport);
}

function samplePlannedShots(plan: ClipPlan, frames: number, fps: number, span: { minT: number; maxT: number }) {
  const count = Math.min(frames, 12);
  const samples: { frame: number; seconds: number; epochIso: string; camera?: CameraPose; subjects?: TownId[] }[] = [];
  for (let s = 0; s < count; s++) {
    const frame = count === 1 ? 0 : Math.round((s / (count - 1)) * (frames - 1));
    const frac = plan.frac(frame);
    const epochMs = span.minT + (span.maxT - span.minT) * frac;
    const shotPos = plan.shots ? (frame / Math.max(1, frames - 1)) * (plan.shots.count - 1) : 0;
    samples.push({
      frame,
      seconds: Number((frame / fps).toFixed(3)),
      epochIso: new Date(epochMs).toISOString(),
      camera: plan.shots?.camera(shotPos),
      subjects: plan.shots?.subject(shotPos),
    });
  }
  return samples;
}

function buildPlanReport(
  state: AppState,
  job: RenderJobConfig,
  plan: ClipPlan,
  frames: number,
  keyframes?: PlannedShotKey[],
) {
  const span = timelineSpan(state);
  const repositories = state.factories.map(f => ({ name: factoryLabel(f), townId: townIdOf(f), repoId: f.repoId }));
  return {
    config: job,
    frames,
    pixelWidth: job.width * job.dpr,
    pixelHeight: job.height * job.dpr,
    span: span ? { from: new Date(span.minT).toISOString(), to: new Date(span.maxT).toISOString(), fullFrom: new Date(span.fullMinT).toISOString(), fullTo: new Date(span.fullMaxT).toISOString() } : null,
    repositories,
    keyframes: keyframes ?? null,
    samples: span ? samplePlannedShots(plan, frames, job.fps, span) : [],
  };
}

/**
 * A dependency layout needs every town's complete atlas before the first frame, or the film would start in folders and
 * switch part way. With no town laid out by dependencies the render fails instead of quietly filming folders; a town
 * whose dependencies are unavailable keeps its folders, as on the live map.
 */
async function waitDependencyLayout(app: WorldApp, job: RenderJobConfig, timeoutMs = 300_000) {
  if (job.villageLayout !== 'dependencies') return;
  const { state } = app;
  const deadline = performance.now() + timeoutMs;
  for (;;) {
    app.village.prepareLayouts(state);
    const unavailable = dependenciesUnavailable(state);
    if (unavailable) throw new Error(`Dependency layout unavailable: ${unavailable}`);
    const progress = layoutProgress(state);
    if (!progress?.startsWith('Loading')) return;
    if (performance.now() > deadline) throw new Error(`Timed out loading the dependency layout (${progress}).`);
    await sleep(100);
  }
}

async function prepareStage(app: WorldApp, job: RenderJobConfig) {
  await waitSnapshotReady(app.state);
  await waitFontsReady(!job.planOnly);
  await applyVisuals(app, job);
  await waitDependencyLayout(app, job);
  if (job.release) applyRelease(app, job.release);
  if (job.focus) {
    const fac = matchFactory(app.state, job.focus);
    if (fac) app.state.focusTownId = townIdOf(fac);
  }
  applyTimeRange(app.state, job);
  if (job.format !== 'png' && !timelineSpan(app.state)) {
    throw new Error('This repository has less than 1 minute of commit history. Use --format png to export a still map, or render a repository with multiple commits.');
  }
  app.state.tlLive = false;
  app.rebuildWorld();
}

async function finishRenderOutput(
  token: string,
  job: RenderJobConfig,
  result: { blob: Blob; ext: string; frames: number } | 'unsupported',
  planReport: unknown,
) {
  if (planReport) await postJson('/api/render/plan', token, planReport);
  if (job.planOnly) {
    await postJson('/api/render/complete', token, { planOnly: true });
    return;
  }
  if (result === 'unsupported') {
    if (job.format === 'mp4') throw new Error('Cannot encode MP4. Try a smaller --size or use --chrome with a browser that supports H.264.');
    throw new Error(`Browser cannot encode ${job.format} at ${job.width * job.dpr}x${job.height * job.dpr}. Try --format webm or --format frames.`);
  }
  if (job.format !== 'frames') {
    await postJson('/api/render/progress', token, { phase: 'upload', frame: result.frames, totalFrames: result.frames });
    await postBinary('/api/render/output', token, result.blob, { 'Content-Type': 'application/octet-stream', 'X-Render-Ext': result.ext });
  }
  await postJson('/api/render/complete', token, { frames: result.frames, ext: result.ext });
}

async function preloadLogo(url: string | undefined): Promise<HTMLImageElement | undefined> {
  if (!url) return undefined;
  const img = new Image();
  img.src = url;
  try {
    await img.decode();
    return img;
  } catch {
    throw new Error(`Could not decode custom logo image from ${url}`);
  }
}

function primaryDrillCompound(state: AppState): Compound | undefined {
  const comps = (state.world?.compounds || []).filter(c => c.snap.founded && !c.f.error && c.f.settlement?.head);
  if (!comps.length) return undefined;
  if (state.focusTownId) {
    const focused = comps.find(c => c.townId === state.focusTownId);
    if (focused) return focused;
  }
  return comps.reduce((best, comp) => ((comp.snap.totalLoc || 0) > (best.snap.totalLoc || 0) ? comp : best), comps[0]);
}

function collectDrillMissingTiles(comp: Compound, snap: NonNullable<ReturnType<WorldApp['village']['snapshot']>>) {
  const epoch = comp.epochMs ?? Infinity;
  const missing: number[] = [];
  const paths = candidateDrillPaths(comp, 10);
  for (const path of paths) {
    const ward = findWardByPath(snap.root, snap.tiles, path, missing, { epoch, exact: false });
    if (!ward) continue;
    const tile = snap.tiles.get(ward.id);
    if (!tile) { missing.push(ward.id); continue; }
    // Prefetch first-level interior rooms and one level deeper so multi-level dives never stall.
    const raw = tileNamedWards(tile, ward.path, id => snap.tiles.get(id), epoch, missing);
    const { wards } = unwrapDominantContainer(raw, ward, snap.tiles, epoch, missing);
    const topRooms = [...wards]
      .sort((a, b) => ((b.loc ?? 0) - (a.loc ?? 0)) || ((b.alive ?? b.count) - (a.alive ?? a.count)))
      .slice(0, 6);
    for (const room of topRooms) {
      const roomTile = snap.tiles.get(room.id);
      if (!roomTile) { missing.push(room.id); continue; }
      const nested = tileNamedWards(roomTile, room.path, id => snap.tiles.get(id), epoch, missing);
      for (const child of nested.slice(0, 4)) {
        if (!snap.tiles.has(child.id)) missing.push(child.id);
      }
    }
  }
  return [...new Set(missing)];
}

export async function prepareRevealDrillDown(
  app: WorldApp,
  job: RenderJobConfig,
  viewport: { w: number; h: number },
  timeoutMs = 20_000,
): Promise<DrillDownTarget | undefined> {
  if (job.camera !== 'reveal' || !job.followAction || job.reducedMotion || job.format === 'png') return undefined;
  if (job.villageLayout === 'dependencies' || !app.village.available()) return undefined;
  const totalFrames = Math.max(2, Math.round(job.durationS * job.fps));
  const move = movingFrames(totalFrames, job.fps, job.endHoldS);
  if (move / job.fps < DRILL_MIN_MOVING_S) return undefined;
  const prevFrac = app.state.tlFrac;
  app.state.tlFrac = app.state.tlOut;
  app.rebuildWorld();
  const comp = primaryDrillCompound(app.state);
  if (!comp) {
    app.state.tlFrac = prevFrac;
    app.rebuildWorld();
    return undefined;
  }
  const start = performance.now();
  const deadline = start + timeoutMs;
  const historyDeadline = start + Math.min(16_000, timeoutMs * 0.8);
  app.village.ensure(comp.f);
  while (performance.now() < deadline) {
    const snap = app.village.snapshot(comp.f, performance.now(), true);
    if (snap?.root) {
      if (app.village.isTemporaryHead(comp.f) && performance.now() < historyDeadline) {
        // Refresh the root until the server's history-backed atlas replaces the temporary head-only tree.
        app.village.awaitHistory(comp.f, 250);
      } else {
        const missing = collectDrillMissingTiles(comp, snap);
        if (missing.length) {
          app.village.requestTiles(comp.f, missing);
        } else if (app.village.isTemporaryHead(comp.f) && performance.now() < historyDeadline) {
          app.village.awaitHistory(comp.f, 250);
        } else {
          break;
        }
      }
    }
    await sleep(60);
  }
  const snap = app.village.snapshot(comp.f, performance.now(), true);
  const target = selectDrillDownTarget(comp, snap, viewport) ?? undefined;
  app.state.tlFrac = prevFrac;
  app.rebuildWorld();
  return target;
}

async function executeRenderJob(app: WorldApp, _loop: RenderLoop, token: string) {
  const jobRes = await fetch(apiUrl('/api/render/job', token));
  if (!jobRes.ok) throw new Error(`Could not fetch render job: ${jobRes.status}`);
  const job = normalizeRenderJob(await jobRes.json());
  await prepareStage(app, job);
  const logoImage = await preloadLogo(job.hud.logoUrl);
  const viewport = { w: job.width, h: job.height };
  const drillDown = await prepareRevealDrillDown(app, job, viewport);
  const cam = buildCameraOverride(app.state, job, viewport);
  let lastProgressAt = 0;
  let planReport: unknown = null;
  const result = await app.recorder.exportCustom({
    size: { id: `${job.width}x${job.height}`, label: `${job.width}x${job.height}`, w: job.width, h: job.height, dpr: job.dpr, bitrate: job.bitrate },
    fps: job.fps,
    durationS: job.durationS,
    format: job.format,
    pace: job.pace,
    quietShare: job.quietShare,
    endHoldS: job.endHoldS,
    exposureS: job.exposureS,
    hud: job.hud,
    logoImage,
    stillAt: job.at,
    reducedMotion: job.reducedMotion,
    reveal: job.camera === 'reveal',
    drillDown,
    customShots: cam.customShots,
    placeLabelAt: cam.placeLabelAt,
    planOnly: job.planOnly,
    onPlanned(plan, frames) { planReport = buildPlanReport(app.state, job, plan, frames, cam.keyframes); },
    onProgress(done, total) {
      const now = performance.now();
      if (done !== 1 && done !== total && now - lastProgressAt < 120) return;
      lastProgressAt = now;
      void postJson('/api/render/progress', token, { phase: 'render', frame: done, totalFrames: total }).catch(() => {});
    },
    onFrame: job.format === 'frames' ? async (index, blob) => {
      await postBinary(`/api/render/frame/${index}`, token, blob, { 'Content-Type': 'image/png' });
    } : undefined,
    onThumbnail: job.captureThumbnail ? async (blob) => {
      await postBinary('/api/render/thumbnail', token, blob, { 'Content-Type': 'image/png' });
    } : undefined,
  }, job.dissolve !== false && job.format !== 'png');
  await finishRenderOutput(token, job, result, planReport);
}

export function installRenderRunner(app: WorldApp, loop: RenderLoop) {
  const token = new URLSearchParams(window.location.search).get('render');
  if (!token) return;
  void executeRenderJob(app, loop, token).catch(error => {
    const message = error instanceof Error ? error.message : String(error);
    void postJson('/api/render/error', token, { error: message }).catch(() => {});
  });
}
