import { grouping, baseName } from './village-grouping.js';
/** Strict one-tier in-world sub-module & active-file beacon labels. */
import { type TownId } from './repository-bindings.js';
import type { FolderStat } from './activity-types.js';
import type { Camera } from './camera.js';
import type { Navigation } from './ui-types.js';
import type { District, Position } from './layout/types.js';
import type { AppState, Compound, LabelCaption, Selection } from './world-types.js';
import type { Ward } from './village-types.js';
import { districtZoomMinScale, districtZoomRadius, isRealMultiBuildingDistrict, type QuarterNode, type QuarterOverflow } from './village-model.js';
import { collectBuildingNames } from './village-layouts/overview-labels';
import { wardZoomArea } from './ward-zoom.js';
import { LABEL_CONFIG } from './constants.js';
import { esc, fmtLoc } from './format.js';
import { toScreen } from './iso-primitives.js';
import { isRepo } from './selectors.js';

export interface VillageLabelSpec extends Position {
  wx?: number;
  wy?: number;
  selection?: Selection;
  id: string;
  html: string;
  prio: number;
  cls: string;
  onclick(): void;
  ondblclick?(): void;
  rec?: LabelCaption | null;
  fixed?: boolean;
}

export interface VillageLabelContext {
  state: AppState;
  cam: Camera;
  rightBound: number;
  actions: Pick<Navigation, 'focusOn' | 'openInspect'> & {
    focusWorldArea?(wx: number, wy: number, worldRadius: number, minScale?: number): void;
  };
  add(spec: VillageLabelSpec): void;
  isPinned(pred: (hit: Selection) => boolean): boolean;
}

function pointOnScreen(cam: Camera, rightBound: number, wx: number, wy: number) {
  const [sx, sy] = toScreen(cam, wx, wy, 0);
  return sx >= 20 && sx <= rightBound - 8 && sy >= 20 && sy <= cam.h - 20;
}

function focusFileNode(ctx: VillageLabelContext, node: QuarterNode) {
  ctx.actions.focusWorldArea?.(node.wx, node.wy, Math.max(0.35, node.worldR * 1.25), 3.6);
}

function addActiveFileBeacon(ctx: VillageLabelContext, comp: Compound, node: QuarterNode, filePath: string) {
  const base = baseName(filePath) || filePath;
  const [sx, sy] = toScreen(ctx.cam, node.wx, node.wy, (18 + node.tier * 3.5) * node.worldScale);
  const pinned = ctx.isPinned(o => o.kind === 'file' && o.townId === comp.townId && o.filePath === filePath);
  const sel: Selection = { kind: 'file', townId: comp.townId, filePath };
  ctx.add({
    id: `vaf-${comp.townId}-${filePath}`,
    html: esc(base),
    cls: 'wl wl-file hot',
    x: sx, y: sy - 10, wx: node.wx, wy: node.wy,
    prio: pinned ? LABEL_CONFIG.prio.pinned : LABEL_CONFIG.prio.active - 1,
    selection: sel,
    onclick: () => ctx.actions.openInspect(sel),
    ondblclick: () => focusFileNode(ctx, node),
  });
}

function zoomNode(ctx: VillageLabelContext, node: QuarterNode, mult: number, minScale?: number) {
  ctx.actions.focusWorldArea?.(node.wx, node.wy, Math.max(0.012, node.worldR * mult), minScale);
}

function wardSelectionFor(comp: Compound, node: QuarterNode): Selection {
  if (node.ward) return { kind: 'ward', townId: comp.townId, wardId: node.ward.id, wardPath: node.path, quarter: node };
  const topDir = comp.districtMap.get(grouping.topGroup(node.path));
  return topDir ? { kind: 'folder', townId: comp.townId, folder: topDir, quarter: node } : { kind: 'factory', townId: comp.townId };
}

function recordedTitle(title: string, loc: number, estimated = false) {
  return loc > 0 ? `${title}  ${estimated ? '≈' : ''}${fmtLoc(loc)}` : title;
}

