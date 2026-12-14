/** Optional theme hooks, inherited by custom skins through the base fallback. */
import { drawBuildEffect, drawDeliveryEffect, type FeedbackStyle } from '../render-feedback';
import type { SkinHooks } from '../skin-types';
export function feedbackHooks(style: FeedbackStyle): Pick<SkinHooks, 'drawBuildEffect' | 'drawDeliveryEffect'> {
  return {
    drawBuildEffect: (g, effect) => drawBuildEffect(g._env, effect, style),
    drawDeliveryEffect: (g, event) => drawDeliveryEffect(g._env, event, style),
  };
}
