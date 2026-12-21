import type { GlRenderer } from '../native-ground';

/** How a cached tile's pixels are computed. It comes with the chosen ground, never decided per tile. */
export type TileShader = { readonly kind: 'cpu' } | { readonly kind: 'webgl'; readonly renderer: GlRenderer };

/** Tests and DOM-free callers shade in JavaScript. */
export const CPU_SHADER: TileShader = Object.freeze({ kind: 'cpu' });
