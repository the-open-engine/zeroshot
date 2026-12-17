/**
 * SSOT Skin Contract, Role Vocabulary, Token Schema, Validation, and Fallback Proxy.
 *
 * Every skin hook accepts at most 4 arguments (uniform `(g, item, t)` style) and is a pure
 * renderer with zero global state or hitbox mutation. Any omitted token or hook falls back
 * cleanly to the base skin so new core features never cause skin rot.
 */
import { legacyLayerHookNames, mergeLayerHooks } from './layers/skin-hooks';
import type { ResolvedSkin, SkinDefinition, SkinHooks, SkinTokens } from './skin-types.js';

export const HQ_ROLES = Object.freeze(['autonomous', 'systems', 'web', 'docs', 'script']);

export const DISTRICT_ROLES = Object.freeze([
  'core', 'ui', 'docs', 'tests', 'data', 'infra', 'protocol', 'general',
]);

export const SKIN_HOOK_NAMES = Object.freeze([
  'drawBuildEffect',
  'drawDeliveryEffect',
  'drawTerrain',
  'drawGroundLayers',
  'drawOrganicRoad',
  'drawRegionalRoad',
  'drawTree',
  'drawWildFlora',
  'drawRubbleStone',
  'pushTownWalls',
  'drawTownCenter',
  'drawDistrictStructure',
  'drawStation',
  'drawMetaTower',
  'drawConstructionSite',
  'drawSecondaryScaffold',
  'drawCampfire',
  'drawBenchLog',
  'drawRestingFigure',
  'drawCrewWorker',
  'drawExternalWorker',
  'drawExternalSeated',
  'drawExternalBenchPad',
  'drawEpicMonument',
  'drawCart',
  'drawBarn',
  'drawCategoryStack',
  'drawCrate',
  'drawExpeditionTent',
  ...legacyLayerHookNames(),
  'drawMainHealthAtmosphere',
  'drawPipelineCourier',
  'drawRuinMist',
  'drawRuinCrows',
  'drawMinimap',
] as const satisfies readonly (keyof SkinHooks)[]);

export const REQUIRED_CSS_TOKENS = Object.freeze([
  '--map-bg',
  '--surface',
  '--surface-solid',
  '--inset',
  '--line',
  '--line-strong',
  '--ink',
  '--muted',
  '--subtle',
  '--btn-bg',
  '--btn-hover',
  '--seg-bg',
  '--seg-active',
  '--pill-bg',
  '--pill-fac-bg',
  '--pill-ruin-bg',
  '--pill-border',
  '--pill-ruin-ink',
  '--tl-bg',
  '--tl-rail',
  '--tl-fill',
  '--shadow',
]);

export const REQUIRED_CANVAS_TOKENS = Object.freeze([
  'style',
  'floor',
  'floorSeam',
  'wall',
  'roof',
  'accent',
  'active',
  'warn',
  'bad',
  'idle',
  'ink',
  'inkMuted',
  'plaqueBg',
  'plaqueBorder',
] as const);

export const REQUIRED_LIGHTING_TOKENS = Object.freeze(['dusk', 'night', 'glow'] as const);

const HQ_STYLE_TO_ROLE: Readonly<Record<string, string>> = Object.freeze({
  foundry: 'autonomous',
  citadel: 'systems',
  atelier: 'web',
  archive: 'docs',
  guildhall: 'script',
});

const ARCH_TO_DISTRICT_ROLE: Readonly<Record<string, string>> = Object.freeze({
  foundry: 'core',
  atelier: 'ui',
  archive: 'docs',
  watchtower: 'tests',
  granary: 'data',
  powerhouse: 'infra',
  belfry: 'protocol',
});

const HOOK_SET = new Set<string>(SKIN_HOOK_NAMES);
const SKIN_ID_RE = /^[a-z0-9][a-z0-9_-]*$/;

export function hqRoleFromStyle(archStyle: string) {
  return HQ_STYLE_TO_ROLE[archStyle] || 'script';
}

export function districtRoleFromArch(arch: string) {
  return ARCH_TO_DISTRICT_ROLE[arch] || 'general';
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null;
}

