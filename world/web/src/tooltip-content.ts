import { factoryLabel, factoryTargetLabels } from './factory-types.js';
import { baseName } from './village-grouping.js';
/** Canonical, state-driven tooltip content resolver shared by canvas hits and map label pills. */
import { type TownId, factoryById } from './repository-bindings.js';
import { collisionMarkers, collisionSummary, collisionTitle } from './layers/collisions/model.js';
import { agentTipLine, agentTipTitle } from './agent-words/tooltip.js';
import { cleanActionText, fmtLoc, fmtNum, short, workflowName } from './format.js';
import { crewOf } from './math.js';
import { overall } from './selectors.js';
import { ago, fmtAgeDays, quiet, since } from './time.js';
import { viewRefNow } from './timeline-state.js';
import { expeditionStageSummary, siteStageSummary } from './zeroshot-stages.js';
import type { CrewMember } from './activity-types.js';
import type { Factory } from './factory-types.js';
import type { PipelinePr } from './layers/pipeline/types.js';
import type { QuarterNode, Ward } from './village-model.js';
import type { AppState, Compound, Selection } from './world-types.js';
import type { TooltipContent } from './tooltip-position.js';
import { profileTooltip } from './layers/profiles/runs/story.js';

const LANG_BY_EXT: Record<string, string> = {
  rs: 'Rust', ts: 'TypeScript', tsx: 'TypeScript', js: 'JavaScript', jsx: 'JavaScript', mjs: 'JavaScript',
  py: 'Python', go: 'Go', css: 'CSS', scss: 'SCSS', html: 'HTML', md: 'Markdown', json: 'JSON',
  toml: 'TOML', yml: 'YAML', yaml: 'YAML', sh: 'Shell', sql: 'SQL', svg: 'SVG',
  png: 'Image', jpg: 'Image', jpeg: 'Image', webp: 'Image', gif: 'Image',
  icns: 'Icon', ico: 'Icon', woff2: 'Font', woff: 'Font', ttf: 'Font', otf: 'Font', wasm: 'Wasm',
};

export function fileLanguage(path: string) {
  const dot = path.lastIndexOf('.');
  return dot < 0 ? 'File' : (LANG_BY_EXT[path.slice(dot + 1).toLowerCase()] || 'File');
}

function withSlash(path: string) {
  return !path ? '' : path.endsWith('/') ? path : `${path}/`;
}

function fileCountText(count: number) {
  return `${fmtNum(count)} ${count === 1 ? 'file' : 'files'}`;
}

function findCompound(state: AppState, townId?: TownId): Compound | undefined {
  return townId == null || townId === '' ? undefined : state.world?.compounds.find(c => c.townId === townId);
}

function findQuarter(state: AppState, townId: TownId | undefined, kind: 'file' | 'ward', path?: string, wardId?: number) {
  const nodes = townId != null ? state.villageFrames?.get(townId)?.nodes : undefined;
  return nodes?.find(n => n.kind === kind && ((path && n.path === path) || (wardId != null && n.ward?.id === wardId)));
}

function quarterDirSub(q: QuarterNode) {
  const activeHint = q.activeFiles.length ? `editing ${baseName(q.activeFiles[0])}` : null;
  return [fileCountText(q.files), q.loc ? `${q.ward?.estimatedLoc ? '≈' : ''}${fmtLoc(q.loc)} lines` : null, activeHint].filter(Boolean).join(' · ');
}

function quarterFileSub(q: QuarterNode) {
  const active = q.agents.length ? `active: ${q.agents.join(', ')}` : (q.hot ? 'active now' : null);
  return [q.loc ? `${fmtLoc(q.loc)} lines` : null, fileLanguage(q.path), active].filter(Boolean).join(' · ');
}

function folderMetricsSub(folder: unknown) {
  const f = folder as Record<string, number | undefined>;
  const files = f.filesAtT ?? f.files ?? 0;
  const loc = f.locAtT ?? f.loc ?? 0;
  return [files > 0 ? fileCountText(files) : null, loc > 0 ? `${fmtLoc(loc)} lines` : null].filter(Boolean).join(' · ');
}

function wardObjSub(w: Ward) {
  const files = w.alive ?? w.count;
  return [fileCountText(files), w.loc ? `${w.estimatedLoc ? '≈' : ''}${fmtLoc(w.loc)} lines` : null].filter(Boolean).join(' · ');
}

function healthNote(health?: { label: string; detail?: string }[]) {
  const top = health?.[0];
  return top ? short(top.detail || top.label, 48) : null;
}

