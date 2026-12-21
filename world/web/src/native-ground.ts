/** WebGL2 surfaces that shade terrain and towns. `ground/` decides whether and how they are used. */
import type { ViewRect } from './view-cull';
import { canyonMaterial } from './canyon-shader';
import { contourMaterial } from './contour-shader';
import { townMaterial } from './ground-shader';
import { pixelNoise, terrainMaterial } from './terrain-shader';
import { qnoise } from './terrain-noise';
import type { ScreenCamera } from './skin-types';
import type { SettlementClearing } from './settlement-clearing';

const vertex = `#version 300 es
void main() {
  vec2 corner=vec2((gl_VertexID<<1)&2,gl_VertexID&2);
  gl_Position=vec4(corner*2.-1.,0.,1.);
}`;
const fragment = `#version 300 es
precision highp float;
precision highp int;
uniform highp sampler2D field;
uniform vec4 camera;
uniform vec3 fieldOrigin;
uniform int kind;
out vec4 color;
${pixelNoise}
${terrainMaterial}
${townMaterial}
${contourMaterial}
${canyonMaterial}
void main() {
  vec2 pixel=vec2(gl_FragCoord.x,camera.w-gl_FragCoord.y);
  vec2 iso=(pixel-camera.xy)/camera.z;
  vec2 w=vec2(iso.y/32.+iso.x/64.,iso.y/32.-iso.x/64.);
  if (kind==3) { color=town(w); color.rgb*=color.a; }
  else if (kind==5) color=vec4(contours(w,camera.z)/255.,1.);
  else if (kind==6) color=vec4(canyon(w,camera.z)/255.,1.);
  else color=vec4(ground(w,pixel,camera.z,kind)/255.,1.);
}`;

function makeShader(gl: WebGL2RenderingContext, type: number, source: string) {
  const shader = gl.createShader(type)!;
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  return shader;
}

interface ScalarGrid { width: number; height: number; data: Float32Array }
function upload(gl: WebGL2RenderingContext, grid: ScalarGrid) {
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.R32F, grid.width, grid.height, 0, gl.RED, gl.FLOAT, grid.data);
}
function bindTexture(gl: WebGL2RenderingContext, unit: number, filter: number = gl.NEAREST) {
  gl.activeTexture(gl.TEXTURE0 + unit);
  const texture = gl.createTexture()!;
  gl.bindTexture(gl.TEXTURE_2D, texture);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, filter);
  gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, filter);
  return texture;
}

/**
 * A WebGL2 surface, or null where the browser offers none. `retain` keeps the shaded pixels for a viewport layer.
 * Software renderers are allowed here. Whether one is fast enough for a layer is `ground/choose.ts`'s decision.
 */
export function createRenderer(retain = false) {
  if (typeof WebGL2RenderingContext === 'undefined') return null;
  const canvas = retain && typeof OffscreenCanvas !== 'undefined' ? new OffscreenCanvas(1, 1) : document.createElement('canvas');
  const gl = canvas.getContext('webgl2', { preserveDrawingBuffer: retain && !('transferToImageBitmap' in canvas), antialias: false, depth: false, stencil: false }) as WebGL2RenderingContext | null;
  if (!gl || typeof gl.createShader !== 'function') return null;
  const program = gl.createProgram()!;
  for (const [type, source] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]] as const) {
    const shader = makeShader(gl, type, source);
    gl.attachShader(program, shader);
    gl.deleteShader(shader);
  }
  gl.linkProgram(program);
  if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return null;
  gl.useProgram(program);
  const location = (name: string) => gl.getUniformLocation(program, name);
  gl.uniform1i(location('lattice'), 0);
  gl.uniform1i(location('field'), 1);
  bindTexture(gl, 0, gl.LINEAR);
  const lattice = Float32Array.from({ length: 256 * 256 }, (_, i) => qnoise(i & 255, i >>> 8));
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.R16F, 256, 256, 0, gl.RED, gl.FLOAT, lattice);
  const scratch = bindTexture(gl, 1);
  upload(gl, { width: 1, height: 1, data: new Float32Array(1) });
  return { canvas, gl, maxSize: gl.getParameter(gl.MAX_VIEWPORT_DIMS) as Int32Array, scratch, textures: new Map<ScalarGrid, WebGLTexture>(), origin: location('fieldOrigin'), camera: location('camera'), kind: location('kind'), grade: location('townGrade'), count: location('outlineCount') };
}

export type GlRenderer = NonNullable<ReturnType<typeof createRenderer>>;

