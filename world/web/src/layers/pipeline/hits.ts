import type { TownId } from '../../repository-bindings';
import type { Compound, RenderEnv } from '../../world-types';
import { toScreen } from '../../iso-primitives';
import { short } from '../../format';
import { backlogCaption } from './model';

function addPrYardHits(env: RenderEnv, townId: TownId, yard: NonNullable<NonNullable<Compound['pipeline']>['prYard']>) {
  const { cam, hits } = env;
  const [px, py] = toScreen(cam, yard.x, yard.y, 12);
  const sub = yard.hasFailing ? 'CI failing' : yard.hasReady ? 'Ready to merge' : 'Open pull requests';
  hits.addPoint({ x: px, y: py, r: 34 * cam.scale, kind: 'pr', townId, label: `Pull requests (${yard.total})`, sub });
  yard.bays.forEach((pr, idx) => {
    const [wx, wy] = toScreen(cam, yard.x - 0.45 + (idx % 3) * 0.52, yard.y + 0.08 + Math.floor(idx / 3) * 0.48, 8);
    hits.addPoint({ x: wx, y: wy, r: 14 * cam.scale, kind: 'pr', townId, prNumber: pr.number, label: `PR #${pr.number} · ${pr.bayState}`, sub: short(pr.title || pr.branch, 44) });
  });
}

export function addPipelineHits(env: RenderEnv, comp: Compound) {
  const { cam, hits } = env;
  const p = comp.pipeline;
  if (!p) return;
  const { townId } = comp;
  if (p.backlogDepot) {
    const [bx, by] = toScreen(cam, p.backlogDepot.x, p.backlogDepot.y, 14);
    hits.addPoint({ x: bx, y: by, r: 28 * cam.scale, kind: 'backlog', townId, label: `Issues (${p.backlogDepot.total})`, sub: backlogCaption(p.backlogDepot) });
  }
  if (p.prYard) addPrYardHits(env, townId, p.prYard);
}
