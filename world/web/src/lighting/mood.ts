/** Pure lighting preferences and deterministic daylight, shared by the map and video frames. */
export type LightingMode = 'day' | 'dusk' | 'night' | 'auto';
export const LIGHTING_OPTIONS: readonly { value: LightingMode; label: string; title?: string }[] = [
  { value: 'day', label: 'Day' }, { value: 'dusk', label: 'Dusk' }, { value: 'night', label: 'Night' },
  { value: 'auto', label: 'Auto', title: 'Local time live · one smooth day cycle per replay' },
];
export function parseLightingMode(raw: string): LightingMode {
  return LIGHTING_OPTIONS.find(option => option.value === raw)?.value ?? 'day';
}
const smooth = (value: number) => { const x = Math.max(0, Math.min(1, value)); return x * x * (3 - 2 * x); };
function localHour(ms: number) {
  const date = new Date(ms);
  return date.getHours() + date.getMinutes() / 60 + date.getSeconds() / 3600;
}
export interface LightingClock { live: boolean; nowMs: number; fraction: number; endMs: number }
/** No previous-frame state or animation clock, so seeking and encoding resolve the same picture. */
export function lightingStrength(mode: LightingMode, clock: LightingClock): number {
  if (mode === 'day') return 0;
  if (mode === 'dusk') return 0.45;
  if (mode === 'night') return 1;
  const hour = clock.live ? localHour(clock.nowMs) : localHour(clock.endMs) + 24 * (Math.max(0, Math.min(1, clock.fraction)) - 1);
  const h = ((hour % 24) + 24) % 24;
  return 1 - smooth((h - 5) / 3) + smooth((h - 17) / 4);
}

const DEFAULT_LIGHTING = Object.freeze({ dusk: '#684354', night: '#101832', glow: '#ffd08a' });

export function lightingPalette(tokens?: { lighting?: { dusk: string; night: string; glow: string } }) {
  return tokens?.lighting ?? DEFAULT_LIGHTING;
}

export function needsLightingTick(mode: LightingMode | undefined, live: boolean) {
  return live && mode === 'auto';
}
