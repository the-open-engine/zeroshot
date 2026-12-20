/** Station and run-unit hit targets on the open compound. Exact prisms, so a crowded courtyard never lets one target swallow its neighbours. */
import { toScreen } from '../../iso-primitives';
import { workTitle } from '../../run-details';
import type { RenderEnv, Selection } from '../../world-types';
import { profileBayPose } from './central';
import type { ProfileFactory } from './model';
import { stationTitle } from './runs/story';
import { unitSize, type RunUnit } from './units';
import { GANTRY_Z, YARD_Z } from './zoom';

// `layerId` lets the tooltip phrase the run from its courtyard unit (see `profileTooltip`).
function unitHit(unit: RunUnit): Selection {
  return { kind: 'expedition', exp: unit.run, layerId: 'profiles', label: workTitle(unit.run) };
}

/** Exact prisms, so a crowded courtyard or a small zoom never lets one target swallow its neighbours. */
export function packageHits(env: RenderEnv, item: ProfileFactory) {
  const pose = profileBayPose(item, env.state);
  if (!pose.visible) return;
  const s = pose.scale;
  // Hit testing pads each prism, so keep the core narrow: parallel reviewers stand close together.
  const reach = .08 * item.size * s;
  for (const node of item.stations) {
    const x = pose.x + node.x * s, y = pose.y + node.y * s;
    const worldRect = { x0: x - reach, x1: x + reach, y0: y - reach, y1: y + reach, z: GANTRY_Z * s, topZ: (GANTRY_Z + 16 * item.size) * s };
    const [sx, sy] = toScreen(env.cam, x, y, (GANTRY_Z + 10 * item.size) * s);
    const spot = { x: sx, y: sy, r: 0, worldRect, step: node.name, layerId: 'profiles' };
    if (node.runs.length === 1) {
      const exp = node.runs[0];
      env.hits.addPoint({ ...spot, kind: 'expedition', exp, label: workTitle(exp) });
    } else {
      env.hits.addPoint({ ...spot, kind: 'layer:profile-station', itemId: item.key, townId: item.townId, label: stationTitle(node) });
    }
  }
  const half = item.courtyard.pitch * .3 * s, topZ = (YARD_Z + 11 * unitSize(item)) * s;
  for (const unit of item.units) {
    const x = pose.x + unit.x * s, y = pose.y + unit.y * s;
    const [sx, sy] = toScreen(env.cam, x, y, (YARD_Z * s + topZ) / 2);
    env.hits.addPoint({ ...unitHit(unit), x: sx, y: sy, r: 0,
      worldRect: { x0: x - half, x1: x + half, y0: y - half, y1: y + half, z: YARD_Z * s, topZ } });
  }
}
