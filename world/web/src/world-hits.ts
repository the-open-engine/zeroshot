import { factoryLabel, factoryTargetLabels } from './factory-types.js';
import { grouping, baseName } from './village-grouping.js';
/** Single source of truth for world hitbox registration across World and custom themes. */
import { type TownId } from './repository-bindings.js';
import type { Seat, Site } from './layout/types.js';
import type { Compound, MetaTower, RenderEnv, World } from './world-types.js';
import { liveAgentPose } from './agent-motion';
import { crewMotionKey, liveCrewPose } from './crew-motion';
import { cleanActionText, fmtLoc, fmtNum, harnessMeta, short, workflowName } from './format.js';
import { toScreen } from './iso-primitives.js';
import { crewOf, townApexZ, townCoreR } from './math.js';
import { resolveCompoundAgentPoses } from './render-agent-choreography';
import { siteBuilders } from './site-builders';
import { isRealMultiBuildingDistrict } from './village-model.js';
import { overall } from './selectors.js';
import { ago, fmtAgeDays, quiet, since } from './time.js';
import { viewRefNow } from './timeline-state.js';
import { centralCutaway, centralProfilesFor } from './layers/profiles/central';

function addExpeditionHit(env: RenderEnv, item: Compound['exps'][number]) {
  const { cam, hits } = env;
  const [ex, ey] = toScreen(cam, item.x, item.y, 12);
  hits.addPoint({ x: ex, y: ey, r: 25 * cam.scale, kind: 'expedition', exp: item.e, label: short(item.e.title, 40), sub: 'standalone run · ' + (item.e.step || 'running') });
}

function addRestingSeatHit(env: RenderEnv, seat: Seat, refNow: number, factoryName?: string) {
  if (!seat || seat.m?.active) return;
  const { cam, hits, state } = env;
  const { townId, k, j, l, m, multiLane, laneIdle } = seat;
  const at = (factoryName ? liveCrewPose(state, crewMotionKey(factoryName, l.lane, m.step)) : undefined) ?? seat;
  const [hsx, hsy] = toScreen(cam, at.x, at.y, 8);
  const role = m.model || (m.kind === 'script' ? 'script' : null);
  const sub = [laneIdle ? 'resting' : 'waiting for turn', role, m.lastSeen ? 'last ' + ago(m.lastSeen, refNow) : null].filter(Boolean).join(' · ');
  hits.addPoint({ x: hsx, y: hsy, r: 13 * cam.scale, kind: 'worker', townId, k, j, step: m.step, label: m.step + (multiLane ? ` · Lane ${l.lane}` : ''), sub });
}

function addSiteBuilderHits(env: RenderEnv, site: Site, comp: Compound, refNow: number) {
  const { cam, hits, state } = env;
  const { loopIter, l, k } = site;
  const allCrew = crewOf(l);
  const multiLane = (comp.f.lanes || []).length > 1;
  siteBuilders(site).forEach(({ member: bm, x, y }) => {
    const at = liveCrewPose(state, crewMotionKey(comp.f.factory, l.lane, bm.step)) ?? { x, y };
    const [wsx, wsy] = toScreen(cam, at.x, at.y, 10);
    const j = allCrew.indexOf(bm);
    const qm = quiet(bm, refNow);
    const status = qm ? `quiet ${qm}m` : (bm.started ? 'working ' + since(bm.started, refNow) : 'working');
    const wSub = [status, bm.model || (bm.kind === 'script' ? 'script' : null), loopIter >= 2 ? `↻${loopIter}` : null].filter(Boolean).join(' · ');
    hits.addPoint({ x: wsx, y: wsy, r: 14 * cam.scale, kind: 'worker', townId: comp.townId, k, j: j >= 0 ? j : 0, step: bm.step, label: bm.step + (multiLane ? ` · Lane ${l.lane}` : ''), sub: wSub });
  });
}

