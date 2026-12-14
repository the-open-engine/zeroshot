/**
 * Softens what changes all at once between two frames of an exported video: a town laid out again around a new site, a
 * site or a name that appears, trees that change detail in the middle of a zoom. The picture from before the change
 * fades out over the new one, moved with the camera, so nothing pops. A cut between towns stays a cut.
 */
import type { CameraPose } from './camera.js';

/** A change fades in over this long. */
export const DISSOLVE_S = 0.25;
/** Frames are compared this small, in square cells of `CELL` pixels. */
const THUMB = { w: 320, h: 180 };
const CELL = 10;
/** A cell whose colour moves this far (0 to 255) between two frames has changed at once instead of moving. */
const JUMP = 4;
/** A camera that zooms this much (log of the scale) or moves this share of the picture in one frame has cut. */
const CUT_ZOOM = 0.03;
const CUT_SHIFT = 0.05;

interface Picture { canvas: HTMLCanvasElement; pose: CameraPose }
type Make = () => HTMLCanvasElement;

/** Whether the camera cut between two consecutive frames of a `w` wide picture. */
export function isCut(a: CameraPose, b: CameraPose, w: number, h: number) {
  if (Math.abs(Math.log(b.scale / a.scale)) > CUT_ZOOM) return true;
  const shift = Math.hypot((w / 2 - b.x) / b.scale - (w / 2 - a.x) / a.scale, (h / 2 - b.y) / b.scale - (h / 2 - a.y) / a.scale) * b.scale;
  return shift > CUT_SHIFT * w;
}

/** The transform that puts a picture taken at pose `from` where the same map is at pose `to`, in device pixels `d` per layout pixel. */
export function warp(from: CameraPose, to: CameraPose, d: number) {
  const k = to.scale / from.scale;
  return { k, x: d * (to.x - from.x * k), y: d * (to.y - from.y * k) };
}

/** Which cells of two same-sized RGBA pictures changed at once, one byte per cell row by row, counting only cells inside `covered`. */
export function changedCells(a: Uint8ClampedArray, b: Uint8ClampedArray, size: { w: number; h: number }, covered: { x1: number; y1: number; x2: number; y2: number }) {
  const cols = Math.floor(size.w / CELL);
  const cells = new Uint8Array(cols * Math.floor(size.h / CELL));
  cells.forEach((_, k) => {
    const cx = (k % cols) * CELL, cy = Math.floor(k / cols) * CELL;
    if (cx < covered.x1 || cy < covered.y1 || cx + CELL > covered.x2 || cy + CELL > covered.y2) return;
    let sum = 0;
    for (let y = cy; y < cy + CELL; y++) {
      for (let x = cx; x < cx + CELL; x++) {
        const i = (y * size.w + x) * 4;
        sum += Math.abs(a[i] - b[i]) + Math.abs(a[i + 1] - b[i + 1]) + Math.abs(a[i + 2] - b[i + 2]);
      }
    }
    cells[k] = sum / (CELL * CELL * 3) > JUMP ? 1 : 0;
  });
  return cells;
}

/**
 * The cells where a change popped: ones that changed with nothing changing at or next to them the frame before.
 * Something that walks or grows changes the cells along its way frame after frame, and fading each step would leave a
 * trail of ghosts.
 */
export function poppedCells(now: Uint8Array, before: Uint8Array | null, cols: number) {
  return now.map((on, k) => {
    if (!on) return 0;
    if (!before) return 1;
    const x = k % cols;
    for (let dy = -1; dy <= 1; dy++) {
      for (let dx = -1; dx <= 1; dx++) {
        if (x + dx >= 0 && x + dx < cols && before[k + dy * cols + dx]) return 0;
      }
    }
    return 1;
  });
}

/** Cell `k` and the cells around it, without wrapping from one row to the next. */
function around(k: number, cols: number, n: number) {
  const x = k % cols;
  const out: number[] = [];
  for (let dy = -1; dy <= 1; dy++) {
    for (let dx = -1; dx <= 1; dx++) {
      const j = k + dy * cols + dx;
      if (x + dx >= 0 && x + dx < cols && j >= 0 && j < n) out.push(j);
    }
  }
  return out;
}

/** `cells` grown by one cell on every side. */
export function grow(cells: Uint8Array, cols: number) {
  const out = new Uint8Array(cells.length);
  cells.forEach((on, k) => { if (on) for (const j of around(k, cols, out.length)) out[j] = 1; });
  return out;
}

