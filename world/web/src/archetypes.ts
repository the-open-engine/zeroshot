/** Data-driven registries (OCP) for settlement styles, district archetypes, station kinds, and sub-buildings. */
import type { Factory, Folder, Settlement } from './factory-types.js';
type FolderChild = NonNullable<Folder['children']>[number];
import type { Building } from './layout/types.js';
import { PALETTES, SETTLEMENT_ARCH } from './constants.js';
import { locWeight, prng, shade, strSeed } from './math.js';
import { GroundSpace } from './ground-space';
import { isRepo } from './selectors.js';
import { baseName, grouping } from './village-grouping';

const ARCHETYPE_PATTERNS = [
  { arch: 'watchtower', re: /^(tests?|qa|e2e|specs?|evals?|gauntlet|verify|benchmarks?|benches|fixtures)$|[-_]tests?$/ },
  { arch: 'archive', re: /^(docs?|content|memory|planning|plans|gtm|blog|wiki|guides|notes|proposals|brand|fundraising|research|knowledge)$/ },
  { arch: 'atelier', re: /^(ui|frontend|web|website|client|apps?|components|pages|landing|landing-page|design|styles|public|static|assets|motion)$/ },
  { arch: 'granary', re: /^(data|datasets|backtesting|analytics|models|ml|pipelines|etl|migrations|db|database|storage|warehouse|ledger)$/ },
  { arch: 'powerhouse', re: /^(infra|infrastructure|deploy|deployment|ops|scripts|ci|docker|k8s|terraform|iac|tools|tooling|build|bin|cmd|cli|launchd)$|[-_]cli$/ },
  { arch: 'belfry', re: /^(protocol|proto|schemas?|contracts?|configs?|examples|templates|sdks?|plugins|skills|rules|agents|workflows)$|[-_]rules$/ },
  { arch: 'foundry', re: /^(src|crates|backend|server|api|core|lib|engine|kernel|packages|pkg|services|workers|runtime|zeroshot|opcore)$/ },
];

interface BuildingSize { r: number; h: number; tier: number; v: number }
type BuildingVariation = Partial<Pick<Building, "rx" | "ry" | "tall" | "roofH" | "shape" | "roofStyle">> & { extraPeak?: number };
interface Subdivision { px: number; py: number; n: number; weight: number; tier: number; arch: string; count: number; masonry: number; baseRoof: string; mainR: number; mainH: number; stories: number; fresh: boolean; townStyle: string; seed: number; v: number }

const STACK_TO_ARCH: Record<string, string> = { systems: 'foundry', web: 'atelier', docs: 'archive', data: 'granary', infra: 'powerhouse' };
/** A repo's primary stack picks its town hall, so a web app with a Rust backend still reads as a web town. */
const STACK_TO_STYLE: Record<string, string> = { web: 'atelier', docs: 'archive', script: 'guildhall', systems: 'citadel', infra: 'foundry' };
const CIVIC_ARCHS = ['civic_lhouse', 'civic_gableY', 'civic_barn', 'civic_tower'];

/** Three wall shades per archetype, rough to dressed as masonry rises: brick, limewash, sandstone, granite, ochre, concrete, rose stone. */
const ARCH_MATERIALS: Record<string, string[]> = {
  foundry: ['#b8775a', '#c68a69', '#d29d7c'],
  atelier: ['#e6dcc4', '#efe8d8', '#f6f2e8'],
  archive: ['#cfc09c', '#dccfb2', '#e6dcc6'],
  watchtower: ['#a9a395', '#bab5a8', '#ccc8bd'],
  granary: ['#bf8d55', '#cfa26a', '#ddb987'],
  powerhouse: ['#9d8f80', '#b0a090', '#c2b4a3'],
  belfry: ['#c4a291', '#d3b6a6', '#e0cabd'],
};

const ARCH_ROOF_PALETTES: Record<string, string[]> = {
  foundry: ['#94472f', '#a95f3a', '#6e4a3d'],
  atelier: ['#3c7d94', '#5797a6', '#2f6584'],
  archive: ['#4c7c5c', '#6a9064', '#3d6a5c'],
  watchtower: ['#5d636b', '#767a80', '#4a525c'],
  granary: ['#b06a32', '#c4843f', '#91562e'],
  powerhouse: ['#525e6a', '#8a6848', '#3f4d58'],
  belfry: ['#66568c', '#7f5b7e', '#52648f'],
};