function addSiteHits(env: RenderEnv, site: Site, comp: Compound, refNow: number) {
  const { cam, hits } = env;
  const { x, y, loopIter, l, k, stepLabel, jobTitle } = site;
  addSiteBuilderHits(env, site, comp, refNow);
  const [hsx, hsy] = toScreen(cam, x, y, 16);
  const dirs = site.touchedDistricts.map(d => d.name + '/').join(', ');
  hits.addPoint({ x: hsx, y: hsy, r: 28 * cam.scale, kind: 'site', townId: comp.townId, k, label: `Lane ${l.lane} · ${stepLabel}${loopIter >= 2 ? ' ↻' + loopIter : ''}`, sub: short(jobTitle, 46) + (dirs ? ` (${dirs})` : '') });
}

function addQueueAndYardHits(env: RenderEnv, comp: Compound) {
  const { cam, hits } = env;
  const { townId } = comp;
  for (const cart of comp.carts) {
    const [cx0, cy0] = toScreen(cam, cart.x, cart.y, 8);
    hits.addPoint({ x: cx0, y: cy0, r: 16 * cam.scale, kind: 'wait', townId, n: cart.n, label: '#' + cart.number + (cart.priority ? ' · ' + cart.priority.toUpperCase() : ''), sub: short(cart.title, 48) });
  }
  if (comp.barn) {
    const [bx, by] = toScreen(cam, comp.barn.x, comp.barn.y, 12);
    hits.addPoint({ x: bx, y: by, r: 22 * cam.scale, kind: 'queue', townId, label: 'Waiting queue (' + comp.barn.total + ')', sub: '' });
  }
  for (const st of comp.yardStacks) {
    const layers = Math.max(1, Math.min(5, Math.ceil(Math.log2(st.total + 1))));
    const [sx, sy] = toScreen(cam, st.x, st.y, (2.5 + layers * 5 + 2.3) * 0.6);
    hits.addPoint({ x: sx, y: sy, r: 19 * cam.scale, kind: 'category', townId, category: st.name, label: `${st.name} (${st.total})`, sub: `${st.delivered} delivered · ${st.bad} bad` });
  }
  for (const item of comp.yardCrates) {
    const [kx, ky] = toScreen(cam, item.x, item.y, 6);
    hits.addPoint({ x: kx, y: ky, r: 13 * cam.scale, kind: 'done', townId, n: item.n, label: item.h.status || 'job', sub: short(item.h.title, 48) });
  }
}

function addSpecialPropHits(env: RenderEnv, comp: Compound) {
  const { cam, hits } = env;
  const { townId } = comp;
  for (const ep of comp.epics) {
    const [ex, ey] = toScreen(cam, ep.x, ep.y, 20);
    hits.addPoint({ x: ex, y: ey, r: 24 * cam.scale, kind: 'epic', townId, epic: ep, label: 'Epic #' + ep.number, sub: short(ep.title, 48) });
  }
  for (const st of comp.stations) {
    const [sx, sy] = toScreen(cam, st.x, st.y, 20);
    hits.addPoint({ x: sx, y: sy, r: 26 * cam.scale, kind: 'operation', townId, name: st.group.name, label: workflowName(st.group.name), sub: st.group.state });
  }
  for (const item of comp.expeditionCamps) addExpeditionHit(env, item);
}

function workingAgentSubtitle(item: Compound['extWorking'][number], posture: string) {
  const hs = harnessMeta(item.a);
  const loc = item.a.file ? baseName(item.a.file) : item.a.folder ? item.a.folder + '/' : null;
  const act = item.a.action ? short(cleanActionText({ text: item.a.action }), 32) : null;
  return [`${hs.name} · ${posture}`, loc, act].filter(Boolean).join(' · ');
}

function addWorkingExternalHits(env: RenderEnv, comp: Compound) {
  const { cam, hits, state } = env;
  const frame = state.villageFrames?.get(comp.townId);
  for (const { item, pose } of resolveCompoundAgentPoses(comp, frame)) {
    const live = liveAgentPose(state, item.a.id);
    const [ex, ey] = toScreen(cam, live?.x ?? pose.x, live?.y ?? pose.y, 10);
    hits.addPoint({ x: ex, y: ey, r: 17 * cam.scale, kind: 'external', agentId: item.a.id, townId: item.townId, label: short(item.a.title, 44), sub: workingAgentSubtitle(item, pose.posture) });
  }
}

