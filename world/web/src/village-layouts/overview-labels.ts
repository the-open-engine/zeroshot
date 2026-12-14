/** Small ground captions for the same modules the pointer and inspector target. */
import type { Building, District } from '../layout/types';
import type { Compound, Selection } from '../world-types';
import type { VillageLabelContext } from '../village-labels';
import { LABEL_CONFIG } from '../constants';
import { esc, short } from '../format';
import { toScreen } from '../iso-primitives';

function buildingSelection(townId: string, folder: District, sub: Building): Selection {
  const { ward, lot } = sub.layoutUnit ?? {};
  if (ward) return { kind: 'ward', townId, wardId: ward.id, wardPath: ward.path, wardObj: ward };
  if (lot) return { kind: 'file', townId, filePath: lot.path, lot };
  return { kind: 'folder', townId, folder, wardPath: sub.module?.path };
}

// A caption on a nearer roof would name the wrong building. Keep that
// house quiet until zoom separates them instead of moving its text sideways.
function obscured(ctx: VillageLabelContext, d: District, house: Building, text: { x: number; y: number; half: number }) {
  const scale = ctx.cam.scale;
  return d.subs.some(s => {
    if (s === house) return false;
    const [x, y] = toScreen(ctx.cam, s.x, s.y);
    const width = (s.rx + s.ry) * 32 * scale;
    return Math.abs(x - text.x) < width + text.half && text.y > y - s.peakZ * scale - 5 && text.y < y + width / 2 + 5;
  });
}

function nameBuilding(ctx: VillageLabelContext, comp: Compound, d: District, sub: Building) {
  const mod = sub.module;
  if (!mod?.label || mod.path === d.name) return;
  const [x, baseY] = toScreen(ctx.cam, sub.x, sub.y);
  const y = baseY + (sub.rx + sub.ry) * 16 * ctx.cam.scale + 8;
  const title = sub.layoutUnit?.ward?.clusterCaption ?? short(mod.label, 17);
  const margin = title.length * 3.5 + 12;
  if (x < margin || x > ctx.rightBound - margin || y < 20 || y > ctx.cam.h - 20) return;
  if (obscured(ctx, d, sub, { x, y, half: title.length * 2.8 })) return;
  const selection = buildingSelection(comp.townId, d, sub);
  ctx.add({
    id: `building-${comp.townId}-${mod.path}`, html: esc(title), cls: 'wl wl-building',
    x, y, wx: sub.x, wy: sub.y, selection,
    prio: LABEL_CONFIG.prio.detail - (sub.isMain ? 1 : 2),
    onclick: () => ctx.actions.openInspect(selection),
    ondblclick: () => ctx.actions.focusWorldArea?.(sub.x, sub.y, Math.max(sub.rx, sub.ry) * 2, 2.8),
    rec: { kind: 'building', title },
  });
}

export function collectBuildingNames(ctx: VillageLabelContext, comp: Compound) {
  for (const d of comp.districts) {
    if (d.subs.length < 2) continue;
    for (const sub of d.subs) nameBuilding(ctx, comp, d, sub);
  }
}
