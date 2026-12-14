import type { SkinCatalogItem } from './types';
import world from './skins/world';
import orbital from './skins/orbital-theme';
import blueprint from './skins/blueprint-theme';

export const builtinSkins = [
  world,
  { ...orbital, load: () => import('./skins/orbital') },
  { ...blueprint, load: () => import('./skins/blueprint') },
];

export function userSkinEntries(entries: SkinCatalogItem[]) {
  const ids = new Set<string>(builtinSkins.map(skin => skin.id));
  return entries.filter(item => {
    if (!item || typeof item.id !== 'string' || item.builtin || ids.has(item.id)) return false;
    if (!/^[a-z0-9][a-z0-9_-]*$/.test(item.id) || item.url !== `/user-skins/${item.id}.js`) return false;
    ids.add(item.id);
    return true;
  });
}
