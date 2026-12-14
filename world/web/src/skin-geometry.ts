import type { Factory } from './factory-types.js';
import type { RenderEnv } from './world-types.js';
import { setLightingTheme } from './lighting/index';
import { PALETTES, TONE } from './constants';
import { fmtLoc, short } from './format';
import { createIsoKit } from './iso-kit';
import { P, toScreen } from './iso-primitives';
import { samplePolyline } from './layout/roads';
import { hash2, mixHex, prng, shade, strSeed, townMetrics, vnoise, weatherHex } from './math';
import { isRepo, overall } from './selectors';
import { AOE_TOKENS } from './skins/world';

export function buildSkinIsoKit(env: RenderEnv) {
  const { ctx, cam, state, reducedMotion } = env;
  setLightingTheme(ctx, state.activeSkin?.id || 'world');
  const helpers = {
    _env: env,
    P,
    toScreen: (x: number, y: number, z = 0) => toScreen(cam, x, y, z),
    shade, mixHex, weatherHex, hash2, vnoise, prng, strSeed, samplePolyline,
    fmtLoc, short, still: { matches: reducedMotion },
    overall: (f: Factory, ep: number | null) => overall(state, f, ep),
    isRepo,
    townRx: (m: number) => townMetrics(m).rx,
    townRy: (m: number) => townMetrics(m).rx,
    townWallR: (m: number) => townMetrics(m).wallR,
    townApexZ: (m: number) => townMetrics(m).apexZ,
    townCoreR: (m: number) => townMetrics(m).coreR,
    roofPalette: PALETTES.roofs,
    tone: TONE,
    tokens: state.activeSkin?.tokens || AOE_TOKENS,
  };
  return createIsoKit(ctx, cam, helpers);
}

export type SkinGeometry = ReturnType<typeof buildSkinIsoKit>;