/** How much of the picture before still shows `age` frames into a fade `frames` long: from almost all of it to none. */
export function fadeLeft(age: number, frames: number) {
  return age >= 0 && age < frames ? 1 - (age + 1) / (frames + 1) : 0;
}

type Move = { k: number; x: number; y: number };
type Size = { w: number; h: number };

/** Marks in `into` the cells of `cells` once the picture they are on is moved by `r`, nearest cell, so what fades moves with the map. */
export function carry(cells: Uint8Array, cols: number, r: Move, cell: Size, into: Uint8Array) {
  const rows = into.length / cols;
  into.forEach((_, k) => {
    const fx = Math.floor((((k % cols) + 0.5) * cell.w - r.x) / r.k / cell.w);
    const fy = Math.floor(((Math.floor(k / cols) + 0.5) * cell.h - r.y) / r.k / cell.h);
    if (fx >= 0 && fx < cols && fy >= 0 && fy < rows && cells[fy * cols + fx]) into[k] = 1;
  });
  return into;
}

/** The bounding boxes, in cells, of each patch of touching cells. */
export function patches(cells: Uint8Array, cols: number) {
  const seen = new Uint8Array(cells.length);
  const out: { x1: number; y1: number; x2: number; y2: number }[] = [];
  cells.forEach((on, k) => {
    if (!on || seen[k]) return;
    const box = { x1: cols, y1: Infinity, x2: 0, y2: 0 };
    const todo = [k];
    seen[k] = 1;
    while (todo.length) {
      const j = todo.pop()!;
      const [x, y] = [j % cols, Math.floor(j / cols)];
      Object.assign(box, { x1: Math.min(box.x1, x), y1: Math.min(box.y1, y), x2: Math.max(box.x2, x + 1), y2: Math.max(box.y2, y + 1) });
      for (const i of around(j, cols, cells.length)) if (cells[i] && !seen[i]) { seen[i] = 1; todo.push(i); }
    }
    out.push(box);
  });
  return out;
}

/** One change fading out: over which cells of the picture at `pose`, since which frame. */
export interface Fade { start: number; pose: CameraPose; cells: Uint8Array }

/**
 * The fade to start at frame `at` for the cells that popped: them and their neighbours, except cells another fade still
 * covers. Each cell fades once, from the picture before it changed, for one fade's length however often things change
 * around it, so no part of a frame is ever more than that behind.
 */
export function startFade(fades: Fade[], pop: Uint8Array, at: { frame: number; pose: CameraPose }, grid: { cols: number; d: number; cell: Size }): Fade | null {
  const busy = new Uint8Array(pop.length);
  for (const fade of fades) carry(fade.cells, grid.cols, warp(fade.pose, at.pose, grid.d), grid.cell, busy);
  const cells = grow(pop, grid.cols).map((on, k) => (on && !busy[k] ? 1 : 0));
  return cells.some(Boolean) ? { start: at.frame, pose: { ...at.pose }, cells } : null;
}

function copy(into: HTMLCanvasElement, from: HTMLCanvasElement) {
  if (into.width !== from.width || into.height !== from.height) { into.width = from.width; into.height = from.height; }
  const c = into.getContext('2d')!;
  c.setTransform(1, 0, 0, 1, 0, 0);
  c.clearRect(0, 0, into.width, into.height);
  c.drawImage(from, 0, 0);
}

export interface Dissolve {
  /** With the world drawn and nothing over it yet: lays what is still fading over it. `view` is the layout size. */
  blend(ctx: CanvasRenderingContext2D, pose: CameraPose, view: { w: number; h: number }): void;
  /** Once frame `frame`'s world is final: true when it changed at once, so it must be composited again to start its fade. */
  settle(frame: number): boolean;
  /** After the frame is encoded: it becomes the one the next is compared with. */
  next(): void;
}

/** A piece of the picture before a change, kept while the change fades in. */
interface Piece extends Picture { x: number; y: number }
type Showing = Fade & { pieces: Piece[] };

const COLS = THUMB.w / CELL;
const cellOf = (c: HTMLCanvasElement): Size => ({ w: (CELL * c.width) / THUMB.w, h: (CELL * c.height) / THUMB.h });