function validateHooks(hooks: unknown, errors: string[]) {
  if (!hooks || typeof hooks !== 'object') return;
  for (const [key, fn] of Object.entries(hooks)) {
    if (key === 'layers') {
      if (!isRecord(fn) || Object.values(fn).some(hook => typeof hook !== 'function')) errors.push('Skin layer hooks must be functions');
      continue;
    }
    if (!HOOK_SET.has(key)) errors.push(`Unknown skin hook: ${key}`);
    else if (typeof fn !== 'function') errors.push(`Skin hook ${key} must be a function`);
  }
}

function tokenProperty(value: unknown, key: string): unknown {
  return value == null ? undefined : (Object(value) as Record<string, unknown>)[key];
}

function validateCssTokens(css: unknown, errors: string[]) {
  for (const key of REQUIRED_CSS_TOKENS) {
    if (typeof tokenProperty(css, key) !== 'string' || !tokenProperty(css, key)) errors.push(`Missing CSS token ${key}`);
  }
}

function validateTokens(tokens: unknown, errors: string[]) {
  if (!isRecord(tokens)) {
    errors.push('Skin must define tokens');
    return;
  }
  validateCssTokens(tokens.css || {}, errors);
  if (!tokens.minimap || typeof tokenProperty(tokens.minimap, 'bg') !== 'string') {
    errors.push('Missing tokens.minimap.bg');
  }
  if (!Array.isArray(tokens.roofs) || tokens.roofs.length < 4) {
    errors.push('tokens.roofs must be an array of at least 4 colors');
  }
}

export function validateSkin(skin: unknown) {
  if (!isRecord(skin)) {
    return {ok: false, errors: ['Skin must be an object']};
  }
  const errors: string[] = [];
  if (typeof skin.id !== 'string' || !SKIN_ID_RE.test(skin.id)) {
    errors.push(`Invalid skin id: ${String(skin.id)}`);
  }
  if (typeof skin.name !== 'string' || !skin.name.trim()) {
    errors.push('Skin must define a non-empty name');
  }
  validateTokens(skin.tokens, errors);
  validateHooks(skin.hooks, errors);
  return {ok: errors.length === 0, errors};
}

function validateCanvasTokens(tokens: unknown, errors: string[]) {
  const canvas = tokenProperty(tokens, 'canvas');
  if (!isRecord(canvas)) {
    errors.push('Built-in skin must define tokens.canvas');
    return;
  }
  for (const key of REQUIRED_CANVAS_TOKENS) {
    if (typeof canvas[key] !== 'string' || !canvas[key]) errors.push(`Missing canvas token ${key}`);
  }
}

function validateLightingTokens(tokens: unknown, errors: string[]) {
  const lighting = tokenProperty(tokens, 'lighting');
  if (!isRecord(lighting)) {
    errors.push('Built-in skin must define tokens.lighting');
    return;
  }
  for (const key of REQUIRED_LIGHTING_TOKENS) {
    if (typeof lighting[key] !== 'string' || !lighting[key]) errors.push(`Missing lighting token ${key}`);
  }
  if (typeof lighting.conduits !== 'boolean') errors.push('Missing boolean lighting token conduits');
}

/** Built-in themes must explicitly paint every registered layer and supply semantic canvas & lighting tokens. */
export function validateBuiltinSkin(skin: unknown, layerIds: readonly string[]) {
  const base = validateSkin(skin);
  if (!isRecord(skin)) return base;
  const errors = [...base.errors];
  validateCanvasTokens(skin.tokens, errors);
  validateLightingTokens(skin.tokens, errors);
  if (skin.id !== 'world') {
    const layerHooks = isRecord(skin.hooks) && isRecord(skin.hooks.layers) ? skin.hooks.layers : null;
    for (const id of layerIds) {
      if (!layerHooks || typeof layerHooks[id] !== 'function') {
        errors.push(`Built-in skin ${String(skin.id)} must provide hooks.layers.${id}`);
      }
    }
  }
  return {ok: errors.length === 0, errors};
}

