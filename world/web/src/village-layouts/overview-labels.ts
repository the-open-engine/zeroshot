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

// A caption on a nearer roof would name the wrong building. Only check buildings
// strictly in front of `house` in isometric depth so background buildings never mute captions.
function obscured(ctx: VillageLabelContext, d: District, house: Building, text: { x: number; y: number }) {
  const scale = ctx.cam.scale;
  const houseDepth = house.x + house.y;
  return d.subs.some(s => {
    if (s === house || s.x + s.y <= houseDepth + 0.05) return false;
    const [x, y] = toScreen(ctx.cam, s.x, s.y);
    const width = (s.rx + s.ry) * 32 * scale;
    return Math.abs(x - text.x) < width * 0.65 && text.y > y - s.peakZ * scale - 2 && text.y < y + width * 0.35;
  });
}

/**
 * Strip redundant separator-delimited prefixes shared by sibling buildings in a district
 * (e.g. `openengine-cluster-client` / `openengine-cluster-server` -> `client` / `server`,
 * or `native_v2_admission` / `native_v2_delivery` -> `admission` / `delivery`) while
 * guaranteeing every shortened caption stays unique and readable.
 */
export function shortenSiblingLabels(labels: readonly string[]): Map<string, string> {
  const unique = [...new Set(labels.filter(Boolean))];
  const prefixCounts = new Map<string, number>();
  for (const label of unique) {
    for (let i = 4; i <= label.length - 3; i++) {
      const ch = label[i - 1];
      if (ch === '-' || ch === '_') {
        const prefix = label.slice(0, i);
        prefixCounts.set(prefix, (prefixCounts.get(prefix) ?? 0) + 1);
      }
    }
  }
  const proposed = new Map<string, string>();
  for (const label of unique) {
    let bestPrefix = '';
    for (let i = label.length - 3; i >= 4; i--) {
      const ch = label[i - 1];
      if (ch !== '-' && ch !== '_') continue;
      const prefix = label.slice(0, i);
      if ((prefixCounts.get(prefix) ?? 0) >= 2) {
        bestPrefix = prefix;
        break;
      }
    }
    proposed.set(label, bestPrefix ? label.slice(bestPrefix.length) : label);
  }
  // Re-check until fixed point so reverting a colliding proposal can never collide with
  // another shortened caption that happened to match the reverted original name.
  const out = new Map(proposed);
  for (;;) {
    const counts = new Map<string, number>();
    for (const caption of out.values()) counts.set(caption, (counts.get(caption) ?? 0) + 1);
    let changed = false;
    for (const [orig, caption] of out) {
      if (caption !== orig && (counts.get(caption) ?? 0) > 1) {
        out.set(orig, orig);
        changed = true;
      }
    }
    if (!changed) break;
  }
  return out;
}

function nameBuilding(
  ctx: VillageLabelContext,
  comp: Compound,
  d: District,
  sub: Building,
  captions: ReadonlyMap<string, string>,
) {
  const mod = sub.module;
  if (!mod?.label || mod.path === d.name) return;
  const [x, baseY] = toScreen(ctx.cam, sub.x, sub.y);
  const y = baseY + (sub.rx + sub.ry) * 16 * ctx.cam.scale + 7;
  const rawTitle = sub.layoutUnit?.ward?.clusterCaption ?? (captions.get(mod.label) ?? mod.label);
  const title = sub.layoutUnit?.ward?.clusterCaption ?? short(rawTitle, 14);
  const margin = title.length * 3.2 + 10;
  if (x < margin || x > ctx.rightBound - margin || y < 20 || y > ctx.cam.h - 20) return;
  if (obscured(ctx, d, sub, { x, y })) return;
  const selection = buildingSelection(comp.townId, d, sub);
  const locBoost = Math.min(1.5, Math.log10(Math.max(10, mod.loc || 10)) * 0.25);
  ctx.add({
    id: `building-${comp.townId}-${mod.path}`, html: esc(title), cls: 'wl wl-building',
    x, y, wx: sub.x, wy: sub.y, selection,
    prio: LABEL_CONFIG.prio.detail - (sub.isMain ? 0.5 : 2) + locBoost,
    onclick: () => ctx.actions.openInspect(selection),
    ondblclick: () => ctx.actions.focusWorldArea?.(sub.x, sub.y, Math.max(sub.rx, sub.ry) * 2, 2.8),
    rec: { kind: 'building', title },
  });
}

export function collectBuildingNames(ctx: VillageLabelContext, comp: Compound) {
  for (const d of comp.districts) {
    if (d.subs.length < 2) continue;
    const captions = shortenSiblingLabels(d.subs.map(s => s.module?.label ?? ''));
    const ordered = [...d.subs].sort((a, b) => (b.module?.loc ?? 0) - (a.module?.loc ?? 0));
    for (const sub of ordered) nameBuilding(ctx, comp, d, sub, captions);
  }
}