/** The GPU's name as the browser reports it, such as "ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device ...))". */
export function rendererName(gl: WebGL2RenderingContext) {
  const info = gl.getExtension('WEBGL_debug_renderer_info');
  return String(gl.getParameter(info ? info.UNMASKED_RENDERER_WEBGL : gl.RENDERER) ?? '');
}

/** Give a surface back to the browser, which caps how many WebGL contexts a page may hold. */
export function releaseRenderer(r: GlRenderer | null) {
  r?.gl.getExtension('WEBGL_lose_context')?.loseContext();
}

export function outlineGrid(clearing: SettlementClearing, near: SettlementClearing[]) {
  const rings = [clearing, ...near];
  const width = 4 + Math.max(...rings.map(r => r.radii.length));
  const data = new Float32Array(width * rings.length);
  rings.forEach((r, i) => {
    data.set([r.cx, r.cy, r.maxR, r.radii.length], i * width);
    data.set(r.radii, i * width + 4);
  });
  return { width, height: rings.length, data };
}

function sizeSurface(canvas: HTMLCanvasElement | OffscreenCanvas, cam: ScreenCamera, gl: WebGL2RenderingContext) {
  if (canvas.width !== cam.w) canvas.width = cam.w;
  if (canvas.height !== cam.h) canvas.height = cam.h;
  gl.viewport(0, 0, cam.w, cam.h);
}

type GroundMaterial = { kind: 'land' | 'sea' | 'canyon' } | { kind: 'coast'; grid: ScalarGrid }
  | { kind: 'geography' | 'contours'; grid: ScalarGrid & { x: number; y: number; step: number } }
  | { kind: 'town'; grid: ScalarGrid; maturity: number; ruin: number };
const kinds = { coast: 0, land: 1, sea: 2, town: 3, geography: 4, contours: 5, canyon: 6 };

function bindGrid(r: GlRenderer, grid: ScalarGrid, reusable: boolean) {
  const { gl, textures } = r;
  if (!reusable) {
    gl.bindTexture(gl.TEXTURE_2D, r.scratch);
    upload(gl, grid);
    return;
  }
  const hit = textures.get(grid);
  if (hit) {
    gl.bindTexture(gl.TEXTURE_2D, hit);
    return;
  }
  if (textures.size >= 64) {
    const oldest = textures.keys().next().value!;
    gl.deleteTexture(textures.get(oldest)!);
    textures.delete(oldest);
  }
  textures.set(grid, bindTexture(gl, 1));
  upload(gl, grid);
}

function shade(r: GlRenderer, material: GroundMaterial) {
  const { gl } = r;
  if ('grid' in material) bindGrid(r, material.grid, material.kind !== 'coast');
  if (material.kind === 'geography' || material.kind === 'contours') gl.uniform3f(r.origin, material.grid.x, material.grid.y, material.grid.step);
  if (material.kind === 'town') {
    gl.uniform2f(r.grade, material.maturity, material.ruin);
    gl.uniform1i(r.count, material.grid.height);
  }
  gl.uniform1i(r.kind, kinds[material.kind]);
  gl.drawArrays(gl.TRIANGLES, 0, 3);
}

/** Input textures hold scalar elevation or outline measurements. The fragment shader produces every output pixel. */
export function paintNativeGround(ctx: CanvasRenderingContext2D, cam: ScreenCamera, material: GroundMaterial, r: GlRenderer) {
  const { gl, canvas, camera } = r;
  sizeSurface(canvas, cam, gl);
  gl.uniform4f(camera, cam.x * cam.dpr, cam.y * cam.dpr, cam.scale * cam.dpr, cam.h);
  shade(r, material);
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.drawImage(canvas, 0, 0);
}

type PaintMaterial = (material: GroundMaterial, bounds?: ViewRect) => void;

function screenClip(gl: WebGL2RenderingContext, cam: ScreenCamera, b: ViewRect) {
  const scale = cam.scale * cam.dpr;
  const x = Math.max(0, Math.floor(cam.x * cam.dpr + b.x0 * scale));
  const y = Math.max(0, Math.floor(cam.y * cam.dpr + b.y0 * scale));
  const right = Math.min(gl.drawingBufferWidth, Math.ceil(cam.x * cam.dpr + b.x1 * scale));
  const bottom = Math.min(gl.drawingBufferHeight, Math.ceil(cam.y * cam.dpr + b.y1 * scale));
  if (right <= x || bottom <= y) return false;
  gl.scissor(x, gl.drawingBufferHeight - bottom, right - x, bottom - y);
  return true;
}

