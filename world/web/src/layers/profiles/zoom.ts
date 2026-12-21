import type { ScreenCamera } from '../../skin-types';

/** The open compound in local tile units. West to east runs along +x, and
 * the graph gantry stands along the north wall (−y) above the run courtyard. */
export const HALF_X = 2.05;
export const HALF_Y = 1.7;
/** Ground reserved for one compound, including its east output dock. */
export const PLOT_RADIUS = Math.hypot(HALF_X, HALF_Y);
/** Projected half extents of the footprint diamond in pixels at scale 1. */
export const SCREEN_HALF_W = (HALF_X + HALF_Y) * 32;
export const SCREEN_HALF_H = (HALF_X + HALF_Y) * 16;
/** Pixel heights of the courtyard paving, the raised gantry deck and the back wall. */
export const YARD_Z = 3;
export const GANTRY_Z = 9;
export const WALL_Z = 24;

function openScale(cam: ScreenCamera) {
  return Math.max(1.15, Math.min(2.6, cam.w / 300, cam.h / 190));
}

export function floorArea(cam: ScreenCamera, item: { x: number; y: number }) {
  // Include the back wall and name. Give stations more room on narrow screens.
  const radius = cam.w <= 480 ? 1.55 : 1.8;
  // Center between the two rows of phone controls and the bottom sheet.
  const inset = cam.w <= 480 && cam.h > cam.w ? 1.42 : .4;
  return { x: item.x - inset, y: item.y - inset, radius, minScale: openScale(cam) };
}

/** Station names, the work caption and run selection appear once the camera
 * frames one compound. The courtyard itself is visible at every zoom. */
export function closeView(cam: ScreenCamera) {
  return cam.scale >= Math.max(1.05, openScale(cam) * .72);
}
