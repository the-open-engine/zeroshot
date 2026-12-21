import { harnessCatalog } from './harness-catalog';
/** Reference copy uses the map's role, road, and harness registries. */
import { ROAD_GRADES, VITALITY_DEAD_DAYS } from './constants';
import type { WorldCapabilities } from './types';

export const LEGEND_DISTRICTS = [
  { name: 'src', label: 'Core', detail: 'Runtime, services and libraries', arch: 'foundry' },
  { name: 'web', label: 'UI', detail: 'Frontend, apps and components', arch: 'atelier' },
  { name: 'docs', label: 'Docs', detail: 'Documentation and knowledge', arch: 'archive' },
  { name: 'tests', label: 'Tests', detail: 'Tests, checks and benchmarks', arch: 'watchtower' },
  { name: 'data', label: 'Data', detail: 'Storage, models and pipelines', arch: 'granary' },
  { name: 'infra', label: 'Infrastructure', detail: 'Deployments, tools and CLI', arch: 'powerhouse' },
  { name: 'protocol', label: 'Protocol', detail: 'Schemas, contracts and plugins', arch: 'belfry' },
  { name: 'misc', label: 'General', detail: 'Other folders and modules', arch: 'general' },
] as const;

export const LEGEND_ROADS = Object.entries(ROAD_GRADES).map(([grade, road]) => ({
  grade: Number(grade), label: road.label,
  detail: Number(grade) === 3 ? 'A Git submodule link' : ['Light cross-repository references', 'More cross-repository references', 'Strong cross-repository references'][Number(grade)],
}));

export function legendHarnesses() {
  return harnessCatalog().map(d => ({ id: d.id, label: d.name, color: d.style.color }));
}

export const LAYOUT_NOTES = [
  { label: 'Folders', detail: 'Files follow their directories. More lines of code grow larger buildings.' },
  { label: 'Dependencies', detail: 'Files form dependency clusters around a main file. More importers grow a wider footprint, more lines raise taller walls, and a file name picks its kind of building. In a replay, clusters appear as their files do and rise as their code grows. Towns without dependency data keep their folders.' },
];

export const DORMANCY_NOTE = `Activity fades with time. After ${VITALITY_DEAD_DAYS} days without activity, settlements reach full dormancy. Ruins describe inactivity, not build failures.`;

type ShortcutRow = readonly [keys: string, detail: string, requires?: 'recording'];

/** Every shortcut World knows. A row naming a capability only works, and is only listed, when the host grants it. */
export const SHORTCUT_GROUPS: readonly { title: string; rows: readonly ShortcutRow[] }[] = [
  { title: 'Navigate', rows: [
    ['⌘K / Ctrl+K / /', 'Search settlements, graph profiles and commands'],
    ['← / →', 'Select the previous or next visible settlement'],
    ['Double-click', 'Zoom into a district or nested module. Empty map fits all'],
    ['Scroll / pinch', 'Zoom around the pointer or touch midpoint'],
    ['Drag', 'Pan the map with a mouse or one finger'],
    ['Click / tap', 'Select a map item or open a graph profile’s factory floor'],
  ] },
  { title: 'Replay', rows: [
    ['Space', 'Play or pause when history is available, unless recording'],
    ['[ / ]', 'Set trim start or end at the playhead, unless recording'],
    ['R', 'Start or stop recording when history is available', 'recording'],
    ['L', 'Toggle looping during replay'],
  ] },
  { title: 'Display and help', rows: [
    ['S', 'Cycle themes, including while this reference is open'],
    ['Esc', 'Close this reference. On the map, stop recording, close a menu or clear a selection, then fit all'],
    ['?', 'Toggle map legend and keyboard shortcuts'],
  ] },
];

export function shortcutGroups(capabilities: Pick<WorldCapabilities, 'recording'>) {
  return SHORTCUT_GROUPS.map(group => ({ ...group, rows: group.rows.filter(([, , requires]) => !requires || capabilities[requires]) }))
    .filter(group => group.rows.length);
}

/** Shift is allowed because most keyboard layouts need it to produce ?. */
export function isReferenceShortcut(ev: Pick<KeyboardEvent, 'key' | 'metaKey' | 'ctrlKey' | 'altKey' | 'repeat' | 'isComposing'>, typing: boolean) {
  return ev.key === '?' && !typing && !ev.metaKey && !ev.ctrlKey && !ev.altKey && !ev.repeat && !ev.isComposing;
}