const SAT_ROOFS: Record<string, string[]> = {
  foundry: ['gableX', 'gableY', 'sawtooth'],
  atelier: ['mansard', 'gableY', 'hip'],
  archive: ['hip', 'gableX', 'pyramid'],
  watchtower: ['parapet', 'gableX', 'hip'],
  granary: ['gambrel', 'gableX', 'conical'],
  powerhouse: ['parapet', 'gableX', 'gableY'],
  belfry: ['hip', 'gableY', 'pyramid'],
};

const STATION_PATTERNS = [
  { kind: 'windmill', re: /(scout|discover|find|search|collect|feed|intake|crawl|harvest|lead)/ },
  { kind: 'signal', re: /(mail|outreach|send|inbox|reply|comment|post|notify|dispatch|publish|sync|import|export)/ },
  { kind: 'observatory', re: /(review|audit|research|meta|coach|analy|eval|probe|monitor|check|inspect|report|judge)/ },
  { kind: 'smithy', re: /(fix|patch|ship|deploy|release|build|forge|compile|migrat|craft|maker|repair)/ },
];

const STATION_FALLBACKS = ['mill', 'windmill', 'smithy', 'signal', 'observatory'];

export function stationKind(name: string, seed: number) {
  const s = String(name || '').toLowerCase();
  const hit = STATION_PATTERNS.find(entry => entry.re.test(s));
  return hit ? hit.kind : STATION_FALLBACKS[seed % STATION_FALLBACKS.length];
}

export function settlementStyle(f: Pick<Factory, 'error' | 'kind' | 'settlement'>) {
  if (!f || f.error) return 'guildhall';
  if (!isRepo(f)) return 'foundry';
  const st: Settlement = f.settlement || {};
  return (st.stack && STACK_TO_STYLE[st.stack]) || 'guildhall';
}

function folderArchetype(name: string) {
  const s = String(name || '').toLowerCase();
  return ARCHETYPE_PATTERNS.find(entry => entry.re.test(s))?.arch;
}

/** A folder's archetype: its exact name, then a word in it (`hud`, `host`, `layers`), then its stack. */
export function districtArchetype(name: string, stack: string | null | undefined, seed: number) {
  return folderArchetype(name) || wordArchetype(name) || (stack && STACK_TO_ARCH[stack]) || CIVIC_ARCHS[seed % CIVIC_ARCHS.length];
}

/**
 * More words that name an archetype, beyond the folder names in ARCHETYPE_PATTERNS. Each word belongs
 * to one archetype only: a word already in ARCHETYPE_PATTERNS is never listed here.
 */
const EXTRA_WORDS: Record<string, RegExp> = {
  watchtower: /^(bench|fixture|checks?|lint|audit|probes?|assert)$/,
  archive: /^(guide|note|readme|changelog|stor(y|ies)|reference|legend|help)$/,
  atelier: /^(style|component|page|hud|views?|render(er|s|ing)?|skins?|themes?|css|panels?|sprites?|canvas|overlay|inspector|tooltips?|camera|palette|icons?|fonts?|labels?|facades?|draw|paint|lighting|animation|widgets?)$/,
  granary: /^(model|migration|stores?|cache|history|snapshots?|index|metrics|stats|telemetry|records?|queue|state)$/,
  powerhouse: /^(script|tool|host|process(es)?|launch(er)?|release|daemon|spawn|shell|install(er)?|watch(er)?|scheduler)$/,
  belfry: /^(plugin|types?|settings|routes?|registry|wire|events?|messages?|bridge|embed|link|sse|rpc|constants)$/,
  foundry: /^(main|mod|layouts?|math|graph|tree|parser|compiler|world|geometry|algorithms?|solver|grouping|routing|streets?|roads?)$/,
};
/** Words in a name, checked archetype by archetype in this order (`render-tests` is a test). */
const NAME_WORDS = ARCHETYPE_PATTERNS.map(({ arch, re }) => ({ arch, test: (w: string) => re.test(w) || EXTRA_WORDS[arch].test(w) }));
const EXT_ARCH: Record<string, string> = {
  md: 'archive', mdx: 'archive', rst: 'archive', txt: 'archive', adoc: 'archive',
  css: 'atelier', scss: 'atelier', html: 'atelier', svg: 'atelier', tsx: 'atelier', jsx: 'atelier', vue: 'atelier', svelte: 'atelier',
  sql: 'granary', csv: 'granary', parquet: 'granary', jsonl: 'granary',
  sh: 'powerhouse', bash: 'powerhouse', ps1: 'powerhouse', mjs: 'powerhouse',
  json: 'belfry', yaml: 'belfry', yml: 'belfry', toml: 'belfry', proto: 'belfry', graphql: 'belfry',
};
/** Folders that only say "code lives here", so they never name what a module inside them does. */
const GENERIC_FOLDERS = new Set(['src', 'lib', 'pkg', 'packages', 'crates', 'app', 'apps', 'internal', 'source', 'sources']);

