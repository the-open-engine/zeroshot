/** Frame-exact video encoding (WebCodecs through Mediabunny), loaded only when a timelapse is exported. */
import { BufferTarget, CanvasSource, Mp4OutputFormat, Output, WebMOutputFormat, getFirstEncodableVideoCodec, type VideoCodec } from 'mediabunny';

export interface FrameEncoder {
  ext: 'mp4' | 'webm' | 'gif' | 'png' | 'frames';
  /** Encode the canvas as frame `index`; resolves once the encoder can take another frame. */
  add(index: number): Promise<void>;
  finish(): Promise<Blob>;
  cancel(): Promise<void>;
}

const CONTAINERS: { ext: 'mp4' | 'webm'; mime: string; codecs: VideoCodec[] }[] = [
  { ext: 'mp4', mime: 'video/mp4', codecs: ['avc'] },
  { ext: 'webm', mime: 'video/webm', codecs: ['vp9', 'vp8'] },
];

/** Null when this browser cannot encode any supported codec at the canvas size. */
export async function openFrameEncoder(
  canvas: HTMLCanvasElement,
  opts: { fps: number; bitrate: number; format?: 'mp4' | 'webm' },
): Promise<FrameEncoder | null> {
  const candidates = opts.format ? CONTAINERS.filter(c => c.ext === opts.format) : CONTAINERS;
  for (const container of candidates) {
    const codec = await getFirstEncodableVideoCodec(container.codecs, { width: canvas.width, height: canvas.height, bitrate: opts.bitrate });
    if (!codec) continue;
    const target = new BufferTarget();
    const format = container.ext === 'mp4' ? new Mp4OutputFormat({ fastStart: 'in-memory' }) : new WebMOutputFormat();
    const output = new Output({ format, target });
    const source = new CanvasSource(canvas, { codec, bitrate: opts.bitrate, keyFrameInterval: 2 });
    output.addVideoTrack(source, { frameRate: opts.fps });
    await output.start();
    return {
      ext: container.ext,
      add: index => source.add(index / opts.fps, 1 / opts.fps),
      async finish() {
        await output.finalize();
        if (!target.buffer) throw new Error('The encoder produced no video.');
        return new Blob([target.buffer], { type: container.mime });
      },
      cancel: () => output.cancel(),
    };
  }
  return null;
}
