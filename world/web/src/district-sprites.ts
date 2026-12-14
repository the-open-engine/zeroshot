/** Static district artwork at overview zoom. Each map retains at most 16 MiB of sprite pixels. */
import type { Building } from './layout/types';
import type { DistrictItem } from './skin-types';
import type { RenderEnv } from './world-types';
import { shadowOffset } from './lighting/geometry';
import { cameraViewRect, pointInView } from './view-cull';
import { FACADE_LOD, P } from './iso-primitives';
import { drawDistrictStructure } from './render-districts';

// Each interval has identical roof, window and facade detail.
const detailBand = (scale: number) => Number(scale >= FACADE_LOD) + Number(scale >= 0.5) + Number(scale >= 0.78) + Number(scale >= 0.85);
const PAGE = 1024;
const MAX_PAGES = 4;

interface AtlasPage {
  ctx: CanvasRenderingContext2D;
  x: number; y: number; rowHeight: number;
}
interface Sprite {
  page: AtlasPage;
  x: number; y: number; width: number; height: number;
  left: number; top: number;
  alpha: number; hot: boolean; ruin: number; detail: number;
}

/** Pack buildings on one canvas per page so a zoom step uploads a handful of textures. */
function reserve(page: AtlasPage, width: number, height: number) {
  const nextRow = page.x + width + 2 > PAGE;
  const x = nextRow ? 1 : page.x, y = nextRow ? page.y + page.rowHeight : page.y;
  if (y + height + 1 > PAGE) return;
  page.x = x + width + 2;
  page.y = y;
  page.rowHeight = Math.max(nextRow ? 0 : page.rowHeight, height + 2);
  return { page, x, y, width, height };
}

function spriteKey(sub: Building) {
  return `${sub.x.toFixed(2)},${sub.y.toFixed(2)}|${sub.arch}|${sub.townStyle}|${sub.shape}|${sub.roofStyle}|${sub.seed}|${sub.rx.toFixed(2)}|${sub.ry.toFixed(2)}|${sub.tall.toFixed(1)}|${sub.roofH}|${sub.stories}|${sub.masonry}|${sub.chimney ? 1 : 0}|${sub.roof}`;
}

class DistrictSprites {
  private byBuilding = new WeakMap<Building, Sprite>();
  private byKey = new Map<string, Sprite>();
  private pages: AtlasPage[] = [];
  private resetWorld: RenderEnv['state']['world'] = null;

  constructor(readonly level: number) {}

  private reset(world: RenderEnv['state']['world']) {
    this.byBuilding = new WeakMap();
    this.byKey.clear();
    this.resetWorld = world;
    for (const p of this.pages) { p.ctx.clearRect(0, 0, PAGE, PAGE); p.x = 1; p.y = 1; p.rowHeight = 0; }
  }

  private slot(width: number, height: number, world: RenderEnv['state']['world']) {
    if (width + 2 > PAGE || height + 2 > PAGE) return;
    for (const page of this.pages) {
      const slot = reserve(page, width, height);
      if (slot) return slot;
    }
    if (this.pages.length >= MAX_PAGES) {
      if (this.resetWorld === world) return;
      this.reset(world);
      return reserve(this.pages[0], width, height);
    }
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = PAGE;
    const page = { ctx: canvas.getContext('2d')!, x: 1, y: 1, rowHeight: 0 };
    this.pages.push(page);
    return reserve(page, width, height);
  }

  private allocate({ sub }: DistrictItem, key: string, world: RenderEnv['state']['world']) {
    const [x, y] = P(sub.x, sub.y);
    const pad = (sub.rx + sub.ry) * 40 + 32;
    const [dx, dy] = shadowOffset(sub.peakZ + 5);
    const left = Math.floor(x - pad + Math.min(0, dx)), top = Math.floor(y - sub.peakZ - pad);
    const width = Math.ceil((x + pad + Math.max(0, dx) - left + 2) * this.level);
    const height = Math.ceil((y + pad + Math.max(0, dy) - top + 2) * this.level);
    const slot = this.slot(width, height, world);
    if (!slot) return;
    const sprite = { ...slot, left, top, alpha: -1, hot: false, ruin: 0, detail: -1 };
    this.byBuilding.set(sub, sprite);
    this.byKey.set(key, sprite);
    return sprite;
  }

  draw(env: RenderEnv, item: DistrictItem) {
    let sprite = this.byBuilding.get(item.sub);
    if (!sprite) {
      const key = spriteKey(item.sub);
      sprite = this.byKey.get(key) ?? this.allocate(item, key, env.state.world);
      if (sprite) this.byBuilding.set(item.sub, sprite);
    }
    if (!sprite) { drawDistrictStructure(env, item); return; }
    const { x, y, width, height, left, top } = sprite;
    const ctx = sprite.page.ctx;
    const detail = detailBand(env.cam.scale);
    if (sprite.alpha !== env.ctx.globalAlpha || sprite.hot !== item.isHot || sprite.ruin !== item.ruin || sprite.detail !== detail) {
      ctx.save();
      ctx.beginPath();
      ctx.rect(x, y, width, height);
      ctx.clip();
      ctx.clearRect(x, y, width, height);
      ctx.setTransform(this.level, 0, 0, this.level, x - left * this.level, y - top * this.level);
      sprite.alpha = ctx.globalAlpha = env.ctx.globalAlpha;
      sprite.hot = item.isHot;
      sprite.ruin = item.ruin;
      sprite.detail = detail;
      drawDistrictStructure({ ...env, ctx }, item);
      ctx.restore();
    }
    // Overlapping faces already include the original opacity.
    env.ctx.globalAlpha = 1;
    env.ctx.drawImage(ctx.canvas, x, y, width, height, left, top, width / this.level, height / this.level);
    env.ctx.globalAlpha = sprite.alpha;
  }
}

const caches = new WeakMap<RenderEnv['state'], DistrictSprites>();
export function drawDistrictSprite(env: RenderEnv, item: DistrictItem) {
  const { cam } = env;
  const { sub } = item;
  const reach = (sub.rx + sub.ry) * 40 + sub.peakZ + 48;
  if (!pointInView(cameraViewRect(cam), sub.x, sub.y, { side: reach, up: reach, down: reach })) return;
  if (cam.scale > 2 || cam !== env.state.cam || typeof document === 'undefined') {
    drawDistrictStructure(env, item);
    return;
  }
  // Round upward so even the largest camera in this octave can reuse the sprite at native density.
  const level = Math.max(0.5, 2 ** Math.ceil(Math.log2(cam.scale * cam.dpr)));
  let cache = caches.get(env.state);
  if (!cache || cache.level !== level) {
    cache = new DistrictSprites(level);
    caches.set(env.state, cache);
  }
  cache.draw(env, item);
}