function addCompoundExternalHits(env: RenderEnv, comp: Compound, refNow: number) {
  addWorkingExternalHits(env, comp);
  const { cam, hits, state } = env;
  for (const seat of comp.extBench?.seats || []) {
    const hs = harnessMeta(seat.a);
    const live = liveAgentPose(state, seat.a.id);
    const [ex, ey] = toScreen(cam, live?.x ?? seat.x, live?.y ?? seat.y, 8);
    const sub = [hs.name + ' · idle', seat.a.model || null, seat.a.lastActive ? 'last ' + ago(seat.a.lastActive, refNow) : null].filter(Boolean).join(' · ');
    hits.addPoint({ x: ex, y: ey, r: 13 * cam.scale, kind: 'external', agentId: seat.a.id, townId: seat.townId, label: short(seat.a.title, 44), sub });
  }
}

const TOWN_HIT_SCALE = 0.72;

function folderFilesSub(count: number) {
  return `${fmtNum(count)} ${count === 1 ? 'file' : 'files'}`;
}

function subModuleSub(mod: { files?: number; loc?: number }) {
  return [mod.files ? folderFilesSub(mod.files) : null, mod.loc ? `${fmtLoc(mod.loc)} lines` : null].filter(Boolean).join(' · ');
}

function hasDistrictCutaway(
  vFrame: NonNullable<RenderEnv['state']['villageFrames']> extends Map<TownId, infer F> ? F | undefined : never,
  dirName: string,
) {
  if (!vFrame?.buildingCutaways?.size) return false;
  const prefix = `${dirName}:`;
  for (const [key, cut] of vFrame.buildingCutaways) {
    if (key.startsWith(prefix) && cut >= 0.45) return true;
  }
  return false;
}

function hasBuildingMarkers(
  vFrame: NonNullable<RenderEnv['state']['villageFrames']> extends Map<TownId, infer F> ? F | undefined : never,
  dirName: string,
) {
  if (!vFrame?.nodes.length) return false;
  return vFrame.nodes.some(
    n => n.alpha >= 0.35 && n.interior?.style === 'building' && grouping.contains(dirName, n.path),
  );
}

function skipDistrictHit(
  vFrame: NonNullable<RenderEnv['state']['villageFrames']> extends Map<TownId, infer F> ? F | undefined : never,
  d: Compound['districts'][number],
  scale: number,
) {
  if ((vFrame?.districtUnfold.get(d.name) || 0) >= 0.55) return true;
  if (hasDistrictCutaway(vFrame, d.name)) return true;
  return scale >= 1.25 && isRealMultiBuildingDistrict(d) && hasBuildingMarkers(vFrame, d.name);
}

function districtSubMeta(
  d: Compound['districts'][number],
  s: Compound['districts'][number]['subs'][number],
  showSubModule: boolean,
  dirSub: string,
) {
  const mod = showSubModule && s.module?.path && s.module.path !== d.name ? s.module : undefined;
  return {
    wardPath: mod?.path,
    label: mod ? `${mod.path}/` : `${d.name}/`,
    sub: mod ? (subModuleSub(mod) || dirSub) : dirSub,
  };
}

function buildingWorldRect(s: Compound['districts'][number]['subs'][number], baseZ: number) {
  const topZ = s.peakZ || (baseZ + s.tall + s.roofH);
  return { x0: s.x - s.rx, y0: s.y - s.ry, x1: s.x + s.rx, y1: s.y + s.ry, z: 0, topZ };
}

function addDistrictHits(env: RenderEnv, townId: TownId, d: Compound['districts'][number]) {
  const { cam, hits } = env;
  const atTownZoom = cam.scale >= TOWN_HIT_SCALE;
  const showSubModule = atTownZoom && isRealMultiBuildingDistrict(d);
  const dirSub = folderFilesSub(d.filesAtT);
  for (const s of d.subs) {
    const baseZ = s.masonry >= 0.45 ? 3 : 0;
    const [dsx, dsy] = toScreen(cam, s.x, s.y, baseZ + s.tall * 0.55);
    const base = 16 + Math.hypot(s.rx, s.ry) * 26;
    const r = (s.isMain ? Math.max(base, 20 + Math.min(d.radius, 2.2) * 10) : base) * cam.scale;
    const meta = districtSubMeta(d, s, showSubModule, dirSub);
    const worldRect = atTownZoom ? buildingWorldRect(s, baseZ) : undefined;
    const hit = { x: dsx, y: dsy, r, worldRect, townId, ...meta };
    if (s.layoutUnit?.ward) hits.addPoint({ ...hit, kind: 'ward', wardId: s.layoutUnit?.ward.id, wardPath: s.layoutUnit?.ward.path, wardObj: s.layoutUnit?.ward });
    else if (s.layoutUnit?.lot) hits.addPoint({ ...hit, kind: 'file', filePath: s.layoutUnit?.lot.path, lot: s.layoutUnit?.lot, label: s.module?.label });
    else hits.addPoint({ ...hit, kind: 'folder', folder: d });
  }
}

