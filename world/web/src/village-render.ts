import { grouping, baseName } from './village-grouping.js';
/** Cutaway building shell + interior crate rendering, frame preparation, and hit registration. */
import { type TownId } from './repository-bindings.js';
import type { CanvasStyle, ScreenCamera, SkinHooks } from './skin-types.js';
import type { ViewRect } from './view-cull.js';
import type { Compound, DrawItem, RenderEnv, Selection } from './world-types.js';
import type { CompoundVillageFrame, QuarterNode } from './village-model.js';
import type { BuildingShell } from './village-types.js';
import type { VillageStore } from './village-store.js';
import { fmtLoc, fmtNum } from './format.js';
import { P, poly, toScreen } from './iso-primitives.js';
import { drawCutawayShellBack, drawCutawayShellFront, drawInteriorCrate, drawInteriorCrateShadow } from './village-interior-render.js';
import { buildCompoundVillageFrame } from './village-model.js';
import { fileLanguage } from './tooltip-content.js';

export { fileLanguage };

function isHighlighted(sel: Selection | null, node: QuarterNode) {
  if (!sel || sel.townId !== node.townId) return false;
  if (node.kind === 'ward') return sel.kind === 'ward' && (sel.wardId === node.ward?.id || sel.wardPath === node.path);
  return sel.kind === 'file' && sel.filePath === node.path;
}

function footprintHighlightStyle(style: CanvasStyle, strong: boolean) {
  if (style === 'tactical') {
    return strong
      ? { col: '#ffc44a', fill: 'rgba(255,196,74,0.16)' }
      : { col: '#38d9f5', fill: 'rgba(56,217,245,0.14)' };
  }
  if (style === 'cad') {
    return strong
      ? { col: '#ffc44a', fill: 'rgba(255,196,74,0.18)' }
      : { col: '#56ccff', fill: 'rgba(86,204,255,0.18)' };
  }
  return strong
    ? { col: '#e2a326', fill: 'rgba(226,163,38,0.20)' }
    : { col: '#f0b840', fill: 'rgba(240,184,64,0.13)' };
}

function drawFootprintHighlight(
  ctx: CanvasRenderingContext2D,
  node: QuarterNode,
  opts: { style: CanvasStyle; inv: number; selected: boolean; hovered: boolean },
) {
  const pad = node.interior?.style === 'building' ? 1.12 : 1;
  const rx = (node.interior?.rx ?? node.worldR) * pad;
  const ry = (node.interior?.ry ?? node.worldR) * pad;
  const z = node.interior?.floorZ ?? 0;
  const st = footprintHighlightStyle(opts.style, opts.selected);
  ctx.save();
  poly(ctx, [
    P(node.wx - rx, node.wy - ry, z), P(node.wx + rx, node.wy - ry, z),
    P(node.wx + rx, node.wy + ry, z), P(node.wx - rx, node.wy + ry, z),
  ], st.fill, st.col, (opts.selected ? 2.1 : 1.5) * opts.inv);
  ctx.restore();
}

export function drawVillageGrounds(
  _env: RenderEnv,
  _skinId: string,
  _frames: Map<TownId, CompoundVillageFrame>,
) {
  // Cutaway building floors and interior rooms render in depth-sorted actor order inside pushVillageActors.
}

