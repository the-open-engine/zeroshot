import type { RenderEnv } from './world-types.js';
import { P } from './iso-primitives.js';
import { drawTree } from './render-figures.js';
import { scenerySprites } from './scenery-sprites';

const treeSprites = scenerySprites({ left: -65, top: -45, width: 85, height: 65 });

export function drawTreeSprite(env: Pick<RenderEnv, 'ctx' | 'cam'>, tree: { x: number; y: number; variant: number }) {
  if (typeof document === 'undefined') { drawTree(env.ctx, tree.x, tree.y, tree.variant); return; }
  // drawTree centres on (x + 0.5, y + 0.5), so (-0.5, -0.5) puts the base at the sprite origin.
  treeSprites(env, P(tree.x + 0.5, tree.y + 0.5), tree.variant ? 'broadleaf' : 'pine', ctx => drawTree(ctx, -0.5, -0.5, tree.variant));
}