function nameWords(stem: string) {
  return stem.replace(/([a-z0-9])([A-Z])/g, '$1 $2').toLowerCase().split(/[^a-z0-9]+/).filter(Boolean);
}

/**
 * Archetype of one module in a dependency layout: its own name first, then its file type and nearest
 * meaningful folder, and only then its top folder or a civic house, so every file under `web/` or
 * `crates/` is not one building.
 */
export function moduleArchetype(path: string, seed: number) {
  const segments = grouping.partsAt(String(path || '')).map(baseName).filter(Boolean);
  const base = segments[segments.length - 1] || '';
  return ownArchetype(base) || parentArchetype(segments.slice(1, -1)) || topArchetype(segments[0] || base, seed);
}

function wordArchetype(stem: string) {
  const words = nameWords(stem);
  return NAME_WORDS.find(entry => words.some(entry.test))?.arch;
}

function ownArchetype(base: string) {
  const dot = base.lastIndexOf('.');
  const stem = dot > 0 ? base.slice(0, dot) : base;
  return folderArchetype(stem) || wordArchetype(stem) || (dot > 0 ? EXT_ARCH[base.slice(dot + 1).toLowerCase()] : undefined);
}

function parentArchetype(parents: string[]) {
  for (const seg of parents.map(p => p.toLowerCase()).reverse()) {
    const hit = !GENERIC_FOLDERS.has(seg) && folderArchetype(seg);
    if (hit) return hit;
  }
}

/** Half of the modules nothing names take their top folder's archetype; the other half are civic houses. */
function topArchetype(top: string, seed: number) {
  if (seed % 2) return CIVIC_ARCHS[(seed >>> 1) % CIVIC_ARCHS.length];
  return districtArchetype(top, null, seed);
}

export function districtMaterial(arch: string, masonry: number, townStyle: string) {
  const pal = ARCH_MATERIALS[arch];
  if (pal) return masonry >= 0.7 ? pal[2] : masonry >= 0.35 ? pal[1] : pal[0];
  const base = SETTLEMENT_ARCH[townStyle] || SETTLEMENT_ARCH.guildhall;
  return masonry >= 0.65 ? base.walls[2] : masonry >= 0.35 ? base.walls[1] : base.walls[0];
}

export function archetypeRoofColor(arch: string, fallback: string, seed: number) {
  const pal = ARCH_ROOF_PALETTES[arch];
  return pal ? pal[seed % pal.length] : fallback;
}

/**
 * Each archetype's three silhouettes, picked by the folder's seeded variant. At most one of the three is a
 * plain box, at every tier, so a small folder still wears its archetype instead of collapsing to a shed.
 */
