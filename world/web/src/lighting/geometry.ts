/** Ground-space ENE sun shared by terrain normals and structure projections. */
export const SUN_X = 0.66;
export const SUN_Y = -0.75;

export interface ShadowSpec {
  x: number; y: number; rx: number; ry: number; height: number; groundZ?: number;
}
export type LightingTheme = 'world' | 'orbital' | 'blueprint';
export const LIGHTING = {
  world: { color: '#40372e', alpha: 0.3, softness: 3, contact: 0.16 },
  orbital: { color: '#030712', alpha: 0.62, softness: 1.4, contact: 0.32 },
  blueprint: { color: '#020c1d', alpha: 0.22, softness: 1, contact: 0.12 },
} as const;

/** Height is in projected pixels. Convert to tile units before projecting the ground vector. */
export function shadowOffset(height: number): [number, number] {
  const reach = Math.max(0, height) / 48;
  const dx = -SUN_X * reach, dy = -SUN_Y * reach;
  return [(dx - dy) * 32, (dx + dy) * 16];
}

/** Convex swept footprint, relative to its ground anchor. No camera or DOM dependencies. */
export function shadowHull(rx: number, ry: number, height: number): number[][] {
  const [dx, dy] = shadowOffset(height);
  const base = [[(-rx + ry) * 32, (-rx - ry) * 16], [(rx + ry) * 32, (rx - ry) * 16],
    [(rx - ry) * 32, (rx + ry) * 16], [(-rx - ry) * 32, (-rx + ry) * 16]];
  if (height <= 0) return base;
  // This sun projects between the two west-facing footprint edges. Keep the exposed east
  // corners and the translated west corners, giving the exact six-point swept silhouette.
  const moved = (i: number) => [base[i][0] + dx, base[i][1] + dy];
  return [base[0], base[1], base[2], moved(2), moved(3), moved(0)];
}