function pushShellActors(
  ctx: CanvasRenderingContext2D,
  frame: CompoundVillageFrame,
  opts: { style: CanvasStyle; inv: number },
  things: DrawItem[],
) {
  const batched = new Set<QuarterNode>();
  // Existing receiver geometry determines paint order only; crate placement is unchanged.
  const shells = [...(frame.shells || [])].sort((a, b) => a.rx * a.ry - b.rx * b.ry);
  for (const shell of shells) {
    const crates = frame.nodes.filter(node => node.interior?.style === 'crate' && node.alpha > 0.04 && !batched.has(node)
      && node.interior.floorZ === shell.baseZ
      && Math.abs(node.wx - shell.cx) <= shell.rx && Math.abs(node.wy - shell.cy) <= shell.ry);
    crates.forEach(node => batched.add(node));
    const backD = (shell.cx - shell.rx) + (shell.cy - shell.ry) - 0.02;
    const frontD = (shell.cx + shell.rx) + (shell.cy + shell.ry) + 0.01;
    things.push({ d: backD, draw: () => {
      drawCutawayShellBack(ctx, shell, opts.style, opts.inv);
      // Clip casts to their floor so another building's shadow pass cannot dim these cues.
      ctx.save();
      poly(ctx, [P(shell.cx-shell.rx, shell.cy-shell.ry, shell.baseZ), P(shell.cx+shell.rx, shell.cy-shell.ry, shell.baseZ),
        P(shell.cx+shell.rx, shell.cy+shell.ry, shell.baseZ), P(shell.cx-shell.rx, shell.cy+shell.ry, shell.baseZ)], null);
      ctx.clip();
      crates.forEach(node => drawInteriorCrateShadow(ctx, node, opts.style));
      ctx.restore();
    } });
    things.push({ d: frontD, draw: () => drawCutawayShellFront(ctx, shell, opts.style, opts.inv) });
  }
  return batched;
}

export function pushVillageActors<G extends { cam: ScreenCamera; _env?: RenderEnv }>(
  env: RenderEnv,
  _H: SkinHooks<G>,
  _g: G,
  opts: { comp: Compound; frame: CompoundVillageFrame; skinId: string; t: number },
  things: DrawItem[],
) {
  const { frame, t } = opts;
  const { ctx, state, cam } = env;
  const canvasStyle: CanvasStyle = state.activeSkin?.tokens?.canvas?.style ?? 'atlas';
  const inv = 1 / Math.max(1, cam.scale);
  const batchedShadows = pushShellActors(ctx, frame, { style: canvasStyle, inv }, things);
  for (const node of frame.nodes) {
    const selected = isHighlighted(state.inspect, node);
    const hovered = isHighlighted(state.hovered, node);
    const alpha = node.alpha;
    if (alpha <= 0.04) continue;
    const style = node.interior?.style;
    if (style === 'crate') {
      things.push({ d: node.wx + node.wy, draw: () => drawInteriorCrate(ctx, node, { style: canvasStyle, inv, selected: selected || hovered, alpha, t, reducedMotion: env.reducedMotion, shadow: !batchedShadows.has(node) }) });
    } else if ((style === 'room' || style === 'building') && (selected || hovered)) {
      const bias = style === 'building' ? -0.04 : -0.01;
      things.push({ d: node.wx + node.wy + bias, draw: () => drawFootprintHighlight(ctx, node, { style: canvasStyle, inv, selected, hovered }) });
    }
  }
}

function inspectPathOf(sel: Selection) {
  if (sel.kind === 'ward') return sel.wardPath || sel.wardObj?.path || sel.quarter?.path || '';
  if (sel.kind === 'file') return sel.filePath || sel.lot?.path || sel.quarter?.path || '';
  return sel.kind === 'folder' ? sel.folder.name : '';
}

function activeInspectPath(sel: Selection | null, townId: TownId) {
  return sel && sel.townId === townId ? inspectPathOf(sel) : '';
}


/**
 * Whether a village is still waiting for data it has asked for: its tree, or tiles of it. A layout atlas is complete
 * when published, and below scale 2 its view is skipped on purpose, so a layout town never waits.
 */
function awaitsVillageData(comp: Compound, frame: CompoundVillageFrame, snap: { root?: unknown } | undefined) {
  return !comp.f.layoutTree && (frame.missing.length > 0 || (frame.prefetch && !snap?.root));
}

function villageSource(comp: Compound, village: VillageStore, now: number, instant: boolean, camScale: number) {
  const target = comp.f.layoutTree ? { factory: comp.f.factory, repoRoot: comp.f.repoRoot, repoId: comp.f.repoId, grouping: comp.f.layoutDefinition!.grouping } : comp.f;
  // Interiors never open below scale 2; avoid forcing lazy historical layoutView materialization during overview replay.
  if (comp.f.layoutTree && camScale < 2) return { target, snap: undefined };
  const snap = comp.f.layoutView ? { ...comp.f.layoutView, opacity: () => 1 } : village.snapshot(target, now, instant);
  return { target, snap };
}

