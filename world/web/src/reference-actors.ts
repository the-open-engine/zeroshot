import { harnessCatalog } from './harness-catalog';
/** Static work and signal specimens rendered through the active skin's public hooks. */
import { townIdOf } from './repository-bindings.js';
import { harnessMeta } from './format';
import { drawAgentOverlays, drawLiveDrone, type ResolvedAgentPose } from './render-agent-choreography';
import { referenceCompound } from './reference-fixtures';
import { pipelineLayer } from './layers/pipeline/layer';
import { layerDraw } from './layers/runtime';
import type { SkinGeometry } from './skin-geometry';
import type { ResolvedSkin } from './skin-types';

export type ReferenceLandmark =
  | 'construction' | 'expedition' | 'station' | 'meta'
  | 'courier' | 'backlog' | 'pr';

export type ReferenceSignal = 'reading' | 'testing' | 'needsInput' | 'contextHigh' | 'drone';

const REF_CREW = [
  { step: 'implement', graphKind: 'worker', stage: 0, active: false, model: 'example-worker' },
  { step: 'verify', graphKind: 'verifier', stage: 1, active: true, model: 'example-verifier' },
];

const LANDMARK_DRAWERS: Record<ReferenceLandmark, (g: SkinGeometry, skin: ResolvedSkin) => void> = {
  construction: (g, skin) => skin.hooks.drawConstructionSite(g, {
    x: 0, y: 0,
    l: { lane: 'reference', state: 'running', crew: REF_CREW, checkpoints: { visited: ['implement'], loopIteration: 1 } },
    k: 0, district: null, touchedDistricts: [], allRoads: [],
    progress: 0.58, activeStage: 1, totalStages: 2, activeMembers: [], isVerifier: true,
    loopIter: 1, isQuiet: false, camp: null, stepLabel: 'verify', jobTitle: 'Example work',
  }, referenceCompound(18000), 0),
  expedition: (g, skin) => skin.hooks.drawExpeditionTent(g, {
    x: 0, y: 0,
    e: { run: 'ref-run', title: 'Example run', step: 'verify', crew: REF_CREW },
  }, 0),
  station: (g, skin) => skin.hooks.drawStation(g, {
    x: 0, y: 0, seed: 2,
    group: { name: 'review', state: 'running', jobs: [{ id: '1', state: 'running' }] },
  }, townIdOf({ factory: 'reference' }), 0),
  meta: (g, skin) => skin.hooks.drawMetaTower(g, {
    townId: townIdOf({ factory: 'reference' }), f: { factory: 'control', kind: 'factory' }, pf: { factory: 'control', kind: 'factory' },
    x: 0, y: 0, depth: 2, targets: [], activeCrew: [], metaSeats: [],
    liveMode: true, epochMs: null, visible: true, on: true, failed: false,
    bounds: { x1: -1, y1: -1, x2: 1, y2: 1 },
  }, 0),
  courier: (g, skin) => skin.hooks.drawPipelineCourier(g, {
    id: 'reference', x: 0, y: 0, dx: 1, dy: 0, kind: 'pr', color: '#38bdf8', carry: 'wagon',
  }, 0),
  backlog: (g, skin) => layerDraw(pipelineLayer, skin.hooks.layers)(g, {
    townId: townIdOf({ factory: 'reference' }), kind: 'backlogDepot', primary: true,
    pipeline: { mainCi: 'passing', prYard: null, mergeGate: null, releaseBeacon: null, scrapyard: null,
      backlogDepot: { x: 0, y: 0, total: 4, readyCount: 1, items: [{ number: 23 }], tier: 1 } },
  }, 0),
  pr: (g, skin) => layerDraw(pipelineLayer, skin.hooks.layers)(g, {
    townId: townIdOf({ factory: 'reference' }), kind: 'prYard', primary: true,
    pipeline: { mainCi: 'passing', backlogDepot: null, mergeGate: null, releaseBeacon: null, scrapyard: null, prYard: {
      x: 0, y: 0, total: 1, overflow: 0, hasFailing: false, hasReady: true, hasChecking: false,
      bays: [{ number: 23, url: '', branch: 'example', ci: 'passing', slot: 0, bayState: 'ready', ribbonColor: null, stale: false }],
    } },
  }, 0),
};

export function drawReferenceLandmark(g: SkinGeometry, skin: ResolvedSkin, landmark: ReferenceLandmark) {
  LANDMARK_DRAWERS[landmark](g, skin);
}

const EMPTY_FLAGS = { contextHigh: false, rateLimited: false, retrying: false, stalled: false, needsInput: false };

function baseSignalPose(signal: ReferenceSignal): ResolvedAgentPose {
  const posture = signal === 'reading' ? 'reading' : signal === 'testing' ? 'testing' : 'thinking';
  return {
    x: 0, y: 0, targetX: 0.85, targetY: -0.25, onFile: false, posture, ribbonColor: null,
    flags: { ...EMPTY_FLAGS, needsInput: signal === 'needsInput', contextHigh: signal === 'contextHigh' },
  };
}

export function drawReferenceSignal(g: SkinGeometry, skin: ResolvedSkin, signal: ReferenceSignal) {
  const harness = harnessCatalog()[0]?.id || '';
  const hs = harnessMeta({ harness });
  const baseAgent = { id: 'reference', title: 'Example worker', harness, state: 'working', label: hs.name };
  const pose = baseSignalPose(signal);
  skin.hooks.drawExternalWorker(g, {
    x: signal === 'drone' ? -0.35 : 0, y: signal === 'drone' ? 0.15 : 0, townId: townIdOf({ factory: 'reference' }), seed: 5, hs, posture: pose.posture,
    motion: { walking: true, transit: false, dx: 1, dy: 0, stepPhase: 0, speedNorm: 0, faceX: 1, settle: 0 },
    a: baseAgent,
  }, 0);
  if (signal === 'drone') {
    drawLiveDrone(g._env, {
      id: 'ref-drone', parentId: 'reference', parentX: -0.35, parentY: 0.15, x: 0.35, y: -0.2,
      arcLift: 4, alpha: 1, phase: 'active', index: 0, compTownId: townIdOf({ factory: 'reference' }), action: 'read',
    }, skin.id, 0);
    return;
  }
  drawAgentOverlays(g._env, pose, 0, skin.id);
}

export function drawReferenceHarness(g: SkinGeometry, skin: ResolvedSkin, harness: string) {
  const hs = harnessMeta({ harness });
  skin.hooks.drawExternalWorker(g, { x: 0, y: 0, townId: townIdOf({ factory: 'reference' }), seed: 7, hs,
    motion: { walking: true, transit: false, dx: 1, dy: 0, stepPhase: 0, speedNorm: 0, faceX: 1, settle: 0 },
    a: { id: 'reference', title: 'Example worker', harness, state: 'working', label: hs.name },
  }, 0);
}
