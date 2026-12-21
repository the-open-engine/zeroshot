import { factoryLabel } from './factory-types.js';
import { townIdOf, type TownId, factoryById } from './repository-bindings.js';
import type { WorldApp } from './app-types';
import { layers } from './layers/registry';
import type { SearchEntry } from './palette-search';
import type { Selection } from './world-types';

export function jumpPaletteTarget(app: WorldApp, hit: Selection & { townId: TownId }) {
  app.viewport.jumpToSettlement(hit.townId, app.prefs);
  app.hud.actions.openInspect(hit);
  if (hit.kind === 'folder') {
    app.viewport.focusBounds(() => {
      const district = app.state.world?.compounds.find(c => c.townId === hit.townId)?.districts.find(d => d.name === hit.folder.name);
      if (!district) return;
      const r = district.radius;
      return { x1: district.x - r, x2: district.x + r, y1: district.y - r, y2: district.y + r, topZ: 60 };
    });
  }
  app.state.cam.preserveOnRefresh = true;
  app.dom.canvas.focus({ preventScroll: true });
}

function settlementRows(app: WorldApp, townId: TownId): SearchEntry[] {
  const f = factoryById(app.state.factories, townId);
  return [{ id: `repo:${f.factory}`, section: 'Settlements', label: factoryLabel(f),
    detail: `${f.settlement?.totalCommits ?? 0} commits`, keywords: `${f.repoRoot || ''} ${f.branch || ''}`,
    run: () => jumpPaletteTarget(app, { kind: 'factory', townId }) }];
}

function folderRows(app: WorldApp, townId: TownId): SearchEntry[] {
  const f = factoryById(app.state.factories, townId);
  return (f.folders || []).map(folder => ({
    id: `folder:${f.factory}:${folder.name}`, section: 'Districts / Folders', label: folder.name,
    detail: factoryLabel(f), keywords: `${f.repoRoot || ''} ${folder.stack || ''}`,
    run: () => jumpPaletteTarget(app, { kind: 'folder', townId, folder }),
  }));
}

export function paletteTargets(app: WorldApp): SearchEntry[] {
  const rows = [
    ...layers().flatMap(layer => layer.targets?.(app) ?? []),
    ...app.state.factories.flatMap(f => { const townId = townIdOf(f); return [...settlementRows(app, townId), ...folderRows(app, townId)]; }),
  ];
  return rows;
}
