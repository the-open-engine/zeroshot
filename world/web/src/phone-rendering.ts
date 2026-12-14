/** Match the phone layout breakpoint. Keep text in the DOM crisp while reducing map raster work. */
export const PHONE_MEDIA_QUERY = '(max-width: 760px), (max-height: 500px) and (pointer: coarse)';
export const PHONE_FRAME_MS = 1000 / 30;
let phoneMedia: MediaQueryList | undefined;

export function isPhoneViewport() {
  return (phoneMedia ??= window.matchMedia(PHONE_MEDIA_QUERY)).matches;
}

export function mapFrameInterval(phone: boolean, recording = false) {
  return !recording && phone ? PHONE_FRAME_MS : 0;
}

export function mapPixelRatio(phone: boolean, deviceRatio: number) {
  return phone ? Math.min(deviceRatio, 1) : deviceRatio;
}
