/** Pure per-compound placement helpers (plots, sites, camps, props, ruins, precomputed peakZ). */
import { type TownId } from '../repository-bindings.js';
import type { CrewMember, Lane, Workflow } from '../activity-types.js';
import type { Factory, Folder } from '../factory-types.js';
import type { Camp, CompoundContext, District, DistrictSlot, Position, Ruins, Seat, Site, SiteLayout } from './types.js';
import { buildLayoutBuildings as buildDistrictSubBuildings } from '../village-layouts/buildings';
import { agentColor, catColor, hairColor } from '../format.js';
import { GroundSpace, offset, STREET_SETBACK } from '../ground-space';
import { crewOf, prng, stageGroups, strSeed, townFootprintR, townMetrics, townWallR } from '../math.js';
import { isRepo } from '../selectors.js';
import { quiet } from '../time.js';

interface RuinOptions { factoryName: string; cx: number; cy: number; maturity: number; ruin: number; founded: boolean; districts: District[] }
interface CampOptions { rx: number; ry: number; compact: boolean; townId: TownId; pf: Factory; factoryName: string; laneRosters: { l: Lane; k: number; agents: { m: CrewMember; j: number }[]; faceAng?: number }[] }

// An unwalled hall can share a lane with its workshops. Gates need room for turning carts.
export function districtSetback(maturity: number, plots: number) {
  if (townWallR(maturity)) return STREET_SETBACK;
  // A few workshops can share a courtyard. Larger quarters need through-streets.
  return plots <= 4 ? 0.5 : 1.65;
}

/**
 * Half-width of the ground kept free along a highway's way into town, the spacing of the circles that keep it, and
 * how far out it is kept. Anything placed beside the corridor must clear a passing road (GAP 0.74 in ground-route),
 * even where it sits between two circles.
 */
const CORRIDOR_R = 0.95;
const CORRIDOR_STEP = 0.5;
const CORRIDOR_REACH = 16;

/** Keep the run toward each town this one trades with free, so its highway comes straight in and quarters line it. */
export function reserveHighwayCorridors(ground: GroundSpace, center: Position, coreR: number, bearings: number[] = []) {
  for (const angle of bearings) {
    for (let d = coreR + 0.6; d <= coreR + CORRIDOR_REACH; d += CORRIDOR_STEP) ground.reserve({ ...offset(center, angle, d), r: CORRIDOR_R });
  }
}

export function placeDistrictPlots(opts: { cx: number; cy: number; rawFolders: Folder[]; seedName: string; maturity?: number; previous?: DistrictSlot[]; highways?: number[] }) {
  const { cx, cy, rawFolders, seedName, maturity = 0.4 } = opts;
  const previous = new Map(opts.previous?.map(slot => [slot.fl.name, slot]));
  const ground = new GroundSpace();
  const coreR = townFootprintR(maturity);
  const access = districtSetback(maturity, rawFolders.length);
  const center = { x: cx, y: cy };
  ground.add({ ...center, r: coreR }, access);
  reserveHighwayCorridors(ground, center, coreR, opts.highways);
  const phase = (strSeed(seedName) % 628) / 100;
  // Claim established plots first when a snapshot adds or reorders folders.
  const folders = rawFolders.map((fl, idx) => ({ fl, idx, old: previous.get(fl.name) }));
  folders.sort((a, b) => Number(!!b.old) - Number(!!a.old));
  const hasMultiLevel = rawFolders.some(fl => (fl.children?.length ?? 0) >= 2);
  return folders.map(({ fl, idx, old }) => {
    const maxR = buildDistrictSubBuildings({ name: fl.name, px: 0, py: 0, loc: fl.loc || 0, files: fl.files, fresh: false, folderStack: fl.stack, children: fl.children, totalLoc: fl.loc, layout: fl.layout }).radius;
    const angle = phase + idx * 2.39996;
    const multiDistrict = (fl.children?.length ?? 0) >= 2;
    const plotAccess = multiDistrict ? access + 0.45 : hasMultiLevel ? access + 0.20 : access;
    const radialStep = hasMultiLevel ? 0.35 + Math.sqrt(idx + 1) * 0.28 : Math.sqrt(idx + 1) * 0.16;
    const preferred = offset(center, angle, coreR + maxR + plotAccess + radialStep);
    const at = old ? ground.add({ x: old.x, y: old.y, r: maxR }, plotAccess) : ground.place(preferred, maxR, angle, plotAccess);
    return { fl, idx, x: at.x, y: at.y, maxR };
  });
}

