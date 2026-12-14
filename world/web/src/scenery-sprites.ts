import type { ScreenCamera } from './skin-types';

interface SpriteBox { left: number; top: number; width: number; height: number }

/** Reuse the small set of scenery variants at each terrain resolution while retaining depth order. */
export function scenerySprites(box: SpriteBox) {
  const sprites = new Map<string, HTMLCanvasElement>();
  let pixels = 0;
  return (target: { ctx: CanvasRenderingContext2D; cam: ScreenCamera }, anchor: number[], variant: string, paint: (ctx: CanvasRenderingContext2D) => void) => {
    const level = Math.max(1, 2 ** Math.ceil(Math.log2(target.cam.scale * target.cam.dpr)));
    if (level > 8) {
      target.ctx.save();
      target.ctx.translate(anchor[0], anchor[1]);
      paint(target.ctx);
      target.ctx.restore();
      return;
    }
    const key = variant + ':' + level;
    let sprite = sprites.get(key);
    if (!sprite) {
      sprite = document.createElement('canvas');
      sprite.width = Math.ceil(box.width * level);
      sprite.height = Math.ceil(box.height * level);
      const ctx = sprite.getContext('2d')!;
      ctx.setTransform(level, 0, 0, level, -box.left * level, -box.top * level);
      paint(ctx);
      pixels += sprite.width * sprite.height;
      while (pixels > 4 * 1024 * 1024 && sprites.size) {
        const oldest = sprites.keys().next().value!;
        const removed = sprites.get(oldest)!;
        pixels -= removed.width * removed.height;
        sprites.delete(oldest);
      }
    } else {
      sprites.delete(key);
    }
    sprites.set(key, sprite);
    target.ctx.drawImage(sprite, anchor[0] + box.left, anchor[1] + box.top, sprite.width / level, sprite.height / level);
  };
}
