/** Small typed specimens, isolated from the live map and its hit registry. */
import { townIdOf } from './repository-bindings.js';
import { buildDistrictSubBuildings } from './archetypes';
import type { District } from './layout/types';
import { townMaturity } from './math';
import type { Compound, RepoRoad } from './world-types';

export function referenceDistrict(name: string, loc = 18000): District {
  return {
    name, loc, files: 24, x: 0, y: 0, idx: 0, locAtT: loc, filesAtT: 24, commitsAtT: 12,
    fresh: false, road: [], roadGrade: 1,
    ...buildDistrictSubBuildings({ name, px: 0, py: 0, loc, fresh: false, children: [] }),
  };
}

export function referenceCompound(loc: number): Compound {
  const f = { factory: 'reference', kind: 'repo' as const, settlement: { totalLoc: loc, totalCommits: 12, stack: 'script' } };
  return {
    f, pf: f, townId: townIdOf({ factory: 'reference' }), appearanceSeed: 0, cx: 0, cy: 0, maturity: townMaturity(loc), archStyle: 'guildhall',
    snap: { founded: true, totalLoc: loc, totalCommits: 12, keptChanges: 0, folders: {} },
    liveMode: true, epochMs: null, isWorking: false, metaActive: false,
    ageDays: 0, vitality: 1, dormancy: 0, ruin: 0, outerR: 2, liveOuterR: 2,
    peakZ: 60, bounds: { x1: -2, y1: -2, x2: 2, y2: 2 }, approaches: [],
    districts: [], districtMap: new Map(), wildFlora: [], rubble: [], sites: [],
    hotDistricts: new Set(), secondaryScaffolds: [], camp: null, carts: [], barn: null,
    epics: [], yardStacks: [], yardCrates: [], yardExtra: 0, exps: [], expeditionCamps: [], extWorking: [], extBench: null, stations: [],
  };
}

export function referenceRoad(grade: number): RepoRoad {
  const kind = grade === 3 ? 'submodule' : 'reference';
  const comp = referenceCompound(18000);
  return {
    id: 'reference', r: { from: 'parent', to: 'child', kind, grade },
    fromTownId: townIdOf({ factory: 'reference' }), toTownId: townIdOf({ factory: 'reference' }), fromComp: comp, toComp: comp,
    pts: [[-1.2, 0.3], [0, 0], [1.2, -0.3]], mid: [0, 0],
    inBackbone: true, onGround: true, live: true, dormancy: 0, ruin: 0, grade, kind,
  };
}
