import type { Expedition } from '../../factory-types';
import type { RunDetails } from '../../generated/snapshot';
import { P, toScreen } from '../../iso-primitives';
import { attachedTownId } from '../../repository-bindings';
import type { AppState, RenderEnv, Selection } from '../../world-types';
import type { LayerGeometry, LayerLabelContext } from '../types';
import { profileBayPose } from './central';
import type { ProfileFactory } from './model';
import { profileMatcher } from './matching';
import { stationCrate } from './worker';
import { LABEL_CONFIG } from '../../constants';
import { HALF_X } from './zoom';

/** The east output dock stands just outside the east gate. */
export const DOCK = { x: HALF_X + .42, y: .62 };
const dock = DOCK;
const scale = .82;
const visible = (p: ProfileFactory) => Math.min(p.output.length, 3);
const end = (e: Expedition) => e.runDetails?.endedAt ?? e.endedMs;

/** One owner rule for running and finished runs: the same matcher `model.ts` uses for the courtyard. */
function townOwners(items: ProfileFactory[]) {
  const towns = new Map<string, ProfileFactory[]>();
  for (const p of items) towns.set(p.townId, [...towns.get(p.townId) ?? [], p]);
  const owners = new Map<string, (d: RunDetails) => ProfileFactory | undefined>();
  for (const [townId, factories] of towns) {
    const match = profileMatcher(factories.map(p => p.profile));
    const byProfile = new Map(factories.map(p => [p.profile, p]));
    owners.set(townId, d => { const profile = match(d); return profile && byProfile.get(profile); });
  }
  return owners;
}

function completedIssue(e: Expedition, at: number) {
  const d = e.runDetails;
  if (!d?.issueNumber || d.result?.status !== 'succeeded') return;
  const time = end(e);
  if (time == null || time > at) return;
  return { time, issue: d.issueNumber, details: d };
}

function retainLatest(issues: Map<string, Expedition>, done: {issue: string; time: number}, e: Expedition) {
  const previous = issues.get(done.issue);
  if (!previous || end(previous)! < done.time) issues.set(done.issue, e);
}

/** Group retained successes once per snapshot. A retry of the same issue
 * replaces that crate. A successful run doesn't imply its PR has merged. */
export function factoryOutput(state: AppState, items: ProfileFactory[], at: number) {
  const owners = townOwners(items);
  if (!owners.size) return items;
  const grouped = new Map<ProfileFactory, Map<string, Expedition>>();
  for (const e of state.expeditionTimeline ?? []) {
    const done = completedIssue(e, at);
    if (!done) continue;
    const factory = owners.get(attachedTownId(state.factories, e))?.(done.details);
    if (!factory || factory.runs.some(r => r.run === e.run)) continue;
    if (!grouped.has(factory)) grouped.set(factory, new Map());
    retainLatest(grouped.get(factory)!, done, e);
  }
  for (const [p, issues] of grouped) p.output = [...issues.values()].sort((a, b) => end(b)! - end(a)!);
  return items;
}

export function drawOutput(g: LayerGeometry, p: ProfileFactory) {
  if (!p.output.length) return;
  const { ctx } = g;
  ctx.save();
  ctx.translate(...P(dock.x, dock.y));
  ctx.scale(scale, scale);
  for (let i = visible(p) - 1; i >= 0; --i) {
    const run = p.output[i];
    stationCrate(g, { x: 0, y: 0, n: i, h: { id: run.run, title: run.title, delivered: true } }, p.townId);
    ctx.translate(0, -10);
  }
  ctx.restore();
}

function outputSelection(p: ProfileFactory): Selection {
  return { kind: 'layer:profile-output', townId: p.townId, layerId: 'profiles', itemId: p.key,
    label: 'Completed issues', sub: p.name + ' · ' + p.output.length };
}

export function outputHit(env: RenderEnv, p: ProfileFactory) {
  if (!p.output.length) return;
  const pose = profileBayPose(p, env.state);
  if (!pose.visible) return;
  const s = pose.scale;
  const x = pose.x + dock.x * s, y = pose.y + dock.y * s, topZ = 10 * scale * visible(p) * s;
  const [sx, sy] = toScreen(env.cam, x, y, topZ / 2);
  env.hits.addPoint({ ...outputSelection(p), x: sx, y: sy, r: 12 * env.cam.scale * s,
    worldRect: { x0: x - .21 * s, x1: x + .21 * s, y0: y - .21 * s, y1: y + .21 * s, z: 0, topZ } });
}

export function outputLabel(ctx: LayerLabelContext, p: ProfileFactory) {
  if (!p.output.length || ctx.cam.scale < .55) return;
  const pose = profileBayPose(p, ctx.state);
  if (!pose.visible || pose.alpha < 0.55) return;
  const s = pose.scale;
  const wx = pose.x + dock.x * s, wy = pose.y + dock.y * s;
  const [x, y] = toScreen(ctx.cam, wx, wy, -6 * s);
  const selection = outputSelection(p);
  const title = p.output.length + ' done';
  ctx.add({ id: 'output-' + encodeURIComponent(p.key), cls: 'wl wl-operation', x, y: y + 12, wx, wy,
    allowIconOverlap: true, prio: LABEL_CONFIG.prio.detail, html: '<span>' + title + '</span>', selection,
    rec: { kind: 'badge', title }, onclick: () => ctx.actions.openInspect(selection) });
}