export function stationPlots(groups: Workflow[], center: number[], outerRadius: number, ground: GroundSpace) {
  const [cx, cy] = center;
  return groups.map((group, index) => {
    const angle = 0.8 + (Math.PI * 2 * index / groups.length);
    const { x, y } = ground.place(offset({ x: cx, y: cy }, angle, Math.max(4, outerRadius + 0.65)), 1.65, angle);
    return { group, x, y, seed: strSeed(group.name) };
  });
}

function foundryPeakZ(plinth: number, tall: number, maturity: number, isFactory: boolean) {
  const rH = Math.round(12 + maturity * 16);
  let peakZ = plinth + tall + rH + 14;
  if (maturity >= 0.78) {
    const kBase = plinth + tall + Math.round(rH * 0.65);
    const kH = Math.round(24 + (maturity - 0.78) * 34);
    if (maturity >= 1.35) peakZ = kBase + kH + Math.round(22 + (maturity - 1.35) * 26) + 24;
    else peakZ = kBase + kH + 22;
  }
  if (isFactory) {
    const stH1 = Math.round(40 + maturity * 32);
    peakZ = Math.max(peakZ, plinth + tall + 2 + stH1 + 10);
  }
  return peakZ;
}

function atelierPeakZ(plinth: number, tall: number, maturity: number) {
  const rH = Math.round(11 + maturity * 18);
  if (maturity >= 1.35) {
    const kH = Math.round(22 + (maturity - 0.78) * 30);
    const cH = Math.round(20 + (maturity - 1.35) * 24);
    return plinth + tall + rH + kH + cH + Math.round(30 + maturity * 12);
  }
  if (maturity >= 0.78) {
    return plinth + tall + rH + Math.round(22 + (maturity - 0.78) * 30) + Math.round(28 + maturity * 12);
  }
  if (maturity >= 0.42) return plinth + tall + rH + 28;
  return plinth + tall + Math.round(10 + maturity * 30) + 6;
}

function archivePeakZ(plinth: number, tall: number, maturity: number) {
  if (maturity < 0.24) return plinth + tall + Math.round(10 + maturity * 30) + 6;
  const rH = Math.round(11 + maturity * 14);
  const dBase = plinth + tall + Math.round(rH * 0.55);
  const drumH = maturity >= 0.78 ? Math.round(22 + (maturity - 0.78) * 28) : 9;
  const domeH = Math.round(14 + maturity * 20);
  if (maturity >= 1.35) {
    const cH = Math.round(18 + (maturity - 1.35) * 24);
    return dBase + drumH + cH + Math.round(domeH * 1.15) + 8;
  }
  return dBase + drumH + domeH + 8;
}

function citadelPeakZ(plinth: number, tall: number, maturity: number) {
  const keepH = maturity >= 0.78 ? Math.round(26 + (maturity - 0.78) * 36) : Math.round(6 + maturity * 12);
  const rH = Math.round(14 + maturity * 18);
  if (maturity >= 1.35) {
    const cH = Math.round(24 + (maturity - 1.35) * 28);
    return plinth + tall + 4 + keepH + cH + Math.round(24 + maturity * 14) + 8;
  }
  return plinth + tall + 4 + keepH + rH + 8;
}