const MAIN_SPEC_BUILDERS: Record<string, (size: BuildingSize) => BuildingVariation> = {
  foundry(m: BuildingSize) {
    const base = { rx: m.r * 1.12, ry: m.r * 0.86 };
    if (m.v === 0) return { ...base, shape: 'forge', roofStyle: 'sawtooth', roofH: 8 + Math.round(m.r * 12), extraPeak: 14 };
    if (m.v === 2) return { ...base, shape: 'lshape', roofStyle: 'gableX', roofH: 8 + Math.round(m.r * 16) };
    return { ...base, roofStyle: m.tier >= 1 ? 'sawtooth' : 'gableX', roofH: 8 + Math.round(m.r * (m.tier >= 1 ? 12 : 16)) };
  },
  atelier(m: BuildingSize) {
    if (m.v === 0) return { rx: m.r * 1.08, ry: m.r * 0.90, shape: 'terrace', roofStyle: 'mansard', roofH: 7 + Math.round(m.r * 15), extraPeak: Math.round(m.h * 0.15) };
    if (m.v === 2) return { rx: m.r * 1.04, ry: m.r * 0.92, shape: 'lshape', roofStyle: 'gableY', roofH: 8 + Math.round(m.r * 16) };
    return { rx: m.r * 0.90, ry: m.r * 1.06, roofStyle: m.tier >= 1 ? 'mansard' : 'hip', roofH: 8 + Math.round(m.r * 15) };
  },
  archive(m: BuildingSize) {
    const base = { rx: m.r * 1.05, ry: m.r * 1.02, roofStyle: 'hip', roofH: 8 + Math.round(m.r * 16) };
    if (m.v === 0) return { ...base, shape: 'rotunda', roofStyle: 'dome', roofH: 10 + Math.round(m.r * 18), extraPeak: 6 };
    if (m.v === 1) return { ...base, shape: 'cloister' };
    return m.tier >= 1 ? { ...base, shape: 'assay', extraPeak: 16 } : base;
  },
  watchtower(m: BuildingSize) {
    if (m.v === 1) {
      return { shape: 'cylinder', rx: m.r * 0.78, ry: m.r * 0.78, tall: Math.round(m.h * 1.32), roofStyle: 'conical', roofH: 10 + Math.round(m.r * 16) };
    }
    if (m.v === 0) return { shape: 'keep', rx: m.r * 0.84, ry: m.r * 0.84, tall: Math.round(m.h * 1.28), roofStyle: 'battlements', roofH: 8 };
    return { rx: m.r * 1.02, ry: m.r * 0.84, tall: Math.round(m.h * 1.12), roofStyle: 'pyramid', roofH: 9 + Math.round(m.r * 16) };
  },
  granary(m: BuildingSize) {
    const base = { rx: m.r * 1.06, ry: m.r * 0.86 };
    if (m.v === 1) {
      return { ...base, shape: 'twin_silo', roofStyle: 'conical', tall: Math.round(m.h * 1.12), roofH: 8 + Math.round(m.r * 14) };
    }
    const shape = m.v === 0 ? 'silo_barn' : 'box';
    return { ...base, shape, roofStyle: 'gambrel', roofH: 9 + Math.round(m.r * 18), extraPeak: shape === 'silo_barn' ? 8 : 0 };
  },
  powerhouse(m: BuildingSize) {
    if (m.v === 0) {
      return { shape: 'watertower', roofStyle: 'conical', tall: Math.round(m.h * 0.86), roofH: 8 + Math.round(m.r * 16), extraPeak: 14 };
    }
    if (m.v === 1) return { rx: m.r * 1.04, ry: m.r * 0.90, shape: 'forge', roofStyle: 'parapet', roofH: 7, extraPeak: 18 };
    return { rx: m.r * 1.06, ry: m.r * 0.88, roofStyle: m.tier >= 1 ? 'sawtooth' : 'parapet', roofH: m.tier >= 1 ? 8 + Math.round(m.r * 12) : 7 };
  },
  belfry(m: BuildingSize) {
    if (m.v === 1) {
      return { shape: 'cylinder', rx: m.r * 0.86, ry: m.r * 0.86, roofStyle: 'dome', roofH: 9 + Math.round(m.r * 17), extraPeak: 6 };
    }
    const shape = m.v === 0 ? 'assay' : 'box';
    return { shape, roofStyle: 'hip', roofH: 8 + Math.round(m.r * 16), extraPeak: shape === 'assay' ? 18 : 0 };
  },
  civic_lhouse: m => ({ shape: m.v === 2 ? 'box' : 'lshape', roofStyle: 'gableX' }),
  civic_gableY: m => ({ rx: m.r * 0.90, ry: m.r * 1.08, shape: ['box', 'terrace', 'lshape'][m.v], roofStyle: 'gableY', extraPeak: m.v === 1 ? Math.round(m.h * 0.15) : 0 }),
  civic_barn: m => ({ rx: m.r * 1.06, ry: m.r * 0.86, shape: ['box', 'silo_barn', 'lshape'][m.v], roofStyle: 'gambrel', extraPeak: m.v === 1 ? 8 : 0 }),
  civic_tower: m => ({
    shape: m.v === 2 ? 'box' : 'cylinder',
    rx: m.r * 0.86,
    ry: m.r * 0.86,
    tall: Math.round(m.h * 1.15),
    roofStyle: m.v === 2 ? 'pyramid' : 'conical',
  }),
};