export function prepareVillageFrames(
  env: RenderEnv,
  shown: Compound[],
  view: ViewRect,
  village?: VillageStore,
) {
  const frames = new Map<TownId, CompoundVillageFrame>();
  let transitioning = false;
  let pending = false;
  if (village?.available()) {
    const now = performance.now();
    const rightInset = 0;
    for (const comp of shown) {
      const instant = env.reducedMotion || Boolean(env.state.tlRecording);
      const { target, snap } = villageSource(comp, village, now, instant, env.cam.scale);
      const inspectPath = activeInspectPath(env.state.inspect, comp.townId);
      const frame = buildCompoundVillageFrame(comp, snap, view, env.cam, {
        focused: env.state.focusTownId === comp.townId, rightInset, inspectPath,
      });
      if (frame.prefetch) village.ensure(target);
      if (frame.missing.length) village.requestTiles(target, frame.missing);
      if (frame.transitioning) transitioning = true;
      pending ||= awaitsVillageData(comp, frame, snap);
      if (frame.nodes.length || frame.districtUnfold.size || (frame.shells?.length || 0) > 0) {
        frames.set(comp.townId, frame);
      }
    }
    village.frames = frames;
  }
  env.state.villageFrames = frames;
  return { frames, transitioning, pending };
}

function nodeTooltipSub(node: QuarterNode) {
  if (node.kind === 'file') {
    const loc = node.loc ? `${fmtLoc(node.loc)} lines` : null;
    return [loc, fileLanguage(node.path), node.agents.length ? `active: ${node.agents.join(', ')}` : null].filter(Boolean).join(' · ');
  }
  const activeHint = node.activeFiles.length ? `editing ${baseName(node.activeFiles[0])}` : null;
  return [
    `${fmtNum(node.files)} files`,
    node.loc ? `${fmtLoc(node.loc)} lines` : null,
    activeHint,
  ].filter(Boolean).join(' · ');
}

function nodeWorldRect(node: QuarterNode) {
  const intr = node.interior;
  if (!intr) return undefined;
  return {
    x0: node.wx - intr.rx,
    y0: node.wy - intr.ry,
    x1: node.wx + intr.rx,
    y1: node.wy + intr.ry,
    z: intr.floorZ,
    topZ: intr.topZ,
  };
}

function registerNodeHit(env: RenderEnv, node: QuarterNode) {
  const { cam, hits } = env;
  const style = node.interior?.style;
  const zMid = style === 'building'
    ? (node.interior?.topZ ? node.interior.topZ * 0.45 : 14)
    : (node.interior?.floorZ ?? 0) + (style === 'crate' ? 6 : 2);
  const [sx, sy] = toScreen(cam, node.wx, node.wy, zMid);
  const r = style === 'crate'
    ? Math.max(12, Math.min(84, node.worldR * 44 * cam.scale))
    : Math.max(16, Math.min(110, node.worldR * 42 * cam.scale));
  const worldRect = nodeWorldRect(node);
  const sub = nodeTooltipSub(node);
  if (node.kind === 'file') {
    hits.addPoint({ x: sx, y: sy, r, worldRect, kind: 'file', townId: node.townId, filePath: node.path, quarter: node, label: node.label, sub });
    return;
  }
  if (node.ward) {
    hits.addPoint({ x: sx, y: sy, r, worldRect, kind: 'ward', townId: node.townId, wardId: node.ward.id, wardPath: node.path, quarter: node, label: node.label, sub });
    return;
  }
  if (style !== 'building') return;
  const folder = env.state.world?.compounds.find(c => c.townId === node.townId)?.districtMap.get(grouping.topGroup(node.path));
  if (folder) hits.addPoint({ x: sx, y: sy, r, worldRect, kind: 'folder', townId: node.townId, folder, quarter: node, label: node.label, sub });
}

export function registerVillageHits(env: RenderEnv, frames: Map<TownId, CompoundVillageFrame>) {
  const nodes: QuarterNode[] = [];
  for (const frame of frames.values()) nodes.push(...frame.nodes);
  nodes.sort((a, b) => b.depth - a.depth);
  for (const node of nodes) {
    if (node.alpha >= 0.35) registerNodeHit(env, node);
  }
}
