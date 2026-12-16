import type { ReplayClock } from './replay-types.js';
import type { RenderVersion } from './render-types.js';

type FrameClock = Extract<ReplayClock, { kind: 'frames' }>;
type Cue = { frame: number; label: string };
const READ_SECONDS = 0.75;
const cache = new WeakMap<readonly number[], { source: readonly RenderVersion[]; cues: Cue[] }>();

/** Sample the tag stream on the actual output clock. Multiple tags can pass within a frame. */
function plan(versions: readonly RenderVersion[], clock: FrameClock) {
  const { frameMs, fps } = clock;
  const saved = cache.get(frameMs);
  if (saved?.source === versions) return saved.cues;
  const cues: Cue[] = [];
  let simultaneous = false;
  let i = 0;
  for (let frame = 0; frame < frameMs.length && i < versions.length; frame++) {
    const start = i;
    while (i < versions.length && versions[i].at <= frameMs[frame]) i++;
    // At the opening frame earlier tags only establish the initial state of a trim.
    if (frame > 0 && i - start > 1) simultaneous = true;
    if (i > start) cues.push({ frame, label: versions[i - 1].label });
  }

  // If updates would flicker, show only the final version during the closing hold.
  const minFrames = Math.ceil(READ_SECONDS * fps);
  if (simultaneous || cues.some((cue, index) => (cues[index + 1]?.frame ?? frameMs.length) - cue.frame < minFrames)) {
    const last = cues.at(-1)!;
    const hold = frameMs.indexOf(frameMs[frameMs.length - 1]);
    cues.length = 0;
    if (frameMs.length - hold >= minFrames) cues.push({ frame: hold, label: last.label });
  }
  cache.set(frameMs, { source: versions, cues });
  return cues;
}

export function versionCaption(versions?: readonly RenderVersion[], clock?: ReplayClock | null) {
  if (!versions?.length || clock?.kind !== 'frames') return;
  const cue = plan(versions, clock).findLast(c => c.frame <= clock.frame);
  if (!cue) return;
  const age = (clock.frame - cue.frame) / clock.fps;
  const glow = Math.min(1, 1.9 * Math.max(0, 1 - age / READ_SECONDS) ** 2);
  return { label: cue.label, color: `rgb(255, ${Math.round(255 - 36 * glow)}, ${Math.round(255 - 135 * glow)})` };
}
