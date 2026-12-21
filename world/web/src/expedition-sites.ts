import { attachedTownId } from './repository-bindings.js';
import type { Expedition } from './factory-types';
import type { AppState, FreeRepo, StaticLayout } from './world-types';
import { passesWorkFilter } from './recent-work';
import { short } from './format';

const siteId = (e: Expedition) => e.repoId || e.repoRoot || e.run;

function freeRepo(e: Expedition): FreeRepo {
  return { name: e.repoName || short(e.title, 20), folders: e.folders || [], settlement: e.settlement, exps: [] };
}

export function groupFreeRepos(exps: Expedition[]) {
  const byRepo = new Map<string, FreeRepo>();
  for (const e of exps) {
    const key = siteId(e);
    let repo = byRepo.get(key);
    if (!repo) {
      repo = freeRepo(e);
      byRepo.set(key, repo);
    }
    repo.exps.push(e);
  }
  return byRepo;
}

/** Reserve the live camp sites first. A past expedition with no live counterpart keeps its own site beyond them. */
function freeSiteGrid(repos: Map<string, FreeRepo>, startX: number) {
  const columns = Math.max(1, Math.ceil(Math.sqrt(repos.size)));
  const rows = Math.ceil(repos.size / columns);
  const step = [...repos.values()].some(repo => repo.folders.length) ? 18 : 7.5;
  const sites = [...repos].map(([id, repo], i) => {
    const row = Math.floor(i / columns);
    return { id, repo, x: startX + (i % columns) * step + (row % 2 ? 2.5 : 0), y: (row - (rows - 1) * 0.5) * step };
  });
  return { sites, nextX: repos.size ? startX + columns * step : startX };
}

function sitePlan(state: AppState, live: Map<string, FreeRepo>) {
  const past = new Map<string, FreeRepo>();
  for (const e of state.expeditionTimeline || []) {
    const id = siteId(e);
    if (live.has(id) || past.has(id)) continue;
    if (attachedTownId(state.factories, e) === '' && passesWorkFilter(state, e.repoRoot || e.run)) past.set(id, freeRepo(e));
  }
  const active = freeSiteGrid(live, 0);
  return [...active.sites, ...freeSiteGrid(past, active.nextX).sites];
}

const plans = new WeakMap<AppState['factories'], { inputs: unknown[]; sites: ReturnType<typeof sitePlan> }>();

export function expeditionSites(state: AppState) {
  const inputs = [state.expeditions, state.expeditionTimeline, state.onlyFactories, state.onlyWorked24h, state.lastWorkByRepo];
  const previous = plans.get(state.factories);
  if (previous && inputs.every((input, i) => previous.inputs[i] === input)) return previous.sites;
  const runs = state.onlyFactories ? [] : (state.expeditions || []).filter(e => attachedTownId(state.factories, e) === '' && passesWorkFilter(state, e.repoRoot || e.run));
  const sites = state.onlyFactories ? [] : sitePlan(state, groupFreeRepos(runs));
  plans.set(state.factories, { inputs, sites });
  return sites;
}

export type ExpeditionSites = ReturnType<typeof expeditionSites>;

export function freeSiteCenter(site: ExpeditionSites[number], layout: StaticLayout) {
  if (!layout.slotsByTown.size) return { cx: site.x, cy: site.y };
  return { cx: layout.baseBounds.maxX + 8 + site.x, cy: (layout.baseBounds.minY + layout.baseBounds.maxY) * 0.5 + site.y };
}