const NO_CHIMNEY_SHAPES = new Set(['watertower', 'twin_silo', 'forge', 'cylinder']);

function hasMainChimney(spec: Subdivision, shape: string) {
  if (NO_CHIMNEY_SHAPES.has(shape) || spec.arch === 'watchtower') return false;
  return spec.arch === 'foundry' || spec.arch === 'powerhouse' || spec.n >= 4000;
}

function storyExtraPeak(stories: number, tall: number) {
  if (stories >= 3) return Math.round(tall * 0.56);
  if (stories >= 2) return Math.round(tall * 0.34);
  return 0;
}

function mainDefaults(spec: Subdivision, ov: BuildingVariation, rnd: () => number) {
  // Keep each folder's seeded outbuildings stable across main-building variants.
  const depth = spec.mainR * (0.88 + rnd() * 0.24);
  const gable = rnd() > 0.5 ? 'gableX' : 'gableY';
  return {
    rx: ov.rx ?? spec.mainR,
    ry: ov.ry ?? depth,
    tall: ov.tall ?? spec.mainH,
    roofH: ov.roofH ?? (5 + Math.round(spec.mainR * 22)),
    shape: ov.shape || 'box',
    roofStyle: ov.roofStyle || gable,
  };
}

function buildMainSub(spec: Subdivision, rnd: () => number) {
  const builder = MAIN_SPEC_BUILDERS[spec.arch];
  const ov = builder ? builder({ r: spec.mainR, h: spec.mainH, tier: spec.tier, v: spec.v }) : {};
  const d = mainDefaults(spec, ov, rnd);
  const peakZ = (spec.masonry >= 0.45 ? 3 : 0) + d.tall + d.roofH + storyExtraPeak(spec.stories, spec.mainH) + (ov.extraPeak || 0);
  return {
    x: spec.px, y: spec.py, ...d,
    arch: spec.arch, tier: spec.tier, townStyle: spec.townStyle, seed: spec.seed, variant: spec.v,
    chimney: hasMainChimney(spec, d.shape), stories: spec.stories, masonry: spec.masonry,
    fresh: spec.fresh, roof: spec.baseRoof, isMain: true, peakZ,
  };
}

const INNER_RING_ORDER = [0, 2, 1, 3];
const OUTER_RING_ORDER = [0, 2, 4, 1, 3];

function satelliteGeometry(spec: Subdivision, s: number, ringAngle0: number, rnd: () => number) {
  const outer = s >= 5;
  const slotPos = outer ? OUTER_RING_ORDER[(s - 5) % 5] : INNER_RING_ORDER[(s - 1) % 4];
  const ringSlots = outer ? 5 : 4;
  const a = ringAngle0 + (outer ? 0.55 : 0) + slotPos * (Math.PI * 2 / ringSlots) + (rnd() - 0.5) * 0.28;
  const dist = spec.mainR + (outer ? 1.05 + spec.weight * 0.35 : 0.48 + spec.weight * 0.22) + rnd() * 0.24;
  const sr = (outer ? 0.17 : 0.16) + rnd() * 0.08 + spec.weight * (outer ? 0.22 : 0.30);
  const sh = Math.round(4 + rnd() * 4 + spec.weight * (outer ? 28 : 38));
  return { x: spec.px + Math.cos(a) * dist, y: spec.py + Math.sin(a) * dist, sr, ry: sr * (0.85 + rnd() * 0.3), sh };
}

function satRoofMeta(spec: Subdivision, s: number) {
  const satRoofs = SAT_ROOFS[spec.arch] || ['gableX', 'gableY', 'hip', 'gambrel', 'pyramid'];
  const roofStyle = satRoofs[(spec.seed + s) % satRoofs.length];
  const shape = (spec.arch === 'granary' && roofStyle === 'conical') ? 'cylinder' : 'box';
  const chimney = s === 1 && shape === 'box' && (spec.arch === 'foundry' || spec.n >= 35000);
  return { roofStyle, shape, chimney };
}

