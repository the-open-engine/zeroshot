/** Zero-dependency GIF89a animated encoder (6x6x6 RGB + 40-step grayscale palette + 2x2 Bayer dither + LZW). */
import type { FrameEncoder } from './video-export.js';

const BAYER2 = [
  [-0.375, 0.125],
  [0.375, -0.125],
];

function buildGlobalPalette(): Uint8Array {
  const pal = new Uint8Array(256 * 3);
  let p = 0;
  for (let r = 0; r < 6; r++) {
    for (let g = 0; g < 6; g++) {
      for (let b = 0; b < 6; b++) {
        pal[p++] = Math.round((r * 255) / 5);
        pal[p++] = Math.round((g * 255) / 5);
        pal[p++] = Math.round((b * 255) / 5);
      }
    }
  }
  for (let i = 0; i < 40; i++) {
    const v = Math.round(((i + 0.5) * 255) / 40);
    pal[p++] = v;
    pal[p++] = v;
    pal[p++] = v;
  }
  return pal;
}

const GLOBAL_PALETTE = buildGlobalPalette();

function nearestColor(r: number, g: number, b: number, dither: number): number {
  const spread = 42 * dither;
  const cr = Math.max(0, Math.min(255, r + spread));
  const cg = Math.max(0, Math.min(255, g + spread));
  const cb = Math.max(0, Math.min(255, b + spread));
  const sat = Math.max(cr, cg, cb) - Math.min(cr, cg, cb);
  if (sat < 14) {
    const lum = 0.299 * cr + 0.587 * cg + 0.114 * cb;
    const gi = Math.max(0, Math.min(39, Math.floor((lum * 40) / 256)));
    return 216 + gi;
  }
  const ri = Math.round((cr * 5) / 255);
  const gi = Math.round((cg * 5) / 255);
  const bi = Math.round((cb * 5) / 255);
  return ri * 36 + gi * 6 + bi;
}

export function quantizeRgba(rgba: Uint8ClampedArray, width: number, height: number): Uint8Array {
  const out = new Uint8Array(width * height);
  let p = 0;
  for (let y = 0; y < height; y++) {
    const row = BAYER2[y & 1];
    for (let x = 0; x < width; x++) {
      const i = p * 4;
      out[p++] = nearestColor(rgba[i], rgba[i + 1], rgba[i + 2], row[x & 1]);
    }
  }
  return out;
}

class BitWriter {
  private bytes: number[] = [];
  private acc = 0;
  private bits = 0;

  write(code: number, width: number) {
    this.acc |= code << this.bits;
    this.bits += width;
    while (this.bits >= 8) {
      this.bytes.push(this.acc & 0xff);
      this.acc >>= 8;
      this.bits -= 8;
    }
  }

  finish(): Uint8Array {
    if (this.bits > 0) this.bytes.push(this.acc & 0xff);
    return Uint8Array.from(this.bytes);
  }
}

export function lzwEncode(indices: Uint8Array): Uint8Array {
  const clear = 256;
  const eoi = 257;
  const writer = new BitWriter();
  let table = new Map<number, number>();
  let nextCode = 258;
  let codeSize = 9;
  writer.write(clear, codeSize);
  if (!indices.length) {
    writer.write(eoi, codeSize);
    return writer.finish();
  }
  let prefix = indices[0];
  for (let i = 1; i < indices.length; i++) {
    const k = indices[i];
    const key = (prefix << 8) | k;
    const hit = table.get(key);
    if (hit !== undefined) {
      prefix = hit;
      continue;
    }
    writer.write(prefix, codeSize);
    if (nextCode < 4096) {
      table.set(key, nextCode++);
      if (nextCode > 1 << codeSize && codeSize < 12) codeSize++;
    } else {
      writer.write(clear, codeSize);
      table = new Map<number, number>();
      nextCode = 258;
      codeSize = 9;
    }
    prefix = k;
  }
  writer.write(prefix, codeSize);
  writer.write(eoi, codeSize);
  return writer.finish();
}

function writeSubBlocks(chunks: Uint8Array[], data: Uint8Array) {
  for (let offset = 0; offset < data.length; offset += 255) {
    const slice = data.subarray(offset, Math.min(data.length, offset + 255));
    const block = new Uint8Array(slice.length + 1);
    block[0] = slice.length;
    block.set(slice, 1);
    chunks.push(block);
  }
  chunks.push(Uint8Array.of(0));
}

function gifHeader(width: number, height: number): Uint8Array {
  const header = new Uint8Array(13 + 768 + 19);
  header.set([0x47, 0x49, 0x46, 0x38, 0x39, 0x61], 0); // GIF89a
  header[6] = width & 0xff;
  header[7] = (width >> 8) & 0xff;
  header[8] = height & 0xff;
  header[9] = (height >> 8) & 0xff;
  header[10] = 0xf7; // Global Color Table, 8-bit color, 256 entries
  header[11] = 0;
  header[12] = 0;
  header.set(GLOBAL_PALETTE, 13);
  // NETSCAPE2.0 infinite loop application extension
  header.set(
    [0x21, 0xff, 0x0b, 0x4e, 0x45, 0x54, 0x53, 0x43, 0x41, 0x50, 0x45, 0x32, 0x2e, 0x30, 0x03, 0x01, 0x00, 0x00, 0x00],
    13 + 768,
  );
  return header;
}

function frameDescriptor(width: number, height: number, delayCs: number): Uint8Array {
  return Uint8Array.of(
    0x21, 0xf9, 0x04, 0x04, delayCs & 0xff, (delayCs >> 8) & 0xff, 0x00, 0x00, // GCE
    0x2c, 0x00, 0x00, 0x00, 0x00, width & 0xff, (width >> 8) & 0xff, height & 0xff, (height >> 8) & 0xff, 0x00,
    0x08, // LZW minimum code size
  );
}

/** FrameEncoder implementation writing a looping GIF89a Blob from a 2D canvas. */
export function createGifEncoder(canvas: HTMLCanvasElement, fps: number): FrameEncoder {
  const width = canvas.width;
  const height = canvas.height;
  const ctx = canvas.getContext('2d', { willReadFrequently: true });
  if (!ctx) throw new Error('Could not acquire 2D context for GIF encoding.');
  const delayCs = Math.max(2, Math.round(100 / Math.max(1, fps)));
  const chunks: Uint8Array[] = [gifHeader(width, height)];
  return {
    ext: 'gif' as FrameEncoder['ext'],
    async add() {
      const img = ctx.getImageData(0, 0, width, height);
      const indexed = quantizeRgba(img.data, width, height);
      chunks.push(frameDescriptor(width, height, delayCs));
      writeSubBlocks(chunks, lzwEncode(indexed));
    },
    async finish() {
      chunks.push(Uint8Array.of(0x3b));
      return new Blob(chunks as BlobPart[], { type: 'image/gif' });
    },
    async cancel() { chunks.length = 0; },
  };
}
