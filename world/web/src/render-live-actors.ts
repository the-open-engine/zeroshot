/** Depth-sorted painting for live-moving external agents, dark-factory lane crews, and subagent drones. */
import type { AgentMotionFrame, LiveExternalAgent } from './agent-motion.js';
import type { CrewMotionFrame } from './crew-motion.js';
import type { DroneMotionFrame } from './drone-motion.js';
import type { AgentMotionVisual, SkinHooks } from './skin-types.js';
import type { DrawItem, RenderEnv } from './world-types.js';
import { harnessMeta } from './format.js';
import { toScreen } from './iso-primitives.js';
import { agentHealthFlags, branchRibbonColor } from './layers/pipeline/model.js';
import {
  drawAgentOverlays,
  drawAgentScanPulse,
  drawAgentWalkWake,
  drawCrewHealthOverlays,
  drawLiveDrone,
  type ResolvedAgentPose,
} from './render-agent-choreography.js';
import { pointInView, type ViewRect } from './view-cull.js';

const AGENT_PAD = { side: 96, up: 120, down: 48 };

function buildLivePose(ag: LiveExternalAgent, base: ResolvedAgentPose | undefined): ResolvedAgentPose {
  const walking = ag.phase === 'walking';
  if (base) return { ...base, x: ag.x, y: ag.y, onFile: ag.onFile, walking };
  return {
    x: ag.x, y: ag.y, targetX: ag.comp.cx, targetY: ag.comp.cy, onFile: false, walking,
    posture: 'thinking', ribbonColor: branchRibbonColor(ag.item.a.branch), flags: agentHealthFlags(ag.item.a),
  };
}

function drawWithAlpha(ctx: CanvasRenderingContext2D, alpha: number, draw: () => void) {
  if (alpha >= 0.99) { draw(); return; }
  ctx.save(); ctx.globalAlpha *= alpha; draw(); ctx.restore();
}

function toMotionVisual(
  a: { phase: string; dx: number; dy: number; stepPhase: number; speedNorm: number; faceX: number; settle: number },
  transit: boolean,
): AgentMotionVisual | undefined {
  const walking = a.phase === 'walking';
  if (!walking && a.settle >= 1) return undefined;
  return { walking, transit, dx: a.dx, dy: a.dy, stepPhase: a.stepPhase, speedNorm: a.speedNorm, faceX: a.faceX, settle: a.settle };
}

export function pushLiveExternalAgents<G>(
  env: RenderEnv,
  H: SkinHooks<G>,
  g: G,
  spec: { motion: AgentMotionFrame; poses: Map<string, ResolvedAgentPose>; view: ViewRect; skinId: string; t: number },
  things: DrawItem[],
) {
  const { motion, poses, view, skinId, t } = spec;
  for (const ag of motion.agents) {
    if (!pointInView(view, ag.x, ag.y, AGENT_PAD)) continue;
    const hs = harnessMeta(ag.item.a);
    if (ag.phase === 'seated') {
      const alpha = ag.comp.isWorking ? 1 : 1 - ag.comp.dormancy * 0.45;
      const seated = { ...ag.item, x: ag.x, y: ag.y, hs };
      things.push({
        d: ag.x + ag.y + 0.06,
        draw() {
          if (ag.wake.length) drawAgentWalkWake(env, ag, skinId);
          drawWithAlpha(env.ctx, alpha, () => H.drawExternalSeated(g, seated, t));
        },
      });
      continue;
    }
    const livePose = buildLivePose(ag, poses.get(ag.id));
    const relocated = { ...ag.item, x: ag.x, y: ag.y, hs, indoor: ag.onFile, posture: livePose.posture, motion: toMotionVisual(ag, ag.transit) };
    things.push({
      d: ag.x + ag.y + 0.08,
      draw() {
        if (!ag.onFile) drawAgentWalkWake(env, ag, skinId);
        if (ag.scanPulse) drawAgentScanPulse(env, ag);
        H.drawExternalWorker(g, relocated, t);
        drawAgentOverlays(env, livePose, t, skinId);
      },
    });
  }
}

export function pushLiveCrew<G>(
  env: RenderEnv,
  H: SkinHooks<G>,
  g: G,
  spec: { crew: CrewMotionFrame; view: ViewRect; skinId: string; t: number },
  things: DrawItem[],
) {
  const { crew, view, skinId, t } = spec;
  for (const actor of crew.actors) {
    if (!pointInView(view, actor.x, actor.y, AGENT_PAD)) continue;
    if (actor.phase === 'seated' && actor.seat) {
      const alpha = actor.comp.isWorking ? 1 : 1 - actor.comp.dormancy * 0.45;
      const seat = { ...actor.seat, x: actor.x, y: actor.y };
      things.push({ d: actor.x + actor.y + 0.06, draw: () => drawWithAlpha(env.ctx, alpha, () => H.drawRestingFigure(g, seat, t)) });
      continue;
    }
    const worker = {
      x: actor.x, y: actor.y, townId: actor.townId, k: actor.k, j: actor.j, wi: actor.wi,
      member: actor.member, comp: actor.comp, site: actor.site, working: actor.phase === 'working',
      motion: toMotionVisual(actor, false),
    };
    const health = [...(actor.member.health || []), ...(actor.site?.l.health || [])];
    const flags = health.length ? agentHealthFlags({ health }) : null;
    things.push({
      d: actor.x + actor.y + 0.08,
      draw() {
        H.drawCrewWorker(g, worker, t);
        if (flags) drawCrewHealthOverlays(env, { x: actor.x, y: actor.y, flags, skinId }, t);
      },
    });
  }
}

export function pushLiveDrones(
  env: RenderEnv,
  spec: { drones: DroneMotionFrame; view: ViewRect; skinId: string; t: number },
  things: DrawItem[],
) {
  const { drones, view, skinId, t } = spec;
  for (const drone of drones.drones) {
    if (!pointInView(view, drone.x, drone.y, AGENT_PAD)) continue;
    things.push({ d: drone.x + drone.y + 0.14, draw: () => drawLiveDrone(env, drone, skinId, t) });
    if (drone.phase !== 'returning') {
      const [sx, sy] = toScreen(env.cam, drone.x, drone.y, 8 + drone.arcLift);
      env.hits.addPoint({
        x: sx, y: sy, r: Math.max(8, 9 * env.cam.scale),
        kind: 'external', agentId: drone.parentId, townId: drone.compTownId,
        drone: { label: drone.label, file: drone.file, folder: drone.folder, action: drone.action },
      });
    }
  }
}