function factoryStatusText(state: AppState, f: Factory, epochMs: number | null) {
  const [status, tone] = overall(state, f, epochMs);
  if (tone !== 'idle') return status;
  return status && !/^(idle|repo|main|master)$/i.test(status) ? status : null;
}

function compoundFactoryTooltip(state: AppState, comp: Compound): TooltipContent {
  if (comp.f.error) return { title: factoryLabel(comp.f), sub: short(comp.f.error, 48) };
  const locStr = comp.snap.totalLoc > 0 ? `${fmtLoc(comp.snap.totalLoc)} lines` : null;
  const ageStr = fmtAgeDays(comp.ageDays);
  const sub = [
    factoryStatusText(state, comp.f, comp.epochMs),
    locStr,
    ageStr ? `last commit ${ageStr}` : null,
  ].filter(Boolean).join(' · ') || undefined;
  return { title: factoryLabel(comp.f), sub };
}

function metaFactoryTooltip(state: AppState, meta: NonNullable<AppState['world']>['metas'][number]): TooltipContent {
  const targets = factoryTargetLabels(meta.f, state.factories).join(', ');
  const sub = [
    factoryStatusText(state, meta.f, meta.epochMs),
    targets ? `targets ${targets}` : null,
  ].filter(Boolean).join(' · ') || undefined;
  return { title: factoryLabel(meta.f), sub };
}

function resolveFactoryTooltip(state: AppState, hit: Selection): TooltipContent | null {
  const comp = findCompound(state, hit.townId);
  if (comp) return compoundFactoryTooltip(state, comp);
  const meta = state.world?.metas.find(m => m.townId === hit.townId);
  if (meta) return metaFactoryTooltip(state, meta);
  const title = (hit.townId != null ? factoryById(state.factories, hit.townId)?.factory : undefined) || hit.label || '';
  return title ? { title, sub: hit.sub || undefined } : null;
}

function droneTooltip(drone: NonNullable<Selection['drone']>): TooltipContent {
  const title = drone.label ? `Subagent · ${short(drone.label, 32)}` : 'Subagent';
  const loc = drone.file ? baseName(drone.file) : drone.folder ? `${drone.folder}/` : null;
  const act = drone.action ? short(cleanActionText({ text: drone.action }), 36) : null;
  return { title, sub: [loc, act].filter(Boolean).join(' · ') || 'Active helper' };
}

function isActiveExternalState(state?: string) {
  return state === 'working' || state === 'awaiting_input' || state === 'needs_input';
}

/** Two lines: the session's title, then who is doing what, the lines it changed and for how long. */
function resolveExternalTooltip(state: AppState, hit: Selection, refNow: number): TooltipContent | null {
  if (hit.drone) return droneTooltip(hit.drone);
  const comp = findCompound(state, hit.townId);
  const working = comp?.extWorking.find(it => it.a.id === hit.agentId)?.a;
  const agent = working || comp?.extBench?.seats.find(s => s.a.id === hit.agentId)?.a || state.externalAgents.find(a => a.id === hit.agentId);
  if (!agent) return hit.label ? { title: hit.label, sub: hit.sub || undefined } : null;
  const epochMs = state.tlLive ? null : refNow;
  const sub = agentTipLine(agent, { refNow, epochMs, working: Boolean(working) || isActiveExternalState(agent.state) });
  return { title: agentTipTitle(agent), sub };
}

function resolveSiteTooltip(state: AppState, hit: Selection): TooltipContent | null {
  if (hit.label && hit.sub) return { title: hit.label, sub: hit.sub };
  const site = findCompound(state, hit.townId)?.sites.find(s => s.k === hit.k);
  if (!site) return hit.label ? { title: hit.label, sub: hit.sub || undefined } : null;
  const summary = siteStageSummary(site);
  const dirs = site.touchedDistricts.map(d => `${d.name}/`).join(', ');
  const stageTag = summary.stageCount > 1 ? ` · ${summary.stageIndex + 1}/${summary.stageCount}` : '';
  const loopTag = summary.loopIter >= 2 ? ` · ${summary.repairing ? 'repair ' : ''}pass ${summary.loopIter}` : '';
  const title = `Lane ${site.l.lane} · ${site.stepLabel}${stageTag}${loopTag}`;
  const detail = short(site.jobTitle, 46) + (dirs ? ` (${dirs})` : '');
  const sub = [detail, healthNote(site.l.health)].filter(Boolean).join(' · ');
  return { title, sub };
}

function workerStatusText(member: CrewMember, refNow: number) {
  if (!member.active) return 'resting';
  const qm = quiet(member, refNow);
  if (qm) return `quiet ${qm}m`;
  return member.started ? `working ${since(member.started, refNow)}` : 'working';
}