function locTagHtml(loc: number | undefined, estimated = false) {
  return loc && loc > 0 ? `<span class="loc">${estimated ? '≈' : ''}${esc(fmtLoc(loc))}</span>` : '';
}

function clusterTitle(ward?: Ward) {
  return ward?.clusterCaption ?? ward?.clusterRange;
}

function addWardQuarterLabel(ctx: VillageLabelContext, comp: Compound, node: QuarterNode, title: string) {
  const isBuilding = node.interior?.style === 'building';
  const fixed = !!clusterTitle(node.ward);
  const wardId = node.ward?.id;
  const pinned = ctx.isPinned(o => o.kind === 'ward' && o.townId === comp.townId && (o.wardId === wardId || o.wardPath === node.path));
  const [sx, sy] = toScreen(ctx.cam, node.wx, node.wy, isBuilding ? 24 : (node.interior?.floorZ ?? 0));
  const { prio: P_ } = LABEL_CONFIG;
  const sel = wardSelectionFor(comp, node);
  ctx.add({
    id: `vq-${comp.townId}-${node.id}`, fixed,
    html: `${esc(title)}${locTagHtml(node.loc, node.ward?.estimatedLoc)}`,
    cls: 'wl wl-dir',
    x: sx, y: isBuilding ? sy - 6 : sy, wx: node.wx, wy: node.wy,
    prio: pinned ? P_.pinned : P_.detail + 2 + node.depth + (isBuilding ? 1 : 0),
    selection: sel,
    onclick: () => ctx.actions.openInspect(sel),
    ondblclick: () => { const area = wardZoomArea(node); ctx.actions.focusWorldArea?.(node.wx, node.wy, area.radius, area.minScale); },
    rec: { kind: 'dir', title: fixed ? recordedTitle(title, node.loc, node.ward?.estimatedLoc) : title },
  });
  if (node.hot && node.activeFiles[0]) addActiveFileBeacon(ctx, comp, node, node.activeFiles[0]);
}

function fileLabelReadable(camScale: number, node: QuarterNode) {
  if (node.interior?.style === 'crate') {
    const side = Math.min(node.interior.rx, node.interior.ry);
    return side * 64 * camScale >= 12;
  }
  return node.worldScale * camScale >= 0.38 && node.worldR * 44 * camScale >= 10;
}

function fileLabelZ(node: QuarterNode) {
  if (node.interior?.style === 'crate') return node.interior.floorZ;
  return node.hot ? (18 + node.tier * 3.5) * node.worldScale : 0;
}

function addFileQuarterLabel(ctx: VillageLabelContext, comp: Compound, node: QuarterNode) {
  const pinned = ctx.isPinned(o => o.kind === 'file' && o.townId === comp.townId && o.filePath === node.path);
  if (!pinned && !node.hot && !fileLabelReadable(ctx.cam.scale, node)) return;
  const [sx, sy] = toScreen(ctx.cam, node.wx, node.wy, fileLabelZ(node));
  const { prio: P_ } = LABEL_CONFIG;
  const sel: Selection = { kind: 'file', townId: comp.townId, filePath: node.path, quarter: node };
  const prio = pinned ? P_.pinned : node.hot ? P_.active - 2 : P_.detail + node.depth + Math.min(3, node.tier);
  const yOff = node.interior?.style === 'crate' ? 18 : node.hot ? -10 : 12;
  ctx.add({
    id: `vq-${comp.townId}-${node.id}`,
    html: `${esc(node.label)}${locTagHtml(node.loc)}`,
    cls: `wl wl-file${node.hot ? ' hot' : ''}`,
    x: sx, y: sy + yOff, wx: node.wx, wy: node.wy, prio,
    selection: sel,
    onclick: () => ctx.actions.openInspect(sel),
    ondblclick: () => zoomNode(ctx, node, node.interior?.style === 'crate' ? 2.4 : 1.35, 3.6),
    rec: { kind: node.interior?.style === 'crate' ? 'building' : 'dir', title: node.label },
  });
}

