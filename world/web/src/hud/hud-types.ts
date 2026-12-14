/** HUD reactive state slice types. */
import type { ResolvedSkin } from '../skin-types';
import type { SkinCatalogItem } from '../types';

export interface SkinsHudState {
  catalog: SkinCatalogItem[];
  loaded: Map<string, ResolvedSkin>;
  activeId: string;
}