function buildSatelliteSub(spec: Subdivision, s: number, ringAngle0: number, rnd: () => number) {
  const geo = satelliteGeometry(spec, s, ringAngle0, rnd);
  const meta = satRoofMeta(spec, s);
  const sRoofH = 5 + Math.round(geo.sr * 18);
  const sStories = spec.n >= 220000 && s <= 2 ? 2 : 1;
  const peakZ = (spec.masonry >= 0.56 ? 3 : 0) + geo.sh + sRoofH + storyExtraPeak(sStories, geo.sh);
  return {
    x: geo.x, y: geo.y, rx: geo.sr, ry: geo.ry, tall: geo.sh, roofH: sRoofH,
    roofStyle: meta.roofStyle, shape: meta.shape, chimney: meta.chimney,
    arch: spec.arch, tier: Math.max(0, spec.tier - 1), townStyle: spec.townStyle,
    seed: spec.seed + s * 17, stories: sStories, masonry: Math.max(0, spec.masonry - 0.14),
    fresh: spec.fresh && s === spec.count - 1, roof: shade(spec.baseRoof, (s % 2 ? 10 : -12)), isMain: false, peakZ,
  };
}

function childBuildingPos(idx: number, opts: { px: number; py: number; mainR: number; r: number; count: number; rnd: () => number }) {
  if (idx === 0) return { x: opts.px, y: opts.py };
  if (idx >= 10) {
    const ringTotal = Math.max(1, opts.count - 10);
    const a = amphitheaterAngle(idx - 10, ringTotal, (opts.rnd() - 0.5) * 0.16);
    const dist = opts.mainR + opts.r + 2.55 + (idx - 10) * 0.20;
    return { x: opts.px + Math.cos(a) * dist, y: opts.py + Math.sin(a) * dist };
  }
  const outer = idx >= 5;
  const ringRank = outer ? idx - 5 : idx - 1;
  const ringTotal = outer ? Math.min(5, Math.max(1, opts.count - 5)) : Math.min(4, Math.max(1, opts.count - 1));
  const a = amphitheaterAngle(ringRank, ringTotal, (opts.rnd() - 0.5) * 0.18);
  const dist = opts.mainR + opts.r + (outer ? 1.65 : 0.78);
  return { x: opts.px + Math.cos(a) * dist, y: opts.py + Math.sin(a) * dist };
}

/** Wall height of one storey: a lone folder beside its town hall stays a house, never a roof on the ground. */
const STOREY_H = 14;
/** Squat cottage floor for small sub-modules inside a cluster so negative space amplifies landmark scale. */
const COTTAGE_H = 9;
const MIN_SCALE_LOC = 80;
const FOOTPRINT_CAP_LOC = 80_000;
const LOC_LOG_SPAN = Math.log2(FOOTPRINT_CAP_LOC / MIN_SCALE_LOC);
/** Isometric back-of-screen direction (`x + y` minimum in `P(x, y, z)`), where tall buildings never block front neighbors. */
const ISO_BACK_ANGLE = (-3 * Math.PI) / 4;

/** Lines one file of prose, config or protocol is worth when the line counter skips its folder (docs, planning, contracts). */
const FILE_LOC = 180;

/** Lines a module counts for: its own count, or its files when the counter reports none. */
export function moduleLoc(loc: number | undefined, files: number | undefined) {
  const n = Math.max(0, Number(loc || 0));
  return n > 0 ? n : Math.max(0, Number(files || 0)) * FILE_LOC;
}

/**
 * Normalized log-power curve across 80 -> 80k LOC (`w` in [0, 1] for footprints) with gentle continued
 * vertical rise (`v`) above 80k so massive monorepo modules still differentiate without forming occlusion walls.
 */
function moduleSizeCurve(loc: number) {
  const s = Math.max(0, Math.log2(Math.max(MIN_SCALE_LOC, loc) / MIN_SCALE_LOC) / LOC_LOG_SPAN);
  const w = Math.pow(Math.min(1, s), 1.18);
  const v = s > 1 ? 1 + (s - 1) * 0.42 : w;
  return { w, v };
}

/** Shared ground radius from LOC so folder buildings and village/cluster layouts obey one sizing scale. */
export function moduleFootprintRadius(loc: number, isMain: boolean) {
  const { w } = moduleSizeCurve(loc);
  return isMain ? 0.46 + w * 0.38 : 0.25 + w * 0.49;
}

/** Modest height-aware clearance around tall multi-storey landmarks so they do not bury short neighbors or bloat town density. */
export function buildingClearance(rx: number, ry: number, peakZ: number, pad = 0.14) {
  return Math.hypot(rx, ry) + pad + Math.min(0.18, Math.max(0, peakZ - 48) * 0.0025);
}