function paintViewport(r: GlRenderer, cam: ScreenCamera, transparent: boolean, paint: (draw: PaintMaterial) => void) {
  const { gl } = r;
  if (transparent) {
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
    gl.enable(gl.SCISSOR_TEST);
  }
  paint((material, bounds) => {
    if (!bounds || screenClip(gl, cam, bounds)) shade(r, material);
  });
  gl.disable(gl.SCISSOR_TEST);
}

type PaintLayer = (draw: PaintMaterial) => void;

function renderLayer(r: GlRenderer, cam: ScreenCamera, size: { width: number; height: number }, transparent: boolean, paint: PaintLayer) {
  const { gl, canvas, maxSize } = r;
  const fit = Math.min(1, maxSize[0] / size.width, maxSize[1] / size.height);
  sizeSurface(canvas, { ...cam, w: Math.round(size.width * fit), h: Math.round(size.height * fit) }, gl);
  // Below display density only when the screen exceeds the GPU's viewport or the browser allocated less.
  const shaded = { ...cam, dpr: cam.dpr * gl.drawingBufferWidth / size.width };
  gl.viewport(0, 0, gl.drawingBufferWidth, gl.drawingBufferHeight);
  gl.uniform4f(r.camera, cam.x * shaded.dpr, cam.y * shaded.dpr, cam.scale * shaded.dpr, gl.drawingBufferHeight);
  paintViewport(r, shaded, transparent, paint);
}

export type ViewportLayer = (
  ctx: CanvasRenderingContext2D,
  cam: ScreenCamera,
  content: string,
  paint: PaintLayer,
  interactive?: boolean,
) => boolean;

interface CachedViewport {
  x: number;
  y: number;
  scale: number;
  dpr: number;
  width: number;
  height: number;
  full: boolean;
}

/**
 * Shade at the display density and transfer the completed layer only when its camera or content changes.
 * During active zoom/pan (`interactive`), reproject the cached bitmap directly on the 2D canvas (or shade
 * at half density when panning past its bounds) and return `false` so the caller schedules one crisp settle pass.
 */
export function nativeViewport(view: GlRenderer, transparent: boolean): ViewportLayer {
  let lastPose = '';
  let lastContent: string | undefined;
  let cached: CachedViewport | undefined;
  let bitmap: ImageBitmap | undefined;
  return (ctx, cam, content, paint, interactive = false) => {
    const width = Math.round(cam.w * cam.dpr), height = Math.round(cam.h * cam.dpr);
    const pose = [cam.x, cam.y, cam.scale, cam.dpr, width, height].join(',');
    const source = bitmap ?? view.canvas;

    if (interactive && cached && content === lastContent && (bitmap || view.canvas.width > 1)) {
      const ratio = (cam.scale * cam.dpr) / (cached.scale * cached.dpr);
      const dx = cam.x * cam.dpr - cached.x * cached.dpr * ratio;
      const dy = cam.y * cam.dpr - cached.y * cached.dpr * ratio;
      const dw = cached.width * ratio;
      const dh = cached.height * ratio;
      const covers = dx <= 1 && dy <= 1 && dx + dw >= width - 1 && dy + dh >= height - 1;
      if (covers && ratio >= 0.45 && ratio <= 2.2) {
        ctx.setTransform(1, 0, 0, 1, 0, 0);
        ctx.drawImage(source, dx, dy, dw, dh);
        const scale = cam.scale * cam.dpr;
        ctx.setTransform(scale, 0, 0, scale, cam.x * cam.dpr, cam.y * cam.dpr);
        return false;
      }
    }

    const needFull = !interactive;
    if (pose !== lastPose || content !== lastContent || (needFull && !cached?.full)) {
      const factor = interactive ? 0.5 : 1;
      const rw = Math.max(1, Math.round(width * factor));
      const rh = Math.max(1, Math.round(height * factor));
      const renderCam = factor === 1 ? cam : { ...cam, dpr: cam.dpr * factor };
      renderLayer(view, renderCam, { width: rw, height: rh }, transparent, paint);
      if ('transferToImageBitmap' in view.canvas) {
        bitmap?.close();
        bitmap = view.canvas.transferToImageBitmap();
      }
      lastPose = pose;
      lastContent = content;
      cached = { x: cam.x, y: cam.y, scale: cam.scale, dpr: cam.dpr, width, height, full: needFull };
    }
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.drawImage(bitmap ?? view.canvas, 0, 0, width, height);
    const scale = cam.scale * cam.dpr;
    ctx.setTransform(scale, 0, 0, scale, cam.x * cam.dpr, cam.y * cam.dpr);
    return Boolean(cached?.full);
  };
}