function guildhallPeakZ(plinth: number, tall: number, maturity: number) {
  const roofH = Math.round(10 + maturity * 30);
  if (maturity < 0.78) return plinth + tall + roofH + 6;
  const keepBase = plinth + tall + Math.round(roofH * 0.42);
  const keepH = Math.round(26 + (maturity - 0.78) * 36);
  if (maturity >= 1.35) {
    const cH = Math.round(24 + (maturity - 1.35) * 28);
    return keepBase + keepH + cH + Math.round(26 + maturity * 14) + 6;
  }
  return keepBase + keepH + Math.round(24 + maturity * 14) + 6;
}

const STYLE_PEAK_Z: Record<string, typeof foundryPeakZ> = {
  foundry: foundryPeakZ,
  atelier: atelierPeakZ,
  archive: archivePeakZ,
  citadel: citadelPeakZ,
  guildhall: guildhallPeakZ,
};

/** Pure precomputation of Town Center peakZ (replaces render-time comp.peakZ mutation). */
export function computeTownPeakZ(opts: { f: Factory; maturity: number; archStyle: string; ruin?: number; founded?: boolean }) {
  const { f, maturity, archStyle, ruin = 0, founded = true } = opts;
  if (!founded || f.error) return 42;
  const plinth = maturity >= 0.24 ? Math.round(3 + maturity * 10) : 0;
  const tall = townMetrics(maturity).tall;
  let peakZ;
  if (ruin >= 0.72) {
    peakZ = maturity >= 0.78
      ? plinth + tall + Math.round(18 + Math.min(0.8, maturity - 0.78) * 26) + 18
      : plinth + tall + 22;
  } else {
    const fn = STYLE_PEAK_Z[archStyle] || guildhallPeakZ;
    peakZ = fn(plinth, tall, maturity, !isRepo(f));
  }
  if (maturity >= 0.42) {
    const towerBonus = (maturity >= 0.58 ? 22 : 20) + Math.round(maturity * 22) + 16 + Math.round(maturity * 9);
    peakZ = Math.max(peakZ, plinth + tall + towerBonus);
  }
  return peakZ;
}

export function campRadius(seats: number) {
  return 1.48 + Math.floor(Math.max(0, seats - 1) / 6) * 0.72;
}

export function makeCamp(opts: CampOptions) {
  const { rx, ry, laneRosters, compact, townId, pf, factoryName } = opts;
  const multiLane = laneRosters.length > 1;
  const benches: Camp['benches'] = [];
  const seats: Seat[] = [];
  laneRosters.forEach((entry, li) => {
    const bPts: number[][] = [];
    entry.agents.forEach(({ m, j }, idx) => {
      // Allocate consecutive seats across all lanes, with a new bench each half turn.
      const seat = seats.length;
      const row = Math.floor(seat / 6);
      const ang = (entry.faceAng ?? 0.65) + ((seat % 6) - 2.5) * 0.50;
      const rad = 1.12 + row * 0.72;
      const seatX = rx + Math.cos(ang) * rad;
      const seatY = ry + Math.sin(ang) * rad;
      if (idx && seat % 6 === 0) benches.push({ pts: bPts.splice(0), stone: false });
      bPts.push([seatX, seatY]);
      seats.push({
        x: seatX, y: seatY, ang, townId, k: entry.k, j, l: entry.l, m, multiLane: (pf.lanes || []).length > 1,
        laneIdle: entry.l.state !== 'running', color: agentColor(m, false),
        hair: hairColor(m.step), seed: strSeed(`${factoryName}:${entry.k}:${m.step}`) % 100,
      });
    });
    benches.push({ pts: bPts, stone: false });
  });
  return { x: rx, y: ry, benches, seats, road: [] as number[][], compact, lit: laneRosters.some(e => e.agents.some(({ m }) => !m.active)) };
}