/**
 * Fan ranked siblings symmetrically from isometric north-west (back) to south-east (front) while
 * leaving the dead-center `-3π/4` shadow corridor behind the center landmark clear.
 */
export function amphitheaterAngle(rank: number, total: number, jitter = 0) {
  if (total <= 1) return ISO_BACK_ANGLE - Math.PI / 3 + jitter;
  const delta = (Math.PI * 2) / total;
  const side = rank % 2 === 0 ? -1 : 1;
  const slot = Math.floor(rank / 2) + 0.5;
  return ISO_BACK_ANGLE + side * slot * delta + jitter;
}

/** Minimum wall heights for stepped upper storeys, shared by sizing and box-district rendering. */
export const TWO_STOREY_MIN_H = 21;
export const THREE_STOREY_MIN_H = 36;

/** Actual storeys drawn for a building given its assigned count and current (possibly ruined) wall height. */
export function drawnStories(stories: number, effTall: number): 1 | 2 | 3 {
  if (stories >= 3 && effTall >= THREE_STOREY_MIN_H) return 3;
  if (stories >= 2 && effTall >= TWO_STOREY_MIN_H) return 2;
  return 1;
}

function childBuildingScale(cLoc: number, isMain: boolean, seed = 0) {
  const { w, v } = moduleSizeCurve(cLoc);
  // Subtle organic texture (±4%) without letting smaller neighbors randomly out-height larger ones.
  const jitter = 0.96 + ((seed >>> 4) % 9) / 100;
  const baseH = isMain ? STOREY_H : COTTAGE_H;
  const spanH = isMain ? 46 : 44;
  const h = Math.max(baseH, Math.round((baseH + v * spanH) * jitter));
  return {
    cWeight: locWeight(cLoc),
    tier: cLoc >= 4000 ? 2 : cLoc >= 250 ? 1 : 0,
    masonry: Math.max(0, Math.min(1, (w - 0.18) / 0.55)),
    r: moduleFootprintRadius(cLoc, isMain),
    h,
    stories: cLoc >= 20000 && h >= THREE_STOREY_MIN_H ? 3 : cLoc >= 3000 && h >= TWO_STOREY_MIN_H ? 2 : 1,
  };
}

function buildRealChildSub(
  child: FolderChild,
  idx: number,
  opts: { px: number; py: number; mainR: number; ratio: number; count: number; fresh: boolean; folderStack?: string | null; townStyle: string },
): Building {
  const cLoc = Math.max(80, Math.round(moduleLoc(child.loc, child.files) * opts.ratio));
  const cSeed = strSeed(child.path + ':bldg');
  const rnd = prng(cSeed);
  const arch = districtArchetype(child.name, child.stack || opts.folderStack, strSeed(child.name));
  const baseRoof = archetypeRoofColor(arch, PALETTES.districtRoofs[strSeed(child.path) % PALETTES.districtRoofs.length], cSeed);
  const isMain = idx === 0;
  const sz = childBuildingScale(cLoc, isMain, cSeed);
  const { x, y } = childBuildingPos(idx, { px: opts.px, py: opts.py, mainR: opts.mainR, r: sz.r, count: opts.count, rnd });
  const spec: Subdivision = {
    px: x, py: y, n: cLoc, weight: sz.cWeight, tier: sz.tier, arch, count: 1, masonry: sz.masonry,
    baseRoof, mainR: sz.r, mainH: sz.h, stories: sz.stories, fresh: opts.fresh && isMain,
    townStyle: opts.townStyle, seed: cSeed, v: strSeed(child.path + ':v') % 3,
  };
  return { ...buildMainSub(spec, rnd), isMain, module: { path: child.path, label: child.name, loc: child.loc, files: child.files } };
}