function addOverflowLabel(ctx: VillageLabelContext, comp: Compound, ov: QuarterOverflow, maxDepth: number) {
  if (ov.alpha < 0.65 || maxDepth - ov.depth >= 2) return;
  const zonePx = ov.zoneR * 44 * ctx.cam.scale;
  if (ov.depth < maxDepth && zonePx > Math.min(ctx.cam.w, ctx.cam.h) * 0.62) return;
  if (!pointOnScreen(ctx.cam, ctx.rightBound, ov.wx, ov.wy)) return;
  const [sx, sy] = toScreen(ctx.cam, ov.wx, ov.wy, 0);
  const sel: Selection = { kind: 'ward', townId: comp.townId, wardId: ov.ward.id, wardPath: ov.ward.path, wardObj: ov.ward };
  ctx.add({
    id: `vov-${comp.townId}-${ov.id}`,
    html: `+${ov.count} more`,
    cls: 'wl wl-more',
    x: sx, y: sy, wx: ov.wx, wy: ov.wy,
    prio: LABEL_CONFIG.prio.detail - 2,
    selection: sel,
    onclick: () => ctx.actions.openInspect(sel),
  });
}

function hasVisibleModuleLabels(frame: { nodes: QuarterNode[] } | undefined, dirName: string) {
  if (!frame?.nodes.length) return false;
  return frame.nodes.some(n => n.alpha >= 0.45 && n.interior?.style === 'building' && grouping.contains(dirName, n.path));
}

function hasDistrictCutaway(frame: { buildingCutaways?: Map<string, number> } | undefined, dirName: string) {
  if (!frame?.buildingCutaways?.size) return false;
  const prefix = `${dirName}:`;
  for (const [key, cut] of frame.buildingCutaways) {
    if (key.startsWith(prefix) && cut >= 0.45) return true;
  }
  return false;
}

function isDirLabelSuperseded(ctx: Pick<VillageLabelContext, 'state' | 'cam'>, townId: TownId, d: District) {
  const frame = ctx.state.villageFrames?.get(townId);
  if (d.layout && frame?.nodes.some(n => n.path === d.name && n.alpha >= 0.45)) return true;
  if (ctx.cam.scale >= LABEL_CONFIG.zoom.village && isRealMultiBuildingDistrict(d) && hasVisibleModuleLabels(frame, d.name)) {
    return true;
  }
  return (frame?.districtUnfold.get(d.name) || 0) >= 0.45 || hasDistrictCutaway(frame, d.name);
}

export function districtSelection(townId: TownId, d: District): Selection {
  const group = d.layout?.group.ward;
  if (group && group.id >= 0) {
    const ward = d.subs.find(b => b.layoutUnit?.ward?.id === group.id)?.layoutUnit?.ward ?? group;
    return { kind: 'ward', townId, wardId: ward.id, wardPath: ward.path, wardObj: ward };
  }
  const lot = d.subs.find(b => b.isMain)?.layoutUnit?.lot;
  return lot ? { kind: 'file', townId, filePath: lot.path, lot } : { kind: 'folder', townId, folder: d };
}