function townMinHitRadius(scale: number) {
  if (scale >= 0.55) return 24;
  return 10 + Math.max(0, Math.min(1, (scale - 0.1) / 0.45)) * 14;
}

function addCompoundHits(env: RenderEnv, comp: Compound, refNow: number) {
  const { cam, hits, state } = env;
  const { townId, f, cx, cy, maturity } = comp;
  const hallCut = centralCutaway(cam, comp);
  if (hallCut < 0.5) {
    const [hsx, hsy] = toScreen(cam, cx, cy, Math.round((comp.peakZ || townApexZ(maturity)) * 0.42));
    const ageStr = fmtAgeDays(comp.ageDays);
    const hostedCount = centralProfilesFor(comp).length;
    const subParts = [overall(state, f, comp.epochMs)[0], hostedCount ? `${hostedCount} ${hostedCount === 1 ? 'factory' : 'factories'} inside` : null, ageStr ? `last commit ${ageStr}` : null];
    hits.addPoint({ x: hsx, y: hsy, r: Math.max(townMinHitRadius(cam.scale), (24 + townCoreR(maturity) * 18) * cam.scale), kind: 'factory', townId, label: factoryLabel(f), sub: subParts.filter(Boolean).join(' · ') });
  }
  const vFrame = state.villageFrames?.get(townId);
  for (const d of comp.districts) {
    if (skipDistrictHit(vFrame, d, cam.scale)) continue;
    addDistrictHits(env, townId, d);
  }
  comp.camp?.seats.forEach(s => addRestingSeatHit(env, s, refNow, f.factory));
  for (const site of comp.sites) {
    addSiteHits(env, site, comp, refNow);
    site.camp?.seats.forEach(s => addRestingSeatHit(env, s, refNow, f.factory));
  }
  addQueueAndYardHits(env, comp);
  addSpecialPropHits(env, comp);
  addCompoundExternalHits(env, comp, refNow);
}

function addMetaHits(env: RenderEnv, meta: MetaTower, refNow: number) {
  if (!meta.visible) return;
  const { cam, hits, state } = env;
  const { x, y, f, townId, activeCrew, depth } = meta;
  const tall = 26 + (depth - 1) * 10;
  activeCrew.forEach(({ m, j, x: wx, y: wy }) => {
    const [wsx, wsy] = toScreen(cam, wx, wy, 10);
    const qm = quiet(m, refNow);
    const wSub = [qm ? `quiet ${qm}m` : (m.started ? 'working ' + since(m.started, refNow) : 'working'), m.model || (m.kind === 'script' ? 'script' : null)].filter(Boolean).join(' · ');
    hits.addPoint({ x: wsx, y: wsy, r: 14 * cam.scale, kind: 'worker', townId, k: 0, j, step: m.step, label: m.step, sub: wSub });
  });
  const [mx, my] = toScreen(cam, x, y, tall * 0.8);
  hits.addPoint({ x: mx, y: my, r: 32 * cam.scale, kind: 'factory', townId, label: factoryLabel(f), sub: `${overall(state, f, meta.epochMs)[0]} · targets ${factoryTargetLabels(f, state.factories).join(', ')}` });
  (meta.metaSeats || []).forEach(s => addRestingSeatHit(env, s, refNow));
}

export function registerWorldHits(env: RenderEnv, world: World, _t: number) {
  if (!world) return;
  const refNow = viewRefNow(env.state, env.nowMs);
  for (const comp of world.compounds) addCompoundHits(env, comp, refNow);
  for (const n of world.freeNodes) n.exps.forEach(item => addExpeditionHit(env, item));
  for (const meta of world.metas) addMetaHits(env, meta, refNow);
}