function workerMemberTooltip(member: CrewMember, laneLabel: string, refNow: number): TooltipContent {
  const title = laneLabel ? `${member.step} · ${laneLabel}` : member.step;
  const role = member.model || (member.kind === 'script' ? 'script' : null);
  const seen = !member.active && member.lastSeen ? `last ${ago(member.lastSeen, refNow)}` : null;
  const sub = [workerStatusText(member, refNow), role, seen].filter(Boolean).join(' · ');
  return { title, sub };
}

function lookupWorker(state: AppState, hit: Selection) {
  if (hit.townId == null || hit.k == null || hit.j == null) return null;
  const lanes = factoryById(state.factories, hit.townId)?.lanes;
  const lane = lanes?.[hit.k];
  if (!lane) return null;
  const member = crewOf(lane)[hit.j];
  return member ? { member, laneLabel: lanes.length > 1 ? `Lane ${lane.lane}` : '' } : null;
}

function resolveWorkerTooltip(state: AppState, hit: Selection, refNow: number): TooltipContent | null {
  if (hit.label) return { title: hit.label, sub: hit.sub || undefined };
  const found = lookupWorker(state, hit);
  return found ? workerMemberTooltip(found.member, found.laneLabel, refNow) : null;
}

function resolveOperationTooltip(state: AppState, hit: Selection): TooltipContent | null {
  const st = findCompound(state, hit.townId)?.stations.find(s => s.group.name === hit.name);
  const title = (hit.name ? workflowName(hit.name) : '') || hit.label || '';
  return title ? { title, sub: st?.group.state || hit.sub || undefined } : null;
}

// Plain words, not a ↻ glyph: system and headless fonts draw it as a missing-glyph box.
function stageNotes(e: NonNullable<Selection['exp']>): (string | null)[] {
  const { stageCount: n, stageIndex: i, loopIter } = expeditionStageSummary(e);
  return [n > 1 ? `stage ${i + 1}/${n}` : null, loopIter >= 2 ? `pass ${loopIter}` : null];
}

function resolveExpeditionTooltip(_state: AppState, hit: Selection): TooltipContent | null {
  const e = hit.exp;
  const title = short(e?.title || hit.label || '', 40);
  if (!title) return null;
  if (!e) return { title, sub: hit.sub || undefined };
  const sub = [hit.sub || `standalone run · ${e.step || 'running'}`, ...stageNotes(e), healthNote(e.health)].filter(Boolean).join(' · ');
  return { title, sub };
}

function resolveCollisionTooltip(state: AppState, hit: Selection): TooltipContent | null {
  const marker = collisionMarkers(state).find(m => m.collision.id === hit.collisionId);
  const col = marker?.collision || state.collisions?.find(c => c.id === hit.collisionId);
  const title = col ? collisionTitle(col) : (hit.label || '');
  return title ? { title, sub: col ? collisionSummary(col) : (hit.sub || undefined) } : null;
}

function folderQuarterTooltip(q: QuarterNode): TooltipContent {
  return { title: withSlash(q.path), sub: quarterDirSub(q) || undefined, mono: true };
}

function folderSubModuleTooltip(hit: Selection): TooltipContent | null {
  if (!hit.wardPath || !hit.folder || hit.wardPath === hit.folder.name) return null;
  return { title: withSlash(hit.wardPath), sub: hit.sub || folderMetricsSub(hit.folder) || undefined, mono: true };
}

function resolveFolderTooltip(_state: AppState, hit: Selection): TooltipContent | null {
  if (hit.quarter) return folderQuarterTooltip(hit.quarter);
  const subTip = folderSubModuleTooltip(hit);
  if (subTip) return subTip;
  const title = hit.folder ? withSlash(hit.folder.name) : (hit.label || '');
  if (!title) return null;
  return { title, sub: (hit.folder ? folderMetricsSub(hit.folder) : hit.sub) || undefined, mono: true };
}

function resolveWardTooltip(state: AppState, hit: Selection): TooltipContent | null {
  const q = hit.quarter || findQuarter(state, hit.townId, 'ward', hit.wardPath, hit.wardId);
  const ward = q?.ward ?? hit.wardObj;
  const path = q?.path || hit.wardPath || ward?.path || hit.label || '';
  const title = ward?.cluster ? ward.bundleLabel ?? path : withSlash(path);
  if (!title) return null;
  const sub = (q ? quarterDirSub(q) : hit.wardObj ? wardObjSub(hit.wardObj) : hit.sub) || undefined;
  return { title, sub, mono: true };
}

