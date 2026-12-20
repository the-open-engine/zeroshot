import { registerLayer } from '../catalog';
import type { Layer } from '../types';
import type { World } from '../../world-types';
import { STREET_SETBACK } from '../../ground-space';
import { profileFactories, type ProfileFactory } from './model';
import { profileBayPose } from './central';
import { profileHits, profileInteraction } from './interaction';
import { drawFactory } from './render';
import { packageHits } from './hits';
import { PLOT_RADIUS } from './zoom';
import { factoryOutput, outputHit } from './output';

const plots = new WeakMap<World, Map<string, ProfileFactory[]>>();
export function profilesFor(world: World, townId: string) {
  return plots.get(world)?.get(townId);
}

const layer: Layer<ProfileFactory> = {
  id: 'profiles', phase: 'metaTowers', lifetime: 'lasting',
  key: item => item.key, position: item => item, townId: item => item.townId,
  depth: item => item.x + item.y + (item.central ? 0.35 : 0),
  visible: (item, state) => profileBayPose(item, state).visible,
  derive: ({ towns, state, at }) => factoryOutput(state, towns.flatMap(town => profileFactories(town, state)), at),
  claim(ground, items, { world }) {
    const towns = new Map<string, ProfileFactory[]>();
    for (const item of items) {
      if (!item.central) Object.assign(item, ground.place(item, PLOT_RADIUS, .35, STREET_SETBACK));
      if (!towns.has(item.townId)) towns.set(item.townId, []);
      towns.get(item.townId)!.push(item);
    }
    plots.set(world, towns);
  },
  draw: drawFactory,
  hits(env, item) {
    const pose = profileBayPose(item, env.state);
    if (!pose.visible || pose.alpha < 0.5) return;
    profileHits(env, item);
    outputHit(env, item);
    packageHits(env, item);
  },
  ...profileInteraction,
  selections: {
    ...profileInteraction.selections,
    'layer:profile-output': { id: hit => 'output:' + hit.itemId, priority: 2 },
    'layer:profile-station': { id: hit => JSON.stringify([hit.kind, hit.itemId, hit.step]) },
  },
};
registerLayer(layer);
