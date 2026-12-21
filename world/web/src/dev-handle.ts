import { villageLayouts, type VillageLayoutId } from './village-layouts';
/** Opt-in automation for the standalone map. No renderer work until a method is called. */
import type { RenderLoop, WorldApp } from './app-types';
import { applyCameraGoal, type CameraPose } from './camera';
import { currentGround, setGround, type GroundSetting } from './ground/index';
import { resolveDevTarget } from './dev-targets';
import { worldPositions } from './world-positions';

type ReadonlyData<T> = T extends Map<infer K, infer V> ? ReadonlyMap<K, ReadonlyData<V>>
  : T extends Set<infer V> ? ReadonlySet<ReadonlyData<V>>
  : T extends object ? { readonly [K in keyof T]: ReadonlyData<T[K]> } : T;

/** Detached data prevents even Map/Set mutators from reaching the app. Plain objects are frozen too. */
function view<T>(value: T): ReadonlyData<T> {
  const copy = structuredClone(value);
  const seen = new WeakSet<object>();
  function freeze(item: unknown) {
    if (!item || typeof item !== 'object' || seen.has(item)) return;
    seen.add(item);
    const children = item instanceof Map || item instanceof Set ? [...item.values()] : Object.values(item);
    children.forEach(freeze);
    Object.freeze(item);
  }
  freeze(copy);
  return copy as ReadonlyData<T>;
}

function stateView(app: WorldApp) {
  // Skins carry executable hooks, and caches/village frames are renderer-owned objects.
  const { activeSkin, layoutCache: _cache, villageFrames: _village, villageTrees: _trees, world: _world, ...data } = app.state;
  return view({ ...data, skin: activeSkin?.id });
}

export function createDevHandle(app: WorldApp, loop: RenderLoop) {
  let holds = 0;
  return Object.freeze({
    state: () => stateView(app),
    layout(id: VillageLayoutId) {
      if (!Object.hasOwn(villageLayouts, id)) throw new Error(`Unknown village layout: ${id}`);
      app.state.villageLayout = id;
      app.resetAuditLayout();
      app.rebuildWorld();
      loop.redraw();
    },
    world: () => view(app.state.world),
    positions: () => app.state.world ? worldPositions(app.state.world) : [],
    holdLive() {
      if (holds++ === 0) app.resetAuditLayout();
      const release = app.snapshots.holdLive();
      let released = false;
      return () => {
        if (released) return;
        released = true; holds--; release();
      };
    },
    seek: (epochMs: number) => app.timeline.seekEpoch(epochMs),
    select(id: string | null) {
      if (id === null) { app.hud.actions.closeInspect(); return; }
      app.hud.actions.openInspect(resolveDevTarget(app.state, id).selection);
    },
    focus(id: string | null) {
      if (id === null) { app.viewport.fitAll(true); return; }
      const target = resolveDevTarget(app.state, id);
      if (!target.bounds) throw new Error(`Target is not on the map at this time: ${id}`);
      if (target.selection.kind === 'factory') app.viewport.focusOn(target.selection.townId, true);
      else app.viewport.focusBounds(() => {
        try { return resolveDevTarget(app.state, id).bounds; } catch { return undefined; }
      }, true);
    },
    camera(pose?: CameraPose) {
      if (pose) {
        if (![pose.x, pose.y, pose.scale].every(Number.isFinite) || pose.scale <= 0) {
          throw new Error('camera requires finite x, y and a positive scale');
        }
        app.replay.yieldCamera();
        applyCameraGoal(app.state.cam, pose, true);
        app.state.cam.userMoved = true;
        app.state.cam.preserveOnRefresh = true;
        loop.redraw();
      }
      return view(app.state.cam);
    },
    /** How the ground is drawn and why. A setting (auto, viewport or tiles) chooses again for this page. */
    ground(setting?: GroundSetting) {
      if (setting === undefined) return view(currentGround().choice);
      const choice = setGround(setting);
      loop.redraw();
      return view(choice);
    },
    async frame() { loop.paintNow(); },
  });
}

export type DevHandle = ReturnType<typeof createDevHandle>;
declare global { interface Window { zeroshotWorld?: DevHandle } }

export function installDevHandle(app: WorldApp, loop: RenderLoop, signal: AbortSignal) {
  // The embed entry never calls this, and the path guard also protects accidental future wiring.
  if (window.location.pathname.endsWith('/embed.html')) return;
  let enabled = new URLSearchParams(window.location.search).has('dev');
  try { enabled ||= window.localStorage.getItem('zf.dev') === '1'; } catch { /* Storage can be disabled. */ }
  if (!enabled) return;
  const handle = createDevHandle(app, loop);
  Object.defineProperty(window, 'zeroshotWorld', { value: handle, configurable: true });
  signal.addEventListener('abort', () => {
    if (window.zeroshotWorld === handle) delete window.zeroshotWorld;
  }, { once: true });
}
