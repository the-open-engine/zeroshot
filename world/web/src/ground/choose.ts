/**
 * Which way the World skin draws its terrain and town ground, and why. Pure, so every row of the table is tested.
 *
 * `viewport` shades the whole screen again whenever the camera moves: the sharpest picture, and a few
 * milliseconds a frame on a GPU. `tiles` shades map-anchored tiles once and reuses them while the camera moves,
 * which is what a renderer without a GPU can afford: there a full-screen shade takes about a second.
 * A capture (PNG or video frame) renders each frame once at export density, so nothing could reuse a tile and
 * it shades the viewport whenever WebGL2 can.
 *
 * Tiles are shaded in JavaScript where WebGL2 runs on the CPU: reading each tile back from a software
 * renderer cost more than computing it in JavaScript (first map 690-735 ms against 460-500 ms in headless
 * Chrome with SwiftShader).
 */
export type GroundComposer = 'viewport' | 'tiles';
export type GroundShaderKind = 'webgl' | 'cpu';
export type GroundSetting = 'auto' | GroundComposer;
export type GroundPurpose = 'screen' | 'capture';
export const GROUND_SETTINGS: readonly GroundSetting[] = ['auto', 'viewport', 'tiles'];

export interface GraphicsProbe {
  readonly webgl2: boolean;
  /** The GPU name the browser reports, when it reports one. */
  readonly renderer?: string;
  /** False when the browser could not create the surfaces a viewport layer keeps. Unknown until tried. */
  readonly viewportSurfaces?: boolean;
}
export interface GroundChoice { readonly composer: GroundComposer; readonly shader: GroundShaderKind; readonly reason: string }

const SOFTWARE_RENDERER = /swiftshader|llvmpipe|softpipe|lavapipe|software|basic render driver/i;
export const isSoftwareRenderer = (name = '') => SOFTWARE_RENDERER.test(name);

export function chooseGround(setting: GroundSetting, probe: GraphicsProbe, purpose: GroundPurpose = 'screen'): GroundChoice {
  if (!probe.webgl2) return { composer: 'tiles', shader: 'cpu', reason: 'this browser offers no WebGL2' };
  const software = isSoftwareRenderer(probe.renderer);
  const tiles = (reason: string): GroundChoice => ({ composer: 'tiles', shader: software ? 'cpu' : 'webgl', reason });
  if (probe.viewportSurfaces === false) return tiles('this browser cannot keep a viewport surface');
  if (purpose === 'capture') return { composer: 'viewport', shader: 'webgl', reason: 'a capture shades each frame once' };
  if (setting === 'tiles') return tiles('ground=tiles');
  if (setting === 'viewport') return { composer: 'viewport', shader: 'webgl', reason: 'ground=viewport' };
  if (software) return tiles(`${probe.renderer} shades on the CPU`);
  return { composer: 'viewport', shader: 'webgl', reason: probe.renderer ? `GPU: ${probe.renderer}` : 'GPU' };
}

/** `?ground=` wins over the saved `zw.ground`. Anything else reads as auto. */
export function readGroundSetting(search: string, saved?: string | null): GroundSetting {
  const asked = new URLSearchParams(search).get('ground') ?? saved ?? 'auto';
  return (GROUND_SETTINGS as readonly string[]).includes(asked) ? asked as GroundSetting : 'auto';
}