function addDirLabel(
  ctx: Pick<VillageLabelContext, 'state' | 'cam' | 'actions' | 'add'>,
  comp: Compound,
  d: District,
  stat: FolderStat | null | undefined,
  prio: number,
) {
  const { townId } = comp;
  if (isDirLabelSuperseded(ctx, townId, d)) return;
  const ward = d.layout?.group.ward;
  const caption = clusterTitle(ward);
  const [fx, base] = toScreen(ctx.cam, d.x, d.y, caption ? d.layout?.captionHeight ?? 20 : 20);
  const top = caption ? base : d.subs.reduce((y, sub) => Math.min(y,
    toScreen(ctx.cam, sub.x, sub.y, sub.peakZ || sub.tall + sub.roofH)[1]), base);
  // At distant zoom keep the letter and line count together, without losing
  // the full accessible name or changing the anchor as the timeline advances.
  const compact = caption && ctx.cam.scale < 1 / 3;
  const prefix = compact ? caption.slice(0, caption.indexOf(' ') + 1) : '';
  const title = caption?.slice(prefix.length) ?? (ward ? ward.bundleLabel ?? d.name : d.name + '/');
  const titleHtml = prefix ? `<span class="sr-only">${esc(prefix)}</span>${esc(title)}` : esc(title);
  const estimated = ward?.estimatedLoc;
  const locHtml = locTagHtml(d.locAtT, estimated);
  const diffParts = isAllLabels(ctx.state) && stat
    ? `${stat.added ? `<span class="add">+${stat.added}</span>` : ''}${stat.deleted ? `<span class="del">-${stat.deleted}</span>` : ''}`
    : '';
  const statHtml = diffParts ? `<span class="diff">${diffParts}</span>` : '';
  ctx.add({
    id: `dl-${townId}-${d.name}`, html: `${titleHtml}${locHtml}${statHtml}`, cls: 'wl wl-dir',
    x: fx, y: top - 12, wx: d.x, wy: d.y, prio, fixed: !!caption,
    selection: districtSelection(townId, d),
    onclick: () => ctx.actions.openInspect(districtSelection(townId, d)),
    ondblclick: () => ctx.actions.focusWorldArea?.(d.x, d.y, districtZoomRadius(comp, d), districtZoomMinScale(comp, d)),
    rec: { kind: 'dir', title: caption ? recordedTitle(title, d.locAtT, estimated) : title },
  });
}

function sparseDependencies(state: AppState, comp: Compound) {
  return comp.f.layoutDefinition?.grouping === 'dependencies' && !isAllLabels(state);
}

// On a wide shot the director can still be tracking a subset of the towns.
// Drop their folder signs and commit counts together with their neighbors.
export function isOverviewShot(state: AppState, cam: Camera) {
  return !!state.shot && !isAllLabels(state) && cam.scale < LABEL_CONFIG.zoom.spotlight
    && (state.world?.compounds.length ?? 0) > 1;
}

function showDistricts({ state, cam }: Pick<VillageLabelContext, 'state' | 'cam'>, tier: number) {
  return cam.scale >= LABEL_CONFIG.zoom.spotlight || (tier >= 1 && !isOverviewShot(state, cam));
}

function showBuildingNames(state: AppState, tier: number) {
  return tier >= 2 || isAllLabels(state) || !!state.shot;
}

export function collectVillageLabels(ctx: VillageLabelContext, comp: Compound, tier = 2) {
  if (ctx.state.labelMode === 'off' || !showDistricts(ctx, tier)) return;
  const frame = ctx.state.villageFrames?.get(comp.townId);
  if (ctx.cam.scale < LABEL_CONFIG.zoom.village || !frame?.nodes.length) {
    if (!sparseDependencies(ctx.state, comp) && showBuildingNames(ctx.state, tier)) collectBuildingNames(ctx, comp);
    return;
  }
  const maxDepth = frame.maxDepth ?? 0;
  const visible = frame.nodes
    .filter(n => n.alpha >= 0.45 && (n.interior?.style === 'building' || maxDepth - n.depth <= 1) && pointOnScreen(ctx.cam, ctx.rightBound, n.wx, n.wy))
    .sort((a, b) => (b.depth - a.depth) || (Number(b.hot) - Number(a.hot)) || (b.loc - a.loc));
  const sparse = sparseDependencies(ctx.state, comp);
  let wards = 0;
  for (const node of visible) {
    if (node.kind !== 'ward') continue;
    const title = clusterTitle(node.ward) ?? (sparse ? undefined : node.label);
    if (!title) continue;
    addWardQuarterLabel(ctx, comp, node, title);
    if (++wards >= 14) break;
  }
  for (const node of visible.filter(n => n.kind === 'file').slice(0, 16)) addFileQuarterLabel(ctx, comp, node);
  for (const ov of frame.overflows) addOverflowLabel(ctx, comp, ov, maxDepth);
}

export function isAllLabels(state: Pick<AppState, 'labelMode' | 'showAllLabels'>) {
  return state.labelMode === 'all' || (!state.labelMode && Boolean(state.showAllLabels));
}

