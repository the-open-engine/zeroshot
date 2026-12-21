import { isAllLabels } from '../village-labels';
import type { Camera } from '../camera';
import type { PillHoverPoint } from '../label-dom';
import type { Position } from '../layout/types';
import type { TownId } from '../repository-bindings';
import type { Navigation } from '../ui-types';
import type { AppState, LabelCaption, Selection } from '../world-types';

export type LabelActions = Pick<Navigation, 'focusOn' | 'openInspect'> & {
  focusWorldArea?(wx: number, wy: number, worldRadius: number, minScale?: number): void;
  setHovered?(hit: Selection | null, pt?: PillHoverPoint): void;
  leavePill?(ev: MouseEvent): void;
  clearHover?(): void;
  reconcileHover?(): void;
};
export interface LabelSpec extends Position { fixed?: boolean; allowIconOverlap?: boolean; wx?: number; wy?: number; selection?: Selection; id: string; html: string; prio: number; cls: string; onclick(): void; ondblclick?(): void; rec?: LabelCaption | null }
export interface LabelContext { state: AppState; cam: Camera; rightBound: number; spotlightTownId: TownId; actions: LabelActions; add(spec: LabelSpec): void }

export function isPinnedMatch(state: AppState, pred: (hit: Selection) => boolean) { return Boolean(state.inspect && pred(state.inspect)); }

export function activityLabelVisible(state: AppState, tier: number, pinned: boolean) {
  return pinned || (tier >= 1 && isAllLabels(state));
}