function touchedDistrictNames(l: Lane, activeMembers: CrewMember[], districtMap: Map<string, District>) {
  const names: string[] = [];
  for (const n of l.diff?.folders || []) {
    if (districtMap.has(n) && !names.includes(n)) names.push(n);
  }
  const logFolder = activeMembers.map(m => m.folder).find(Boolean);
  if (!names.length && logFolder && districtMap.has(logFolder)) names.push(logFolder);
  return names;
}

function sitePlacement(target: District | null, ctx: CompoundContext, districtSiteCounts: Map<string, number>) {
  const { cx, cy } = ctx;
  const center = target || { x: cx, y: cy };
  const key = target?.name || '';
  const dup = districtSiteCounts.get(key) || 0;
  districtSiteCounts.set(key, dup + 1);
  const angle = (target ? Math.atan2(target.y - cy, target.x - cx) : 0.45) + dup * 1.4;
  const spot = offset(center, angle, (target?.radius ?? ctx.coreR) + 2.2);
  return ctx.ground.place(spot, 1.55, angle, STREET_SETBACK);
}

function buildRunningSite(l: Lane, k: number, ctx: CompoundContext, acc: SiteLayout) {
  const members = crewOf(l);
  const groups = stageGroups(members);
  const activeMembers = members.filter(m => m.active);
  const activeStage = activeMembers.length ? Math.max(...activeMembers.map(m => m.stage ?? 0)) : 0;
  const progress = Math.max(0.1, Math.min(0.96, (activeStage + 0.55) / Math.max(1, groups.length)));
  const touchedNames = touchedDistrictNames(l, activeMembers, ctx.districtMap);
  touchedNames.forEach(n => acc.hotDistricts.add(n));
  const touchedDistricts = touchedNames.map(n => ctx.districtMap.get(n)!);
  const target = touchedDistricts[0] || null;
  const { x: sx, y: sy } = sitePlacement(target, ctx, acc.districtSiteCounts);
  touchedDistricts.slice(1).forEach((secD, si) => {
    const a = Math.atan2(secD.y - ctx.cy, secD.x - ctx.cx) + 0.6 + si * 0.3;
    const at = ctx.ground.place(offset(secD, a, secD.radius + 0.9), 0.58, a, STREET_SETBACK);
    acc.secondaryScaffolds.push({ townId: ctx.townId, k, district: secD, x: at.x, y: at.y });
  });
  const allRoads: number[][][] = [];
  const site = {
    l, k, x: sx, y: sy, district: target, touchedDistricts, allRoads, progress, activeStage,
    totalStages: Math.max(1, groups.length), activeMembers,
    isVerifier: activeMembers.some(m => m.graphKind === 'verifier' || m.parallel),
    loopIter: l.checkpoints?.loopIteration || 0,
    isQuiet: ctx.liveMode && activeMembers.some(m => quiet(m, ctx.refNow) > 0),
    camp: null,
    stepLabel: activeMembers.map(m => m.step).join(' + ') || l.step || 'running',
    jobTitle: l.job?.title || l.title || `Lane ${l.lane}`,
  };
  acc.sites.push(site);

}

function attachSiteCamps(sites: Site[], ctx: CompoundContext) {

  for (const site of sites) {
    const agents = crewOf(site.l).map((m, j) => ({ m, j })).filter(({ m }) => m.kind !== 'script' && !m.active);
    if (!agents.length) continue;
    const outAng = Math.atan2(site.y - ctx.cy, site.x - ctx.cx);
    const r = campRadius(agents.length);
    const { x: rx, y: ry } = ctx.ground.place(offset(site, outAng, 1.9 + r), r, outAng, STREET_SETBACK);
    const faceAng = Math.atan2(ry - site.y, rx - site.x);
    const sc = makeCamp({ rx, ry, laneRosters: [{ l: site.l, k: site.k, agents, faceAng }], compact: true, townId: ctx.townId, pf: ctx.pf, factoryName: ctx.f.factory });
    site.camp = sc;

  }
}

