import { factoryLabel } from '../../factory-types.js';
import { outputLabel } from './output';
/** The compound is always open for outdoor plots, and opens smoothly on zoom inside the central building for hosted factories. */
import { LABEL_CONFIG } from '../../constants';
import { esc } from '../../format';
import { toScreen } from '../../iso-primitives';
import type { AppState, RenderEnv, Selection } from '../../world-types';
import type { Layer, LayerLabelContext } from '../types';
import { profileBayPose } from './central';
import type { ProfileFactory } from './model';
import { runsBreakdown } from './runs/story';
import { awaitingNotice, stallNotice } from '../../host/status';
import { issueRef } from '../../run-details';
import { HALF_X, HALF_Y, SCREEN_HALF_H, SCREEN_HALF_W, WALL_Z, closeView, floorArea } from './zoom';

const kind = 'layer:profiles';

function onScreen(cam: LayerLabelContext['cam'], x: number, y: number, r: number) {
  return x >= -r && x <= cam.w + r && y >= -r && y <= cam.h + r;
}

/** Run count with only the exceptions named. A queue or capacity wait the moods do not cover stays beside it. */
function runCount(item: ProfileFactory) {
  const count = runsBreakdown(item);
  const wait = item.attention && !awaitingNotice(item.attention) && !stallNotice(item.attention) ? item.attention : '';
  // Shown runs may be out of date, so a warning stays beside them. A first check does not.
  const notice = item.notice && (item.notice.warn || !item.runs.length) ? item.notice.label : '';
  return [count, wait, notice].filter(Boolean).join(' · ');
}

/** A wrapped breakdown breaks only between its parts, never inside `1 needs you`. */
function breakable(text: string) {
  const glue = (part: string) => esc(part).replace(/ /g, '\u00a0');
  return text.split(' · ').map(seg => seg.split(', ').map(glue).join(', ')).join('\u00a0· ');
}

function selection(item: ProfileFactory): Selection {
  return {
    kind, layerId: 'profiles', itemId: item.key, townId: item.townId,
    label: item.name, sub: ['Graph profile', runCount(item), 'View factory'].filter(Boolean).join(' · '),
  };
}

export function profileHits(env: RenderEnv, item: ProfileFactory) {
  const pose = profileBayPose(item, env.state);
  if (!pose.visible) return;
  const { x, y, scale: s } = pose;
  const topZ = WALL_Z * s;
  const [sx, sy] = toScreen(env.cam, x, y, topZ / 2);
  // A low-priority prism yields to stations and run units. Up close, keep the yard clear of hover cards.
  env.hits.addPoint({
    ...selection(item), label: closeView(env.cam) ? '' : item.name, x: sx, y: sy, r: SCREEN_HALF_H * env.cam.scale * s,
    worldRect: { x0: x - HALF_X * s, x1: x + HALF_X * s, y0: y - HALF_Y * s, y1: y + HALF_Y * s, z: 0, topZ },
  });
}

function workSelection(item: ProfileFactory): Selection {
  if (item.runs.length === 1 && !item.factoryId) return { kind: 'expedition', exp: item.runs[0] };
  return { kind: 'layer:profile-station', layerId: 'profiles', itemId: item.key, townId: item.townId };
}

function prominent(item: ProfileFactory) {
  return item.active || !!item.attention;
}

function profileLabel(ctx: LayerLabelContext, item: ProfileFactory, x: number, y: number, wx: number, wy: number) {
  const count = runCount(item);
  const title = item.name;
  const open = (prominent(item) || !!item.factoryId) && closeView(ctx.cam);
  const ref = item.runs.length === 1 ? issueRef(item.runs[0]) : '';
  const hit = open ? workSelection(item) : selection(item);
  const detail = open ? item.caption : esc(ref);
  ctx.add({
    id: `profile-${encodeURIComponent(item.key)}`, cls: 'wl wl-operation wl-profile' + (open ? ' working' : item.active ? '' : ' idle'),
    x, y, wx, wy, selection: hit,
    prio: prominent(item) ? LABEL_CONFIG.prio.active : LABEL_CONFIG.prio.detail,
    html: `<span>${esc(title)}</span>` + (count ? `<span class="sub">${breakable(count)}</span>` : '') + detail,
    rec: { kind: 'badge', title, sub: count },
    onclick: () => ctx.actions.openInspect(hit),
  });
}

function focusFactory(state: AppState, hit: Selection) {
  const town = state.world?.compounds.find(c => c.townId === hit.townId);
  const item = town?.profiles?.find(p => p.key === hit.itemId);
  if (!item) return;
  if (item.central) {
    if (!state.pinnedProfileByTown) state.pinnedProfileByTown = new Map();
    state.pinnedProfileByTown.set(item.townId, item.key);
  }
  const pose = profileBayPose(item, state);
  const area = floorArea(state.cam, { x: pose.x, y: pose.y });
  const minScale = item.central ? Math.max(area.minScale, 1.55 / Math.max(0.56, pose.scale)) : area.minScale;
  return { townId: item.townId, ...area, radius: area.radius * pose.scale, minScale };
}

/** The sign's center sits just above the north wall's apex, so at town zoom it reads as the
 * compound's own sign rather than a caption for the roads above it. */
function badgePosition(ctx: LayerLabelContext, item: ProfileFactory, y: number, bayScale: number) {
  const scale = ctx.cam.scale * bayScale;
  // At phone overview the settlement captions already occupy the space above the compound.
  if (ctx.cam.scale < LABEL_CONFIG.zoom.spotlight) return y + SCREEN_HALF_H * scale + 18;
  // Clear the top of the north wall. The chimney stands at its east end, away from the sign.
  // A lone run's sign adds its title and progress lines, so it stands taller.
  const tall = closeView(ctx.cam) && item.active && !!item.caption;
  return y - (SCREEN_HALF_H + WALL_Z) * scale - (tall ? 30 : 14);
}

export const profileInteraction: Pick<Layer<ProfileFactory>, 'selections' | 'labels' | 'targets'> = {
  selections: { [kind]: { id: hit => `profile:${hit.itemId}`, priority: -1, focus: focusFactory } },
  labels(ctx, items) {
    const { cam, state } = ctx;
    const threshold = cam.w <= 480 ? .2 : LABEL_CONFIG.zoom.spotlight;
    if (cam.scale < threshold) return [];
    const close = closeView(cam);
    const exclusions = [];
    for (const item of items) {
      const pose = profileBayPose(item, state);
      if (!pose.visible || pose.alpha < 0.55) continue;
      if (!item.central && cam.scale < .72 && state.labelMode !== 'all' && !prominent(item)) continue;
      const [x, y] = toScreen(cam, pose.x, pose.y);
      const r = SCREEN_HALF_W * cam.scale * pose.scale;
      if (!onScreen(cam, x, y, r)) continue;
      profileLabel(ctx, item, x, badgePosition(ctx, item, y, pose.scale), pose.x, pose.y);
      outputLabel(ctx, item);
      if (close) exclusions.push({ x, y, w: r * 1.8, h: r });
    }
    return exclusions;
  },
  targets(app) {
    return (app.state.world?.compounds ?? []).flatMap(town => (town.profiles ?? []).map(item => ({
      id: `profile:${item.key}`, section: 'Graph profiles', label: item.name,
      detail: [factoryLabel(town.f), runCount(item)].filter(Boolean).join(' · '),
      keywords: 'zeroshot graph profiles factory factories assembly line floor', active: item.active,
      run() {
        app.hud.actions.openInspect(selection(item));
        app.dom.canvas.focus({ preventScroll: true });
      },
    })));
  },
};