function buildDistrictSubsList(
  spec: Subdivision,
  opts: { name: string; folderStack: string | null; children?: FolderChild[]; totalLoc?: number; ringAngle0: number; rnd: () => number },
): Building[] {
  const { name, folderStack, children, totalLoc, ringAngle0, rnd } = opts;
  if (children && children.length >= 2) {
    const shown = children.slice(0, 14);
    const ratio = totalLoc && totalLoc > 0 ? Math.max(0.25, Math.min(1, spec.n / totalLoc)) : 1;
    const firstLoc = Math.max(80, Math.round(moduleLoc(shown[0].loc, shown[0].files) * ratio));
    const firstR = childBuildingScale(firstLoc, true).r;
    return shown.map((child, idx) =>
      buildRealChildSub(child, idx, { px: spec.px, py: spec.py, mainR: firstR, ratio, count: shown.length, fresh: spec.fresh, folderStack, townStyle: spec.townStyle }),
    );
  }
  const mod = { path: name, label: name, loc: spec.n };
  if (children) return [{ ...buildMainSub(spec, rnd), module: mod }];
  const subs: Building[] = [{ ...buildMainSub(spec, rnd), module: mod }];
  for (let s = 1; s < spec.count; s++) subs.push(buildSatelliteSub(spec, s, ringAngle0, rnd));
  return subs;
}

export function buildDistrictSubBuildings(opts: {
  name: string; px: number; py: number; loc: number; files?: number; fresh: boolean;
  folderStack?: string | null; townStyle?: string; children?: FolderChild[]; totalLoc?: number;
}) {
  const { name, px, py, loc, files, fresh, folderStack = null, townStyle = 'guildhall', children, totalLoc } = opts;
  const seed = strSeed(name + ':quarter');
  const rnd = prng(seed);
  const n = moduleLoc(loc, files);
  const weight = locWeight(n);
  const arch = districtArchetype(name, folderStack, strSeed(name));
  const count = Math.max(1, Math.min(10, Math.round(0.65 + weight * 6.8)));
  const baseRoof = archetypeRoofColor(arch, PALETTES.districtRoofs[strSeed(name) % PALETTES.districtRoofs.length], seed);
  // A folder drawn as one building is never smaller than the same folder in a cluster, so a small folder is still a house.
  const { tier, masonry, r: mainR, h: mainH, stories } = childBuildingScale(Math.max(80, n), true, strSeed(name + ':bldg'));
  const spec = { px, py, n, weight, tier, arch, count, masonry, baseRoof, mainR, mainH, stories, fresh, townStyle, seed, v: strSeed(name + ':v') % 3 };
  const subs = buildDistrictSubsList(spec, { name, folderStack, children, totalLoc, ringAngle0: rnd() * Math.PI * 2, rnd });
  const ground = new GroundSpace();
  const realMulti = Boolean(children && children.length >= 2);
  const pad = realMulti ? 0.54 : 0.17;
  let radius = 0.38;
  for (const sub of subs) {
    const r = realMulti ? buildingClearance(sub.rx, sub.ry, sub.peakZ, pad) : Math.hypot(sub.rx, sub.ry) + pad;
    const at = ground.place(sub, r, Math.atan2(sub.y - py, sub.x - px));
    sub.x = at.x; sub.y = at.y;
    radius = Math.max(radius, Math.hypot(at.x - px, at.y - py) + Math.hypot(sub.rx, sub.ry) + 0.22);
  }
  return { subs, weight, masonry, arch, radius };
}

/**
 * One module's building in a dependency layout, drawn by the same archetype builders as folder buildings.
 * The layout fixes its position and footprint; the module's own name picks the archetype and its lines
 * (or importers) set walls, storeys and detail. The caller sets position and town style per epoch.
 */
export function buildModuleBuilding(opts: { path: string; rx: number; ry: number; loc: number; files?: number; isMain: boolean }): Building {
  const { path, rx, ry, isMain } = opts;
  const seed = strSeed(path + ':bldg');
  const rnd = prng(seed);
  const arch = moduleArchetype(path, strSeed(path));
  const n = Math.max(80, moduleLoc(opts.loc, opts.files));
  const sz = childBuildingScale(n, isMain, seed);
  const baseRoof = archetypeRoofColor(arch, PALETTES.districtRoofs[strSeed(path) % PALETTES.districtRoofs.length], seed);
  const spec: Subdivision = {
    px: 0, py: 0, n, weight: sz.cWeight, tier: sz.tier, arch, count: 1, masonry: sz.masonry,
    baseRoof, mainR: rx, mainH: sz.h, stories: sz.stories, fresh: false,
    townStyle: 'guildhall', seed, v: strSeed(path + ':v') % 3,
  };
  const b = buildMainSub(spec, rnd);
  // Archetype proportions never spill past the footprint the layout reserved.
  const fit = Math.min(1, Math.hypot(rx, ry) / Math.hypot(b.rx, b.ry));
  return { ...b, rx: b.rx * fit, ry: b.ry * fit, isMain };
}
