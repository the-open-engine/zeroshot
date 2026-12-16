/** Pure customizable render job normalization, HUD defaults, and scripted camera shot interpolation. */
import type { CameraPose } from './camera.js';
import type { ShotPlan } from './cameraman.js';
import { EXPORT_FPS } from './export-plan.js';
import type {
  PlannedShotKey,
  RenderCameraMode,
  RenderHudConfig,
  RenderJobConfig,
  RenderShotKeyframe,
  ResolvedRenderHud,
  ResolvedShotTarget,
} from './render-types.js';

export const DEFAULT_RENDER_HUD: ResolvedRenderHud = {
  date: true,
  counters: false,
  floaters: true,
  locator: true,
  place: true,
  openingCard: true,
  closingCard: true,
  watermark: 'zeroshot.sh',
};

export function resolveRenderHud(raw?: Partial<RenderHudConfig>): ResolvedRenderHud {
  if (!raw) return { ...DEFAULT_RENDER_HUD };
  return {
    date: raw.date ?? DEFAULT_RENDER_HUD.date,
    counters: raw.counters ?? DEFAULT_RENDER_HUD.counters,
    floaters: raw.floaters ?? DEFAULT_RENDER_HUD.floaters,
    locator: raw.locator ?? DEFAULT_RENDER_HUD.locator,
    place: raw.place ?? DEFAULT_RENDER_HUD.place,
    openingCard: raw.openingCard ?? DEFAULT_RENDER_HUD.openingCard,
    closingCard: raw.closingCard ?? DEFAULT_RENDER_HUD.closingCard,
    watermark: raw.watermark ?? DEFAULT_RENDER_HUD.watermark,
    summary: raw.summary,
    versions: raw.versions,
    title: raw.title,
    subtitle: raw.subtitle,
    endTitle: raw.endTitle,
    accent: raw.accent,
    logoUrl: raw.logoUrl,
  };
}

function evenDim(value: number, fallback: number) {
  const n = Number.isFinite(value) && value >= 2 ? Math.round(value) : fallback;
  return Math.max(2, n & ~1);
}

function clampRange(value: number | undefined, min: number, max: number, fallback: number) {
  if (typeof value !== 'number' || !Number.isFinite(value)) return fallback;
  return Math.max(min, Math.min(max, value));
}

export function defaultBitrate(width: number, height: number, dpr: number, fps: number) {
  const pixels = width * dpr * height * dpr;
  const scaled = Math.round((pixels / (1920 * 1080)) * (fps / 60) * 12_000_000);
  return Math.max(2_000_000, Math.min(60_000_000, scaled));
}

function normalizeCameraMode(raw: Partial<RenderJobConfig>): RenderCameraMode {
  if (raw.camera) return raw.camera;
  if (raw.shots?.length) return 'script';
  if (raw.pose) return 'static';
  return 'auto';
}

export function normalizeRenderJob(raw: Partial<RenderJobConfig>): RenderJobConfig {
  const width = evenDim(raw.width ?? 1920, 1920);
  const height = evenDim(raw.height ?? 1080, 1080);
  const dpr = clampRange(raw.dpr, 1, 4, 1);
  const fps = Math.round(clampRange(raw.fps, 1, 120, EXPORT_FPS));
  const durationS = clampRange(raw.durationS, 0.25, 600, 30);
  const camera = normalizeCameraMode(raw);
  const followAction = raw.followAction ?? (camera === 'auto' || camera === 'reveal');
  const hud = resolveRenderHud(raw.hud);
  return {
    ...raw,
    width,
    height,
    dpr,
    fps,
    durationS,
    bitrate: clampRange(raw.bitrate, 500_000, 120_000_000, defaultBitrate(width, height, dpr, fps)),
    format: raw.format ?? 'mp4',
    pace: raw.pace ?? 'activity',
    quietShare: raw.quietShare === undefined ? undefined : clampRange(raw.quietShare, 0, 1, 0.25),
    endHoldS: clampRange(raw.endHoldS, 0, 30, 2),
    exposureS: clampRange(raw.exposureS, 0, 10, 0.75),
    camera,
    followAction,
    dissolve: raw.dissolve ?? true,
    hud,
  };
}

function smoothstep(t: number) {
  const u = Math.max(0, Math.min(1, t));
  return u * u * (3 - 2 * u);
}