/** Lays each fade's pieces of the picture before over its cells, both moved with the map, as much as `left` of it shows. */
function lay(ctx: CanvasRenderingContext2D, fades: Showing[], pose: CameraPose, d: number, left: (fade: Fade) => number) {
  const cell = cellOf(ctx.canvas);
  for (const fade of fades) {
    const alpha = left(fade);
    if (!alpha) continue;
    const r = warp(fade.pose, pose, d);
    ctx.save();
    ctx.setTransform(r.k, 0, 0, r.k, r.x, r.y);
    ctx.beginPath();
    fade.cells.forEach((on, k) => { if (on) ctx.rect((k % COLS) * cell.w, Math.floor(k / COLS) * cell.h, cell.w, cell.h); });
    ctx.clip();
    ctx.globalAlpha = alpha;
    for (const piece of fade.pieces) {
      const t = warp(piece.pose, pose, d);
      ctx.setTransform(t.k, 0, 0, t.k, t.x, t.y);
      ctx.drawImage(piece.canvas, piece.x, piece.y);
    }
    ctx.restore();
  }
}

/** The picture `before`, cut out with a margin around each patch of `cells` of the picture `now`. */
function cutOut(make: Make, before: Picture, now: Picture, cells: Uint8Array, d: number): Piece[] {
  const cell = cellOf(now.canvas);
  const t = warp(before.pose, now.pose, d);
  return patches(cells, COLS).map(b => {
    const x = Math.floor((b.x1 * cell.w - t.x) / t.k) - 2, y = Math.floor((b.y1 * cell.h - t.y) / t.k) - 2;
    const canvas = make();
    canvas.width = Math.ceil(((b.x2 - b.x1) * cell.w) / t.k) + 4;
    canvas.height = Math.ceil(((b.y2 - b.y1) * cell.h) / t.k) + 4;
    canvas.getContext('2d')!.drawImage(before.canvas, -x, -y);
    return { canvas, pose: { ...before.pose }, x, y };
  });
}

export function createDissolve(make: Make, fps: number): Dissolve {
  const frames = Math.max(1, Math.round(DISSOLVE_S * fps));
  const thumbs = [make(), make()].map(c => { c.width = THUMB.w; c.height = THUMB.h; return c.getContext('2d', { willReadFrequently: true })!; });
  let raw: Picture = { canvas: make(), pose: { x: 0, y: 0, scale: 1 } };
  let lastRaw: Picture | null = null;
  let view = { w: 1, h: 1 };
  let frame = 0;
  let fades: Showing[] = [];
  const cols = COLS;
  const left = (fade: Fade) => fadeLeft(frame - fade.start, frames);

  // The cells that changed between the last two frames, so a change that goes on is told apart from one that pops.
  let moving: Uint8Array | null = null;

  function changed(before: Picture) {
    const [now, then] = thumbs;
    const q = THUMB.w / raw.canvas.width;
    for (const c of thumbs) { c.setTransform(1, 0, 0, 1, 0, 0); c.clearRect(0, 0, THUMB.w, THUMB.h); }
    now.drawImage(raw.canvas, 0, 0, THUMB.w, THUMB.h);
    const t = warp(before.pose, raw.pose, raw.canvas.width / view.w);
    then.setTransform(t.k * q, 0, 0, t.k * q, t.x * q, t.y * q);
    then.drawImage(before.canvas, 0, 0);
    const covered = { x1: t.x * q, y1: t.y * q, x2: (t.x + t.k * before.canvas.width) * q, y2: (t.y + t.k * before.canvas.height) * q };
    const cells = changedCells(now.getImageData(0, 0, THUMB.w, THUMB.h).data, then.getImageData(0, 0, THUMB.w, THUMB.h).data, THUMB, covered);
    const pop = poppedCells(cells, moving, cols);
    moving = cells;
    return pop;
  }

  return {
    blend(ctx, pose, layout) {
      view = layout;
      copy(raw.canvas, ctx.canvas);
      raw.pose = { ...pose };
      lay(ctx, fades, pose, ctx.canvas.width / view.w, left);
    },
    settle(at) {
      frame = at;
      fades = fades.filter(f => left(f) > 0);
      if (!lastRaw || isCut(lastRaw.pose, raw.pose, view.w, view.h)) { fades = []; moving = null; return false; }
      const pop = changed(lastRaw);
      if (!pop.some(Boolean)) return false;
      const d = raw.canvas.width / view.w;
      const fade = startFade(fades, pop, { frame: at, pose: raw.pose }, { cols, d, cell: cellOf(raw.canvas) });
      if (!fade) return false;
      fades.push({ ...fade, pieces: cutOut(make, lastRaw, raw, fade.cells, d) });
      return true;
    },
    next() {
      [lastRaw, raw] = [raw, lastRaw ?? { canvas: make(), pose: raw.pose }];
      frame += 1;
    },
  };
}
