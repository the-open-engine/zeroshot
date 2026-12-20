import { factoryLabel } from '../../factory-types.js';
import { outputLabel } from './output';
/** Live factories stay open on the map; idle hosted factories close their roof and stay quiet until approached or clicked. */
import { LABEL_CONFIG } from '../../constants';
import { esc } from '../../format';
import { toScreen } from '../../iso-primitives';
import type { AppState, RenderEnv, Selection } from '../../world-types';
import type { Layer, LayerLabelContext } from '../types';
import { factoryRoofClosure, focusedProfileKey, IDLE_ROOF_LIFT_END } from './central';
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
  const { x, y } = item;
  const closed = factoryRoofClosure(item, env.cam, focusedProfileKey(env.state)) >= 0.5;
  const topZ = WALL_Z + (closed ? 14 : 0);
  const [sx, sy] = toScreen(env.cam, x, y, topZ / 2);
  // A low-priority prism yields to stations and run units. Up close, keep the yard clear of hover cards.
  env.hits.addPoint({
    ...selection(item), label: !closed && closeView(env.cam) ? '' : item.name, x: sx, y: sy, r: SCREEN_HALF_H * env.cam.scale,
    worldRect: { x0: x - HALF_X, x1: x + HALF_X, y0: y - HALF_Y, y1: y + HALF_Y, z: 0, topZ },
  });
}

function workSelection(item: ProfileFactory): Selection {
  if (item.runs.length === 1 && !item.factoryId) return { kind: 'expedition', exp: item.runs[0] };
  return { kind: 'layer:profile-station', layerId: 'profiles', itemId: item.key, townId: item.townId };
}

function prominent(item: ProfileFactory) {
  return item.active || !!item.attention;
}

function profileLabel(ctx: LayerLabelContext, item: ProfileFactory, x: number, y: number) {
  const count = runCount(item);
  const title = item.name;
  const open = (prominent(item) || !!item.factoryId) && closeView(ctx.cam);
  const ref = item.runs.length === 1 ? issueRef(item.runs[0]) : '';
  const hit = open ? workSelection(item) : selection(item);
  const detail = open ? item.caption : esc(ref);
  ctx.add({
    id: `profile-${encodeURIComponent(item.key)}`, cls: 'wl wl-operation wl-profile' + (open ? ' working' : item.active ? '' : ' idle'),
    x, y, wx: item.x, wy: item.y, selection: hit,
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
  const area = floorArea(state.cam, item);
  const minScale = item.factoryId ? Math.max(area.minScale, IDLE_ROOF_LIFT_END + 0.1) : area.minScale;
  return { townId: item.townId, ...area, minScale };
}

/** The sign's center sits just above the north wall's apex, so at town zoom it reads as the
 * compound's own sign rather than a caption for the roads above it. */
function badgePosition(ctx: LayerLabelContext, item: ProfileFactory, y: number) {
  const { scale } = ctx.cam;
  // At phone overview the settlement captions already occupy the space above the compound.
  if (scale < LABEL_CONFIG.zoom.spotlight) return y + SCREEN_HALF_H * scale + 18;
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
      // Quiet by default: closed idle hosted roofs stay free of floating label pills until focused/centered or `All labels`.
      if (factoryRoofClosure(item, cam, focusedProfileKey(state)) >= 0.5 && state.labelMode !== 'all') continue;
      if (cam.scale < .72 && state.labelMode !== 'all' && !prominent(item)) continue;
      const [x, y] = toScreen(cam, item.x, item.y);
      const r = SCREEN_HALF_W * cam.scale;
      if (!onScreen(cam, x, y, r)) continue;
      profileLabel(ctx, item, x, badgePosition(ctx, item, y));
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