function resolveFileTooltip(state: AppState, hit: Selection): TooltipContent | null {
  const q = hit.quarter || findQuarter(state, hit.townId, 'file', hit.filePath);
  const title = hit.filePath || q?.path || hit.label || '';
  if (!title) return null;
  const sub = (q ? quarterFileSub(q) : (hit.sub || fileLanguage(title))) || undefined;
  return { title, sub, mono: true };
}

function resolvePropTooltip(hit: Selection): TooltipContent | null {
  const title = hit.label || '';
  if (!title) return null;
  const rawSub = (hit.sub || '').replace(/\s*·\s*click to [^.]+$/i, '').replace(/^click to [^.]+$/i, '').trim();
  return { title, sub: rawSub || undefined };
}

function resolveBacklogTooltip(state: AppState, hit: Selection): TooltipContent | null {
  const depot = findCompound(state, hit.townId)?.pipeline?.backlogDepot;
  if (!depot) return resolvePropTooltip(hit);
  const top = depot.items[0];
  const topLine = top?.title ? short(`#${top.number} ${top.title}`, 44) : null;
  const sub = depot.readyCount ? `${depot.readyCount} ready` : depot.urgentCount ? `${depot.urgentCount} urgent` : (topLine || `${depot.total} open`);
  return { title: `Issues (${depot.total})`, sub };
}

function prBayTooltip(bay: PipelinePr): TooltipContent {
  const title = `PR #${bay.number} · ${bay.bayState}`;
  const sub = short(bay.title || bay.branch || '', 48) || undefined;
  return { title, sub };
}

function resolvePrTooltip(state: AppState, hit: Selection): TooltipContent | null {
  const yard = findCompound(state, hit.townId)?.pipeline?.prYard;
  if (hit.prNumber != null) {
    const bay = yard?.bays.find(b => b.number === hit.prNumber);
    if (bay) return prBayTooltip(bay);
    if (hit.label) return resolvePropTooltip(hit);
  }
  if (!yard) return resolvePropTooltip(hit);
  const sub = yard.hasFailing ? 'CI failing' : yard.hasReady ? 'Ready to merge' : `${yard.total} open`;
  return { title: `Pull requests (${yard.total})`, sub };
}

function resolveMergeQueueTooltip(state: AppState, hit: Selection): TooltipContent | null {
  const gate = findCompound(state, hit.townId)?.pipeline?.mergeGate;
  if (!gate) return resolvePropTooltip(hit);
  const title = gate.total > 0 ? `Merge Queue (${gate.total})` : 'Merge Queue';
  const front = gate.entries[0];
  const frontText = front ? `#${front.prNumber}${front.title ? ` · ${short(front.title, 36)}` : ''}` : 'front PR';
  const sub = gate.activeCheck ? `Checking ${frontText}` : 'Queue clear';
  return { title, sub };
}

function resolveReleaseTooltip(state: AppState, hit: Selection, refNow: number): TooltipContent | null {
  const rel = findCompound(state, hit.townId)?.pipeline?.releaseBeacon;
  if (!rel) return resolvePropTooltip(hit);
  const name = rel.name && rel.name.trim() !== rel.tag.trim() ? short(rel.name, 40) : null;
  const pub = rel.publishedAt ? ago(rel.publishedAt, refNow) : null;
  const sub = [name, pub].filter(Boolean).join(' · ') || undefined;
  return { title: `Release ${rel.tag}`, sub };
}

function resolveScrapyardTooltip(state: AppState, hit: Selection): TooltipContent | null {
  const scrap = findCompound(state, hit.townId)?.pipeline?.scrapyard;
  if (!scrap) return resolvePropTooltip(hit);
  const latest = scrap.failures[0]?.title ? short(scrap.failures[0].title, 44) : 'Last 24h';
  return { title: `Recent failures (${scrap.failures.length})`, sub: latest };
}

type KindResolver = (state: AppState, hit: Selection, refNow: number) => TooltipContent | null;

const RESOLVERS: Record<string, KindResolver> = {
  factory: resolveFactoryTooltip,
  external: resolveExternalTooltip,
  site: resolveSiteTooltip,
  worker: resolveWorkerTooltip,
  operation: resolveOperationTooltip,
  expedition: resolveExpeditionTooltip,
  marker: (_state, hit) => ({ title: hit.label || 'Marker', sub: hit.sub }),
  collision: resolveCollisionTooltip,
  road: () => null,
  folder: resolveFolderTooltip,
  ward: resolveWardTooltip,
  file: resolveFileTooltip,
  backlog: resolveBacklogTooltip,
  pr: resolvePrTooltip,
  mergequeue: resolveMergeQueueTooltip,
  release: resolveReleaseTooltip,
  scrapyard: resolveScrapyardTooltip,
};