export function lockedFocusTownId(state: Pick<AppState, 'focusTownId'>, cam: Pick<Camera, 'userMoved'>) {
  return state.focusTownId !== '' && !cam.userMoved ? state.focusTownId : '';
}

export function centerVillageTownId(
  compounds: readonly Pick<Compound, 'townId' | 'cx' | 'cy' | 'outerR' | 'snap'>[],
  cam: Camera,
  rightBound = cam.w,
) {
  const vx = rightBound * 0.5;
  const vy = cam.h * 0.5;
  const viewR = Math.hypot(vx, vy);
  let bestTownId = '';
  let bestDist = Infinity;
  for (const c of compounds) {
    if (!c.snap.founded) continue;
    const [sx, sy] = toScreen(cam, c.cx, c.cy, 0);
    const d = Math.hypot(sx - vx, sy - vy);
    if (d <= viewR + (c.outerR || 4) * 64 * cam.scale && d < bestDist) { bestDist = d; bestTownId = c.townId; }
  }
  return bestTownId;
}

/** Single canonical focal city per frame: sole repo, locked focus, or screen-center city past spotlight zoom. */
export function resolveSpotlightTownId(
  state: Pick<AppState, 'labelMode' | 'focusTownId'>,
  cam: Camera,
  compounds: readonly Pick<Compound, 'townId' | 'cx' | 'cy' | 'outerR' | 'snap'>[],
  rightBound = cam.w,
) {
  if (state.labelMode === 'off') return '';
  const founded = compounds.filter(c => c.snap.founded);
  if (founded.length === 1) return founded[0].townId;
  const locked = lockedFocusTownId(state, cam);
  if (locked !== '' && founded.some(c => c.townId === locked)) return locked;
  if (cam.scale >= LABEL_CONFIG.zoom.spotlight) return centerVillageTownId(founded, cam, rightBound);
  return '';
}

/** Unified semantic-zoom tier (0 overview, 1 spotlight/city, 2 detail/interior) shared across every label kind. */
export function labelTier(state: AppState, cam: Camera, townId: TownId, spotlightTownId = '') {
  if (state.labelMode === 'off') return 0;
  // A video shot spotlights every repository it is about, from the moment the camera sets off towards it.
  const inSpotlight = townId !== '' && (townId === spotlightTownId || Boolean(state.shot?.subjects.has(townId)));
  if (isAllLabels(state)) {
    if (cam.scale >= LABEL_CONFIG.zoom.detail) return 2;
    return inSpotlight || cam.scale >= LABEL_CONFIG.zoom.spotlight ? 1 : 0;
  }
  if (!inSpotlight) return 0;
  return cam.scale >= LABEL_CONFIG.zoom.detail ? 2 : 1;
}

function dirLabelPrio(d: District, flags: { selected: boolean; hovered: boolean; hasStat: boolean; hot: boolean; townPinned: boolean }) {
  const { prio: P_ } = LABEL_CONFIG;
  if (flags.selected) return P_.pinned;
  if (flags.hovered) return P_.pinned - 2;
  if (flags.hasStat && flags.townPinned) return P_.pinned - 5;
  if (flags.hasStat || flags.hot) return P_.detail + 14;
  return P_.detail + 1 + Math.min(8, Math.log10(Math.max(10, d.locAtT || 10))) + Math.min(0.9, (d.filesAtT || 0) / 1000);
}

function focusedSiteFor(state: AppState, comp: Compound) {
  const pick = (obj: Selection | null) => (obj && (obj.kind === 'site' || obj.kind === 'worker') && obj.townId === comp.townId ? comp.sites.find(s => s.k === obj.k) : null);
  return pick(state.inspect) || pick(state.hovered);
}

function focusedExternalFor(state: AppState, comp: Compound) {
  const pick = (obj: Selection | null) => (obj && obj.kind === 'external' && obj.townId === comp.townId ? comp.extWorking.find(it => it.a.id === obj.agentId) : null);
  return pick(state.inspect) || pick(state.hovered);
}