export function buildCompoundSites(ctx: CompoundContext) {
  const acc: SiteLayout = { sites: [], hotDistricts: new Set(), secondaryScaffolds: [], districtSiteCounts: new Map() };
  if (ctx.f.error || !ctx.snap.founded) return acc;
  (ctx.pf.lanes || []).forEach((l, k) => { if (l.state === 'running') buildRunningSite(l, k, ctx, acc); });
  attachSiteCamps(acc.sites, ctx);
  if (ctx.liveMode && isRepo(ctx.f) && ctx.f.diff?.folders && ctx.dormancy < 0.65) {
    ctx.f.diff.folders.forEach(n => { if (ctx.districtMap.has(n)) acc.hotDistricts.add(n); });
  }
  return acc;
}

export function buildIdleCamp(ctx: CompoundContext) {
  if (ctx.f.error || !ctx.snap.founded) return null;
  const idleRosters = (ctx.pf.lanes || []).map((l, k) => ({
    l, k,
    agents: l.state !== 'running' ? crewOf(l).map((m, j) => ({ m, j })).filter(({ m }) => m.kind !== 'script') : [],
  })).filter(entry => entry.agents.length > 0);
  if (!idleRosters.length) return null;
  const r = campRadius(idleRosters.reduce((n, roster) => n + roster.agents.length, 0));
  const { x: rx, y: ry } = ctx.ground.place(offset({ x: ctx.cx, y: ctx.cy }, 0.72, ctx.coreR + r + 0.5), r, 0.72, STREET_SETBACK);
  const camp = makeCamp({ rx, ry, laneRosters: idleRosters, compact: false, townId: ctx.townId, pf: ctx.pf, factoryName: ctx.f.factory });
  return camp;
}

function buildQueueItems(ctx: CompoundContext, yardOff: number, outerR: number) {
  const { cx, cy, coreR, pf, snap, ground } = ctx;
  const waiting = snap.founded ? (pf.waiting || []) : [];
  const carts = waiting.slice(0, 4).map((w, n) => ({
    ...w, n, ...ground.place({ x: cx + yardOff + 0.2 + n * 0.95, y: cy - 1.5 }, 0.44),
  }));
  const barn = waiting.length > 4 ? { ...ground.place({ x: cx + yardOff + 4.8, y: cy - 1.5 }, 0.86), extra: waiting.length - 4, total: waiting.length } : null;
  const epics = snap.founded ? (pf.epics || []).slice(0, 3).map((ep, idx) => {
    const angle = -0.58 + idx * 0.34;
    const { x: ex, y: ey } = ground.place(offset({ x: cx, y: cy }, angle, Math.max(coreR + 1.8, outerR * 0.8)), 1.45, angle);
    return { ...ep, x: ex, y: ey };
  }) : [];
  return { carts, barn, epics };
}

function buildYardStacks(ctx: CompoundContext, yardOff: number) {
  const { cx, cy, pf, snap, ground } = ctx;
  const cats = snap.founded ? (pf.categories || []) : [];
  const hist = snap.founded ? (pf.history || []) : [];
  const useStacks = cats.length >= 2;
  const yardStacks = useStacks
    ? cats.slice(0, 6).map((c, idx) => ({ ...c, idx, color: catColor(c.name, cats), ...ground.place({ x: cx - yardOff - (idx % 3) * 1.15, y: cy + yardOff - 0.15 + Math.floor(idx / 3) * 1.15 }, 0.52) }))
    : [];
  const yardCrates = useStacks
    ? []
    : hist.slice(0, 10).map((h, n) => ({ h, n, ...ground.place({ x: cx - (yardOff - 0.4) - (n % 5) * 0.7, y: cy + yardOff - 0.05 + Math.floor(n / 5) * 0.7 }, 0.33) }));
  const remaining = useStacks ? cats.length - yardStacks.length : (pf.historyTotal || hist.length) - yardCrates.length;
  return { yardStacks, yardCrates, yardExtra: Math.max(0, remaining) };
}

