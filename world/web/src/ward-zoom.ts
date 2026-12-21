/** Where the map goes when an inner level's name is double-clicked; a video's dive goes to the same picture. */
import { wardZoomMinScale } from './village-model.js';
import type { QuarterNode } from './village-types.js';

/** The area a ward's name zooms to: tight on the ward and close enough to open it. */
export function wardZoomArea(node: Pick<QuarterNode, 'worldR' | 'depth' | 'interior'>) {
  const reach = node.interior?.style === 'building' ? 0.85 : 0.95;
  return { radius: Math.max(0.012, node.worldR * reach), minScale: wardZoomMinScale(node) };
}