function mergeTokens(baseTokens: SkinTokens, overrideTokens: Partial<SkinTokens> | undefined) {
  const src = overrideTokens || {};
  return Object.freeze({
    css: Object.freeze({...baseTokens.css, ...(src.css || {})}),
    minimap: Object.freeze({...baseTokens.minimap, ...(src.minimap || {})}),
    recording: Object.freeze({...baseTokens.recording, ...(src.recording || {})}),
    tone: Object.freeze({...baseTokens.tone, ...(src.tone || {})}),
    canvas: Object.freeze({...baseTokens.canvas, ...(src.canvas || {})}),
    lighting: Object.freeze({...baseTokens.lighting, ...(src.lighting || {})}),
    roofs: Object.freeze([...(src.roofs || baseTokens.roofs)]),
    districtRoofs: Object.freeze([...(src.districtRoofs || baseTokens.districtRoofs)]),
  });
}

function mergeHooks(base: Partial<SkinHooks>, overrides: Partial<SkinHooks>) {
  const hooks: Partial<SkinHooks> = {};
  function copy<K extends keyof SkinHooks>(name: K) {
    hooks[name] = typeof overrides[name] === 'function' ? overrides[name] : base[name];
  }
  SKIN_HOOK_NAMES.forEach(copy);
  hooks.layers = mergeLayerHooks(base, overrides);
  return Object.freeze(hooks);
}

type PartialSkin = Omit<ResolvedSkin, 'hooks'> & { hooks: Readonly<Partial<SkinHooks>> };

const LEGACY_SKIN_ALIASES: Readonly<Record<string, string>> = Object.freeze({
  aoe: 'world',
  starcraft: 'orbital',
});

export function normalizeSkinId(raw: string | null | undefined) {
  if (!raw) return null;
  return LEGACY_SKIN_ALIASES[raw] || raw;
}

export function resolveSkin(skin: SkinDefinition | null, baseTokens: SkinTokens, baseHooks: SkinHooks): ResolvedSkin;
export function resolveSkin(skin: SkinDefinition | null, baseTokens: SkinTokens, baseHooks: Partial<SkinHooks>): PartialSkin;
export function resolveSkin(skin: SkinDefinition | null, baseTokens: SkinTokens, baseHooks: Partial<SkinHooks>) {
  const src = skin || {};
  return Object.freeze({
    id: src.id || 'world',
    name: src.name || 'World',
    tagline: src.tagline || '',
    mode: src.mode || 'light',
    tokens: mergeTokens(baseTokens, src.tokens),
    hooks: mergeHooks(baseHooks, src.hooks || {}),
    ...(src.nativeTerrain && { nativeTerrain: src.nativeTerrain }),
  });
}

export function applySkinCss(doc: Document, resolvedSkin: ReturnType<typeof resolveSkin>) {
  if (!doc || !doc.documentElement || !resolvedSkin) return;
  const root = doc.documentElement;
  root.dataset.skin = resolvedSkin.id;
  root.dataset.skinMode = resolvedSkin.mode || 'light';
  for (const [prop, val] of Object.entries(resolvedSkin.tokens.css)) {
    root.style.setProperty(prop, String(val));
  }
}

function readQuerySkin(search: string) {
  try {
    return new URLSearchParams(search || '').get('skin');
  } catch {
    return null;
  }
}

function readStoredSkin(storage: Pick<Storage, 'getItem'> | null) {
  try {
    return storage ? storage.getItem('zs.skin') : null;
  } catch {
    return null;
  }
}

export function pickInitialSkinId(search: string, storage: Pick<Storage, 'getItem'> | null, availableIds: string[]) {
  const valid = new Set(availableIds);
  const fromQuery = normalizeSkinId(readQuerySkin(search));
  if (fromQuery && valid.has(fromQuery)) return fromQuery;
  const fromStore = normalizeSkinId(readStoredSkin(storage));
  if (fromStore && valid.has(fromStore)) return fromStore;
  return valid.has('world') ? 'world' : (availableIds[0] || 'world');
}