function folderNameOf(sel: Selection | null, townId: TownId) {
  return sel?.kind === 'folder' && sel.townId === townId ? sel.folder?.name || null : null;
}

function focusedFolderName(state: AppState, townId: TownId) {
  return folderNameOf(state.inspect, townId) || folderNameOf(state.hovered, townId);
}

type DirLabelCtx = Pick<VillageLabelContext, 'state' | 'cam' | 'actions' | 'add'>;

function settlementStatsMap(comp: Compound) {
  return comp.liveMode ? new Map((comp.f.diff?.folderStats || []).map(s => [s.name, s])) : new Map<string, FolderStat>();
}

function addSettlementDirLabels(ctx: DirLabelCtx, comp: Compound, townPinned: boolean, boosted: Set<string>) {
  const stats = settlementStatsMap(comp);
  const selectedName = folderNameOf(ctx.state.inspect, comp.townId);
  const hoveredName = folderNameOf(ctx.state.hovered, comp.townId);
  const ranked = comp.districts
    .filter(d => !boosted.has(d.name))
    .map(d => {
      const stat = stats.get(d.name);
      const flags = { selected: d.name === selectedName, hovered: d.name === hoveredName, hasStat: Boolean(stat), hot: comp.hotDistricts.has(d.name), townPinned };
      return { d, stat, prio: dirLabelPrio(d, flags) };
    })
    .sort((a, b) => (b.prio - a.prio) || a.d.name.localeCompare(b.d.name));
  // Let screen-space collisions decide which signs fit, after filtering off-screen plots.
  for (const { d, stat, prio } of ranked) addDirLabel(ctx, comp, d, stat, prio);
}

function addRepoDiffLabels(ctx: DirLabelCtx, comp: Compound) {
  const prio = LABEL_CONFIG.prio.pinned - 5;
  comp.f.diff?.folderStats?.forEach(st => {
    const d = comp.districtMap.get(st.name);
    if (d) addDirLabel(ctx, comp, d, st, prio);
  });
}

function collectOverviewDirLabels(ctx: DirLabelCtx, comp: Compound, townPinned: boolean) {
  if (townPinned && comp.liveMode && isRepo(comp.f) && comp.f.diff?.folderStats?.length) {
    addRepoDiffLabels(ctx, comp);
    return;
  }
  const folderName = focusedFolderName(ctx.state, comp.townId);
  if (!folderName) return;
  const d = comp.districtMap.get(folderName);
  if (d) addDirLabel(ctx, comp, d, null, LABEL_CONFIG.prio.pinned);
}

export function collectActiveDirLabels(ctx: DirLabelCtx, comp: Compound, townPinned: boolean, tier: number) {
  if (ctx.state.labelMode === 'off') return;
  const visible = showDistricts(ctx, tier);
  const { prio: P_ } = LABEL_CONFIG;
  if (sparseDependencies(ctx.state, comp)) {
    // Use canonical membership for priority. Activity and historical sizes change every frame.
    if (!visible) return;
    for (const d of comp.districts) {
      const ward = d.layout?.group.ward;
      if (!ward || !clusterTitle(ward)) continue;
      addDirLabel(ctx, comp, d, null, P_.detail + Math.log2(ward.count + 1));
    }
    return;
  }
  const boosted = new Set<string>();
  const activeLane = focusedSiteFor(ctx.state, comp);
  if (activeLane) {
    const statsMap = new Map((activeLane.l.diff?.folderStats || []).map(s => [s.name, s]));
    activeLane.touchedDistricts.forEach(d => { boosted.add(d.name); addDirLabel(ctx, comp, d, statsMap.get(d.name), P_.pinned - 5); });
  } else {
    const activeExt = focusedExternalFor(ctx.state, comp);
    if (activeExt?.district) { boosted.add(activeExt.district.name); addDirLabel(ctx, comp, activeExt.district, null, P_.pinned - 5); }
  }
  if (visible) addSettlementDirLabels(ctx, comp, townPinned, boosted);
  else if (!boosted.size) collectOverviewDirLabels(ctx, comp, townPinned);
}