/** Interpolate poses in world-center + log-scale space so zooms feel visually constant-speed. */
export function interpolatePose(
  a: CameraPose,
  b: CameraPose,
  t: number,
  viewport: { w: number; h: number },
): CameraPose {
  const u = Math.max(0, Math.min(1, t));
  const acx = (viewport.w / 2 - a.x) / a.scale;
  const acy = (viewport.h / 2 - a.y) / a.scale;
  const bcx = (viewport.w / 2 - b.x) / b.scale;
  const bcy = (viewport.h / 2 - b.y) / b.scale;
  const cx = acx + (bcx - acx) * u;
  const cy = acy + (bcy - acy) * u;
  const scale = a.scale * Math.pow(b.scale / Math.max(1e-6, a.scale), u);
  return { scale, x: viewport.w / 2 - cx * scale, y: viewport.h / 2 - cy * scale };
}

function resolveKeyAt(shot: RenderShotKeyframe, idx: number, total: number, durationS: number) {
  if (typeof shot.seconds === 'number' && Number.isFinite(shot.seconds)) {
    return Math.max(0, Math.min(1, shot.seconds / Math.max(0.01, durationS)));
  }
  if (typeof shot.at === 'number' && Number.isFinite(shot.at)) {
    return Math.max(0, Math.min(1, shot.at));
  }
  return total <= 1 ? 0 : idx / (total - 1);
}

function scalePoseAroundCenter(pose: CameraPose, factor: number, viewport: { w: number; h: number }): CameraPose {
  if (!Number.isFinite(factor) || factor <= 0 || Math.abs(factor - 1) < 1e-6) return pose;
  const cx = (viewport.w / 2 - pose.x) / pose.scale;
  const cy = (viewport.h / 2 - pose.y) / pose.scale;
  const scale = Math.max(0.05, pose.scale * factor);
  return { scale, x: viewport.w / 2 - cx * scale, y: viewport.h / 2 - cy * scale };
}

function sampleSegment(keys: PlannedShotKey[], u: number, viewport: { w: number; h: number }) {
  if (u <= keys[0].at) return { pose: keys[0].pose, active: keys[0] };
  const last = keys[keys.length - 1];
  if (u >= last.at) return { pose: last.pose, active: last };
  for (let i = 0; i < keys.length - 1; i++) {
    const a = keys[i];
    const b = keys[i + 1];
    if (u > b.at) continue;
    const span = Math.max(1e-9, b.at - a.at);
    const local = (u - a.at) / span;
    if (b.ease === 'cut') return { pose: local >= 1 ? b.pose : a.pose, active: local >= 1 ? b : a };
    const eased = b.ease === 'linear' ? local : smoothstep(local);
    return { pose: interpolatePose(a.pose, b.pose, eased, viewport), active: local < 0.5 ? a : b };
  }
  return { pose: last.pose, active: last };
}

export function buildScriptedShots(
  shots: RenderShotKeyframe[],
  resolveTarget: (shot: RenderShotKeyframe) => ResolvedShotTarget,
  durationS: number,
  viewport: { w: number; h: number },
): { plan: ShotPlan & { count: number }; keyframes: PlannedShotKey[] } {
  const keys = shots.map((shot, idx) => {
    const at = resolveKeyAt(shot, idx, shots.length, durationS);
    const resolved = resolveTarget(shot);
    const pose = scalePoseAroundCenter(resolved.pose, shot.padding ?? 1, viewport);
    return {
      at,
      seconds: at * durationS,
      target: shot.target,
      pose,
      ease: shot.ease ?? 'smooth',
      subjects: resolved.subjects,
      place: resolved.place,
      label: shot.label ?? resolved.label,
    };
  }).sort((a, b) => a.at - b.at);
  const count = 1001;
  const progress = (pos: number) => Math.max(0, Math.min(1, pos / (count - 1)));
  const placeOf = (pos: number) => {
    const seg = sampleSegment(keys, progress(pos), viewport);
    const key = keys.find(k => k === seg.active);
    return key?.place ? { townId: key.place, shown: 1 } : null;
  };
  return {
    keyframes: keys.map(({ place: _place, ...rest }) => rest),
    plan: {
      count,
      camera: pos => sampleSegment(keys, progress(pos), viewport).pose,
      subject: pos => sampleSegment(keys, progress(pos), viewport).active.subjects,
      place: placeOf,
    },
  };
}
