/** Pure agent-pose resolution for L2 Village zoom and external-agent targets. */
import { type TownId } from './repository-bindings.js';
import type { Activity } from './activity-types';
import type { ExternalAgentTarget } from './agent-motion';
import type { AgentPlacement } from './layout/types';
import { agentHealthFlags, branchRibbonColor, classifyAgentPosture } from './layers/pipeline/model';
import type { AgentHealthFlags, AgentPosture } from './layers/pipeline/types';
import { findBestQuarterNode, normalizeRelFile } from './village-agents';
import { treeGrouping } from './village-grouping';
import type { CompoundVillageFrame, QuarterNode } from './village-model';
import type { Compound, World } from './world-types';

export interface ResolvedAgentPose {
  x: number;
  y: number;
  targetX: number;
  targetY: number;
  onFile: boolean;
  walking?: boolean;
  fileNode?: QuarterNode;
  /** The file it works on, whether or not its building is open: the same at every zoom. */
  filePath?: string;
  posture: AgentPosture;
  ribbonColor: string | null;
  flags: AgentHealthFlags;
}

function recentFile(recent: Activity[] | undefined, roots: (string | null | undefined)[]) {
  for (const act of [...(recent || [])].reverse()) {
    if (!/read|edit|write|patch|file|view|replace/i.test(act.kind || '')) continue;
    const hit = normalizeRelFile(act.text, roots);
    if (hit) return hit;
  }
  return '';
}

/**
 * How far open the building an agent works in is. A lone district opens as a whole (`districtUnfold`), but a district of
 * several buildings opens each one on its own (`buildingCutaways`, one shell each), so read the agent's own building's
 * shell: a sibling opening, even one whose folder holds its file (`web/src` round `web/src/hud`), leaves it outside.
 */
function openAmount(frame: CompoundVillageFrame | undefined, item: AgentPlacement, filePath: string, node: QuarterNode | undefined) {
  const district = item.district;
  if (!district) return node ? node.alpha : 0;
  const whole = frame?.districtUnfold.get(district.name) || 0;
  const shells = frame?.shells?.filter(s => s.key.startsWith(`${district.name}:`));
  if (!shells?.length || !filePath) return whole;
  const shell = item.building
    ? shells.find(s => s.path === item.building)
    : treeGrouping(frame?.parents).deepestHolder(filePath, shells, s => s.path || undefined);
  return Math.max(whole, shell?.cutaway || 0);
}

/** How far from a file's centre an agent stands: beside a small crate or inside a room, not outside its walls. */
function doorstepRadius(node: QuarterNode) {
  const room = node.interior;
  if (room?.style === 'crate') return Math.min(0.22, Math.max(0.04, node.worldR * 1.15));
  if (room?.style === 'room') return Math.min(0.28, Math.max(0.06, Math.min(room.rx, room.ry) * 0.55));
  return Math.max(0.32, node.worldR * 0.78);
}

export function resolveAgentPose(
  item: AgentPlacement,
  comp: Compound,
  frame: CompoundVillageFrame | undefined,
  slotIndex: number,
  slotTotal: number,
): ResolvedAgentPose {
  const roots = [item.a.checkoutRoot, comp.f.repoRoot];
  const filePath = normalizeRelFile(item.a.file, roots) || recentFile(item.a.recent, roots);
  const node = findBestQuarterNode(frame, filePath);
  const unfold = openAmount(frame, item, filePath, node);
  const posture = classifyAgentPosture(item.a);
  const ribbonColor = branchRibbonColor(item.a.branch);
  const flags = agentHealthFlags(item.a);
  if (node && unfold > 0.08) {
    const angle = 0.85 + (slotTotal > 1 ? (slotIndex / slotTotal) * Math.PI * 1.4 - 0.7 : 0);
    const r = doorstepRadius(node);
    const doorX = node.wx + Math.cos(angle) * r;
    const doorY = node.wy + Math.sin(angle) * r;
    const u = Math.min(1, unfold);
    return {
      x: item.x + (doorX - item.x) * u,
      y: item.y + (doorY - item.y) * u,
      targetX: node.wx,
      targetY: node.wy,
      onFile: u >= 0.45,
      fileNode: node,
      filePath,
      posture,
      ribbonColor,
      flags,
    };
  }
  const target = item.at || item.district || { x: comp.cx, y: comp.cy };
  return { x: item.x, y: item.y, targetX: target.x, targetY: target.y, onFile: false, filePath, posture, ribbonColor, flags };
}

export function resolveCompoundAgentPoses(comp: Compound, frame: CompoundVillageFrame | undefined) {
  const byFile = new Map<string, number>();
  const totals = new Map<string, number>();
  for (const it of comp.extWorking) {
    const k = it.a.file || it.a.folder || '';
    totals.set(k, (totals.get(k) || 0) + 1);
  }
  return comp.extWorking.map((item) => {
    const k = item.a.file || item.a.folder || '';
    const slot = byFile.get(k) || 0;
    byFile.set(k, slot + 1);
    return { item, pose: resolveAgentPose(item, comp, frame, slot, totals.get(k) || 1) };
  });
}

export function collectExternalTargets(
  world: World,
  frames: Map<TownId, CompoundVillageFrame>,
): { targets: ExternalAgentTarget[]; poses: Map<string, ResolvedAgentPose> } {
  const targets: ExternalAgentTarget[] = [];
  const poses = new Map<string, ResolvedAgentPose>();
  for (const comp of world.compounds) {
    const frame = frames.get(comp.townId);
    for (const { item, pose } of resolveCompoundAgentPoses(comp, frame)) {
      poses.set(item.a.id, pose);
      // Zooming in opens buildings and finds the file's node; the agent has not moved, so its key must not change.
      const fileKey = pose.filePath || item.a.file || '';
      targets.push({
        id: item.a.id, item, comp, x: pose.x, y: pose.y, townId: comp.townId,
        districtName: item.district?.name,
        locationKey: `work:${comp.townId}:${item.district?.name || ''}:${fileKey}`,
        mode: 'working', posture: pose.posture, onFile: pose.onFile,
      });
    }
    for (const seat of comp.extBench?.seats || []) {
      targets.push({
        id: seat.a.id, item: seat, comp, x: seat.x, y: seat.y, townId: comp.townId,
        locationKey: `seated:${comp.townId}`, mode: 'seated', posture: 'idle', onFile: false,
      });
    }
  }
  return { targets, poses };
}
