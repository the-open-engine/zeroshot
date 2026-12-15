/** Lasting district ground, shared by grouped towns and detached run sites. */
import { hasLiveOverlay } from '../village-layouts/tree';
import { parseTsMs } from '../time';
import { factoryById, type TownId } from '../repository-bindings';
import type { AppState, FreeRepo, StaticLayout, StaticSlot } from '../world-types';
import type { Factory } from '../factory-types';
import type { District, DistrictSlot, FactoryFrame } from './types';
import { buildLayoutBuildings as buildDistrictSubBuildings } from '../village-layouts/buildings';
import { layoutFrame, layoutWork, layoutFactoryAt } from '../village-layouts/projection';
import { settlementStyle } from '../archetypes';
import { GroundSpace, STREET_SETBACK } from '../ground-space';
import { districtSetback, placeDistrictPlots } from './compound';
import { townCoreR, townMaturity } from '../math';
import { ruinFromDormancy, settlementAgeDays, vitalityFromDays } from '../selectors';
import { factoryStateAt, projectFactoryAt } from '../projection';

interface TerrainEnv { state: AppState; epochMs: number | null; nowMs: number; stLayout: StaticLayout; ground: GroundSpace }
function reserveDistrict(ground: GroundSpace, sl: DistrictSlot, built: ReturnType<typeof buildDistrictSubBuildings>, access: number) {
  const at = ground.place(sl, built.radius, sl.idx * 2.4, access);
  const dx = at.x - sl.x, dy = at.y - sl.y;
  const subs = dx === 0 && dy === 0 ? built.subs : built.subs.map(sub => ({ ...sub, x: sub.x + dx, y: sub.y + dy }));
  return { at, subs };
}

function buildDistrictsForCompound(base: StaticSlot, snap: FactoryFrame, archStyle: string, ground: GroundSpace, opts: { access: number; epoch: number }) {
  const districts = [];
  const districtMap = new Map<string, District>();
  for (const sl of base.allSlots) {
    const ds = snap.folders[sl.fl.name];
    if (!ds) continue;
    // A sample already measures each child independently. Only legacy snapshots
    // need the parent ratio, and a point before the first split has no children.
    const history = opts.epoch === Infinity ? undefined : sl.fl.childHistory;
    const children = history ? history.findLast(sample => sample.total <= snap.totalCommits)?.children ?? [] : sl.fl.children;
    const built = buildDistrictSubBuildings({
      name: sl.fl.name, px: sl.x, py: sl.y, loc: ds.loc, files: ds.files, fresh: ds.fresh, folderStack: sl.fl.stack, townStyle: archStyle,
      children, totalLoc: history ? undefined : sl.fl.loc, layout: sl.fl.layout, epoch: opts.epoch,
    });
    const { at, subs } = reserveDistrict(ground, sl, built, opts.access);
    const d = {
      ...sl.fl, children, layout: built.layout, idx: sl.idx, x: at.x, y: at.y, locAtT: ds.loc, commitsAtT: ds.commits, filesAtT: ds.files, fresh: ds.fresh,
      subs, weight: built.weight, masonry: built.masonry, arch: built.arch, radius: built.radius,
      road: [] as number[][], roadGrade: ds.loc >= 65000 ? 2 : ds.loc >= 8000 ? 1 : 0,
    };
    districts.push(d);
    districtMap.set(d.name, d);
  }
  return { districts, districtMap };
}

/** How far from the hall `parts` reach: every folder plot the town will fill (stations), or what stands today. */
export function reach(cx: number, cy: number, coreR: number, parts: Array<{ x: number; y: number; r: number }>) {
  return parts.reduce((r, p) => Math.max(r, Math.hypot(p.x - cx, p.y - cy) + p.r), Math.max(2.2, coreR));
}

/** What a town is at `epochMs`: whether it is founded, its size, and its folders as the active village layout groups them. */
export function townFrameAt(f: Factory, epochMs: number | null): FactoryFrame {
  return layoutFrame(f, factoryStateAt(f, epochMs), epochMs);
}

export function compoundTerrain(townId: TownId, env: TerrainEnv) {
  const raw = factoryById(env.state.factories, townId);
  // Replay opens at the snapshot time. Use the measured checkout there,
  // without promoting earlier frames or changing the activity clock to Live.
  const snapshotAt = parseTsMs(env.state.lastAt);
  const atSnapshot = env.epochMs !== null && snapshotAt !== null && env.epochMs >= snapshotAt;
  const layoutEpoch = atSnapshot && raw.layoutTree && !raw.diff && !hasLiveOverlay(raw.layoutTree.tiles)
    ? null : env.epochMs;
  const f = layoutFactoryAt(raw, layoutEpoch);
  const pf = layoutWork(projectFactoryAt(raw, env.epochMs));
  const base = env.stLayout.slotsByTown.get(townId)!;
  const { cx, cy } = base;
  const snap = layoutFrame(f, factoryStateAt(f, env.epochMs), layoutEpoch);
  const maturity = townMaturity(snap.totalLoc);
  const coreR = townCoreR(maturity);
  const archStyle = settlementStyle(f);
  const ageDays = snap.founded ? settlementAgeDays(env.state, f, env.epochMs, env.nowMs) : null;
  const vitality = vitalityFromDays(ageDays);
  const dormancy = 1 - vitality;
  const ruin = ruinFromDormancy(dormancy);
  const { districts, districtMap } = buildDistrictsForCompound(base, snap, archStyle, env.ground, { access: districtSetback(maturity, base.allSlots.length), epoch: layoutEpoch ?? Infinity });
  const liveOuterR = reach(cx, cy, coreR, base.allSlots.map(sl => ({ x: sl.x, y: sl.y, r: sl.maxR })));
  return { f, pf, base, cx, cy, snap, maturity, coreR, archStyle, ageDays, vitality, dormancy, ruin, districts, districtMap, liveOuterR };
}

export function buildFreeDistricts({ folders = [], name, settlement }: FreeRepo, { cx, cy }: { cx: number; cy: number }, ground: GroundSpace) {
    const placed = placeDistrictPlots({ cx, cy, rawFolders: folders.slice(0, 6), seedName: name });
    const freeStyle = settlementStyle({ settlement });
    return placed.map(sl => {
      const built = buildDistrictSubBuildings({
        name: sl.fl.name, px: sl.x, py: sl.y, loc: sl.fl.loc || 0, files: sl.fl.files, fresh: (sl.fl.commits7d || 0) > 0, folderStack: sl.fl.stack, townStyle: freeStyle, children: sl.fl.children, totalLoc: sl.fl.loc,
      });
      const { at, subs } = reserveDistrict(ground, sl, built, STREET_SETBACK);
      return {
        ...sl.fl, idx: sl.idx, x: at.x, y: at.y, locAtT: sl.fl.loc || 0, commitsAtT: sl.fl.commits || 0,
        filesAtT: sl.fl.files || 5, fresh: (sl.fl.commits7d || 0) > 0, ...built, subs,
        road: [] as number[][], roadGrade: 0,
      };
    });
}

export { layoutState, layoutAgent, layoutRun } from '../village-layouts/projection';