/** Resolve canonical map tooltip copy for any canvas hit or floating pill selection. */
export function resolveTooltip(state: AppState, hit: Selection, opts?: { nowMs?: number }): TooltipContent | null {
  const refNow = viewRefNow(state, opts?.nowMs ?? Date.now());
  const fn = RESOLVERS[hit.kind];
  return profileTooltip(state, hit, refNow) ?? (fn ? fn(state, hit, refNow) : resolvePropTooltip(hit));
}

function textTokens(text: string) {
  return text.toLowerCase().replace(/[^a-z0-9/_.-]+/g, ' ').trim().split(/\s+/).filter(Boolean);
}

/** True when a tooltip adds no meaningful words beyond what the hovered floating pill already shows. */
export function isRedundantPillTooltip(pillText: string | undefined, content: TooltipContent): boolean {
  if (!pillText?.trim()) return false;
  const pillTokens = new Set(textTokens(pillText));
  if (!pillTokens.size) return false;
  const tipTokens = textTokens(`${content.title} ${content.sub || ''}`);
  return tipTokens.length > 0 && tipTokens.every(tok => pillTokens.has(tok));
}

function pillShowsPath(pillText: string | undefined, path: string) {
  return Boolean(pillText && path && pillText.toLowerCase().includes(path.toLowerCase()));
}

function resolveFactoryPillTooltip(state: AppState, hit: Selection, opts?: { nowMs?: number }): TooltipContent | null {
  const comp = findCompound(state, hit.townId);
  if (comp) return comp.f.error ? resolveTooltip(state, hit, opts) : null;
  const meta = state.world?.metas.find(m => m.townId === hit.townId);
  return meta?.f.targets?.length ? resolveTooltip(state, hit, opts) : null;
}

function resolveFolderPillTooltip(state: AppState, hit: Selection, pillText: string | undefined, opts?: { nowMs?: number }): TooltipContent | null {
  const q = hit.quarter;
  if (!q) return null;
  const useful = q.activeFiles.length > 0 || (q.path.includes('/') && !pillShowsPath(pillText, q.path));
  return useful ? resolveTooltip(state, hit, opts) : null;
}

function resolveWardPillTooltip(state: AppState, hit: Selection, pillText: string | undefined, opts?: { nowMs?: number }): TooltipContent | null {
  const q = hit.quarter || findQuarter(state, hit.townId, 'ward', hit.wardPath, hit.wardId);
  const path = q?.path || hit.wardPath || hit.wardObj?.path || '';
  const isOverflow = Boolean(pillText && /^\+\d+\b/.test(pillText.trim()));
  const useful = isOverflow || (q?.ward ?? hit.wardObj)?.cluster || Boolean(q?.activeFiles.length) || (path.includes('/') && !pillShowsPath(pillText, path));
  return useful ? resolveTooltip(state, hit, opts) : null;
}

function resolveFilePillTooltip(state: AppState, hit: Selection, opts?: { nowMs?: number }): TooltipContent | null {
  const q = hit.quarter || findQuarter(state, hit.townId, 'file', hit.filePath);
  const active = hit.quarter ? Boolean(hit.quarter.hot || hit.quarter.agents.length) : (!q || Boolean(q.hot || q.agents.length));
  return active ? resolveTooltip(state, hit, opts) : null;
}

/** Resolve tooltip copy for a hovered floating map pill, suppressing tips that repeat visible text. */
export function resolvePillTooltip(
  state: AppState,
  hit: Selection,
  pillText?: string,
  opts?: { nowMs?: number },
): TooltipContent | null {
  if (hit.kind === 'factory') return resolveFactoryPillTooltip(state, hit, opts);
  if (hit.kind === 'folder') return resolveFolderPillTooltip(state, hit, pillText, opts);
  if (hit.kind === 'ward') return resolveWardPillTooltip(state, hit, pillText, opts);
  if (hit.kind === 'file') return resolveFilePillTooltip(state, hit, opts);
  const content = resolveTooltip(state, hit, opts);
  return content && !isRedundantPillTooltip(pillText, content) ? content : null;
}

export function tooltipSignature(content: TooltipContent | null) {
  return content ? `${content.title}\0${content.sub || ''}\0${content.hint || ''}\0${content.mono ? 1 : 0}` : '';
}