export function buildYardAndQueue(ctx: CompoundContext, outerR: number) {
  const yardOff = Math.max(2.3, ctx.coreR - 0.15);
  return { ...buildQueueItems(ctx, yardOff, outerR), ...buildYardStacks(ctx, yardOff) };
}

function pickFloraKind(pick: number) {
  if (pick < 0.30) return 'bush';
  if (pick < 0.62) return 'sapling';
  return pick < 0.84 ? 'pine' : 'snag';
}

function scatterDistrictRuins(districts: District[], ruin: number, rnd: () => number, out: Ruins) {
  for (const dist of districts) {
    if (rnd() < ruin * 0.92) {
      const a1 = rnd() * Math.PI * 2;
      const r1 = dist.radius * (0.65 + rnd() * 0.6);
      const kind = rnd() < 0.45 ? 'sapling' : (rnd() < 0.6 ? 'pine' : 'snag');
      out.wildFlora.push({ x: dist.x + Math.cos(a1) * r1, y: dist.y + Math.sin(a1) * r1, kind, scale: 0.6 + rnd() * 0.42, seed: Math.floor(rnd() * 999) });
    }
    if (ruin >= 0.45 && rnd() < ruin) {
      const a2 = rnd() * Math.PI * 2;
      const r2 = dist.radius * (0.45 + rnd() * 0.45);
      out.rubble.push({ x: dist.x + Math.cos(a2) * r2, y: dist.y + Math.sin(a2) * r2, s: 0.08 + rnd() * 0.09, h: 1.8 + rnd() * 2.2, tone: '#bebcb3' });
    }
  }
}

export function buildRuinDetails(opts: RuinOptions) {
  const { factoryName, cx, cy, maturity, ruin, founded, districts } = opts;
  const out: Ruins = { wildFlora: [], rubble: [] };
  if (!founded || ruin < 0.25) return out;
  const rnd = prng(strSeed(factoryName + ':ruin-flora'));
  const { rx: baseRx, wallR: wallRad } = townMetrics(maturity);
  const tcRad = baseRx + 0.35;
  const floraCount = Math.round(6 + ruin * 22);
  for (let i = 0; i < floraCount; i++) {
    const ang = rnd() * Math.PI * 2;
    const innerCourt = wallRad > tcRad + 0.65 && i % 3 === 0;
    const rad = innerCourt
      ? tcRad + 0.15 + rnd() * (wallRad - tcRad - 0.5)
      : Math.max(tcRad, wallRad + 0.45) + 0.2 + rnd() * (2.2 + Math.min(2.4, maturity * 1.4));
    out.wildFlora.push({
      x: cx + Math.cos(ang) * rad, y: cy + Math.sin(ang) * rad,
      kind: pickFloraKind(rnd()), scale: 0.68 + rnd() * (0.45 + ruin * 0.28), seed: Math.floor(rnd() * 999),
    });
  }
  const rubCount = Math.round(5 + ruin * 12);
  for (let i = 0; i < rubCount; i++) {
    const ang = rnd() * Math.PI * 2;
    const rad = (wallRad > 0 && i % 2 === 0 ? wallRad + 0.25 : tcRad + 0.1) + rnd() * 1.1;
    out.rubble.push({ x: cx + Math.cos(ang) * rad, y: cy + Math.sin(ang) * rad, s: 0.10 + rnd() * 0.11, h: 2.0 + rnd() * 3.0, tone: rnd() > 0.45 ? '#c8c4b8' : '#a4a298' });
  }
  scatterDistrictRuins(districts, ruin, rnd, out);
  return out;
}

export function buildCompoundExtras(ctx: CompoundContext, outerR: number, ruinOpts: RuinOptions) {
  return {
    yard: buildYardAndQueue(ctx, outerR),
    camp: buildIdleCamp(ctx),
    ...buildRuinDetails(ruinOpts),
  };
}
