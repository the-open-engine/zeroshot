/** Bundled built-in skin painters for every registered map layer. */
import type { SkinGeometry } from '../skin-geometry';
import { drawBlueprintClash, drawStarcraftClash } from './collisions/render';
import { drawBlueprintEditFloater, drawOrbitalEditFloater } from './edit-floaters/skins';
import { drawBlueprintMarker, drawOrbitalMarker } from './markers/skins';
import { pipelineSkin } from './pipeline/skin-hooks';
import { BLUEPRINT_PIPELINE_HOOKS, STARCRAFT_PIPELINE_HOOKS } from './pipeline/skins';
import { drawBlueprintFactory } from './profiles/skins-blueprint';
import { drawOrbitalFactory } from './profiles/skins-orbital';
import { drawBlueprintRelease, drawOrbitalRelease } from './releases/skins';
import type { LayerDrawHooks } from './types';

export { BLUEPRINT_PIPELINE_HOOKS, STARCRAFT_PIPELINE_HOOKS };

export const ORBITAL_LAYER_HOOKS: LayerDrawHooks<SkinGeometry> = Object.freeze({
  collisions: drawStarcraftClash,
  'edit-floaters': drawOrbitalEditFloater,
  markers: drawOrbitalMarker,
  pipeline: pipelineSkin(STARCRAFT_PIPELINE_HOOKS),
  profiles: drawOrbitalFactory,
  releases: drawOrbitalRelease,
});

export const BLUEPRINT_LAYER_HOOKS: LayerDrawHooks<SkinGeometry> = Object.freeze({
  collisions: drawBlueprintClash,
  'edit-floaters': drawBlueprintEditFloater,
  markers: drawBlueprintMarker,
  pipeline: pipelineSkin(BLUEPRINT_PIPELINE_HOOKS),
  profiles: drawBlueprintFactory,
  releases: drawBlueprintRelease,
});
