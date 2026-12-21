/** One reusable off-screen canvas per visible canvas and purpose, kept at the visible canvas's size. */
export type ScratchCanvases = WeakMap<HTMLCanvasElement, CanvasRenderingContext2D>;

export function scratchCanvas(cache: ScratchCanvases, canvas: HTMLCanvasElement) {
  let ctx = cache.get(canvas);
  if (!ctx) {
    ctx = canvas.ownerDocument.createElement('canvas').getContext('2d')!;
    cache.set(canvas, ctx);
  }
  if (ctx.canvas.width !== canvas.width) ctx.canvas.width = canvas.width;
  if (ctx.canvas.height !== canvas.height) ctx.canvas.height = canvas.height;
  return ctx;
}
