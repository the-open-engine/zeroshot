/** Explicit application state store and injectable preference persistence adapter. */
import { parseVillageLayout } from './village-layouts/controls';
import { parseLightingMode } from './lighting/mood';
import { parseEmbedOptions } from './embed-options.js';
import type { LabelMode } from './ui-types.js';
import type { AppState } from './world-types.js';
import type { WorldCapabilities } from './types.js';
import { createLayoutCache } from './layout/world.js';
import { WORLD_SCHEMA_VERSION } from './snapshot-contract.js';

function parseBoolParam(raw: string | null, fallback: boolean) {
  if (raw === '1' || raw === 'true') return true;
  if (raw === '0' || raw === 'false') return false;
  return fallback;
}

function parseLabelMode(raw: string | null): LabelMode | null {
  if (raw === 'off' || raw === 'none') return 'off';
  if (raw === 'minimal' || raw === 'min' || raw === '0' || raw === 'false') return 'minimal';
  if (raw === 'all' || raw === '1' || raw === 'true') return 'all';
  return null;
}

export function createPrefStore(storage: Pick<Storage, 'getItem' | 'setItem'> | null, search = '') {
  const params = new URLSearchParams(search);
  const embed = parseEmbedOptions(search);
  const safeGet = (key: string) => { try { return storage ? storage.getItem(key) : null; } catch { return null; } };
  const safeSet = (key: string, val: string) => { try { if (storage) storage.setItem(key, val); } catch {} };
  return {
    embed,
    readBool(key: string, paramName: string, fallback = false) {
      if (params.has(paramName)) return parseBoolParam(params.get(paramName), fallback);
      const saved = safeGet(key);
      return saved === null ? fallback : saved === '1';
    },
    writeBool(key: string, val: boolean) {
      safeSet(key, val ? '1' : '0');
    },
    readString(key: string, paramName: string, fallback = '') {
      if (params.has(paramName)) return params.get(paramName) ?? fallback;
      const saved = safeGet(key);
      return saved === null ? fallback : saved;
    },
    writeString(key: string, val: string) {
      safeSet(key, val);
    },
  };
}

export type PrefStore = ReturnType<typeof createPrefStore>;

export function browserStorage(): Storage | null {
  try { return window.localStorage; } catch { return null; }
}

export function createStore(prefs: PrefStore, capabilities: WorldCapabilities): AppState {
  const onlyWorked24h = false;
  const savedLabelMode = parseLabelMode(prefs.readString('zf.labelMode', 'labels', ''));
  const labelMode: LabelMode = savedLabelMode ?? (prefs.readBool('zf.showAllLabels', 'labels', false) ? 'all' : 'minimal');
  return {
    schemaVersion: WORLD_SCHEMA_VERSION,
    capabilities,
    factories: [],
    expeditions: [],
    expeditionTimeline: [],
    externalAgents: [],
    externalAgentTimeline: [],
    relations: [],
    world: null,
    layoutCache: createLayoutCache(),
    loading: true,
    hydrating: false,
    lastAt: null,

    onlyActive: false,
    onlyWorked24h,
    lastWorkByRepo: new Map(),
    onlyFactories: false,
    villageLayout: parseVillageLayout(prefs.readString('zf.villageLayout', 'layout', 'folders')),
    labelMode,
    lightingMode: parseLightingMode(prefs.readString('zf.lightingMode', 'lighting', 'day')),
    showAllLabels: labelMode === 'all',
    showTooltips: prefs.readBool('zf.showTooltips', 'tooltips', true),
    hiddenTargets: new Set(),
    shownAutoTargets: new Set(),
    configuredTargets: new Set(),
    targetsEditable: false,
    canBrowseTargets: false,

    focusTownId: '',
    inspect: null,
    selectedStep: null,
    hovered: null,
    expanded: new Set(),
    activePop: null,
    minimapProj: null,
    lastPlacedLabels: [],

    tlLive: false,
    tlFrac: 1.0,
    tlPlaying: false,
    tlScrubbing: false,
    tlDragMode: null,
    tlIn: 0.0,
    tlOut: 1.0,
    tlSpeed: 1,
    tlLoop: prefs.embed.loop,
    followAction: prefs.readBool('zf.followAction', 'follow', true),
    followSuspended: false,
    recCounters: prefs.readBool('zf.recCounters', 'counters', false),
    zenMode: false,
    chromeMode: prefs.embed.chrome,
    scrollZoom: prefs.embed.scrollZoom,
    autoplay: prefs.embed.autoplay,
    hostPaused: false,
    tlWinDays: 0,
    tlWinStart: null,
    tlWinEnd: null,
    tlRecording: false,
    recStartMs: 0,
    recLengthS: 30,
    recSize: '1080p',
    recProgress: null,
    snapshotStamp: prefs.readBool('zf.snapshotStamp', 'snapshotStamp', false),
    snapshotBusy: false,

    cam: { x: 0, y: 0, scale: 1, targetX: 0, targetY: 0, targetScale: 1, userMoved: false, w: 0, h: 0, dpr: 1 },
  };
}
