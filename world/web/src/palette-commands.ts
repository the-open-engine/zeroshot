import { layers } from './layers/registry';
import { LAYOUT_OPTIONS, dependenciesUnavailable } from './village-layouts/controls';
import { LIGHTING_OPTIONS } from './lighting/mood';
import { resolvedLabelMode, type FilterActions } from './filter-actions';
import type { WorldApp } from './app-types';
import type { SearchEntry } from './palette-search';
import { timelineSpan } from './timeline-state';

export interface PaletteCommand {
  id: string;
  label: string | (() => string);
  keywords?: string;
  available?(): boolean;
  disabled?(): string | undefined;
  run(): void;
}
/** Features can register commands with live availability checks and stable identities. */
export function createCommandRegistry() {
  const commands = new Map<string, PaletteCommand>();
  return {
    register(command: PaletteCommand) { commands.set(command.id, command); return () => commands.delete(command.id); },
    entries(): SearchEntry[] {
      return [...commands.values()].filter(c => !c.available || c.available()).map(c => ({
        id: `command:${c.id}`, section: 'Commands', label: typeof c.label === 'function' ? c.label() : c.label,
        detail: c.disabled?.() ?? '', disabled: c.disabled?.(), keywords: c.keywords, run: c.run,
      }));
    },
  };
}

export function skinCommands(skins: Pick<WorldApp['skins'], 'getChoices' | 'selectSkin'>): SearchEntry[] {
  return skins.getChoices().map(({ id, name }) => ({
    id: `command:skin-${id}`, section: 'Commands', label: `Switch theme · ${name}`, detail: '', keywords: `skin theme appearance ${id}`,
    run: () => { void skins.selectSkin(id); },
  }));
}

export function registerCoreCommands(app: WorldApp, registry: ReturnType<typeof createCommandRegistry>, filters: FilterActions) {
  const register = registry.register;
  for (const layer of layers()) for (const command of layer.commands?.(app) ?? []) register(command);
  register({ id: 'reference', label: 'Map legend and keyboard shortcuts', keywords: 'help reference guide ?', run: () => app.hud.toggleReference() });
  register({ id: 'fit-all', label: 'Fit all', keywords: 'overview map', run: () => { app.viewport.fitAll(); } });
  register({
    id: 'showAllLabels',
    label: () => `Labels · ${resolvedLabelMode(app.state)}`,
    keywords: 'labels names folders stations pills quiet minimal off display',
    run: filters.toggleLabels,
  });
  register({
    id: 'showTooltips',
    label: () => `Tooltips · ${app.state.showTooltips !== false ? 'on' : 'off'}`,
    keywords: 'tooltips hover cards hints display',
    run: filters.toggleTooltips,
  });
  for (const { value, label } of LIGHTING_OPTIONS) register({
    id: `lighting-${value}`, label: `Lighting · ${label}`, keywords: 'display mood atmosphere glow',
    run: () => filters.setLightingMode(value),
  });
  for (const { value, label } of LAYOUT_OPTIONS) register({
    id: `layout-${value}`, label: `Layout · ${label}`, keywords: 'display grouping map',
    disabled: () => value === 'dependencies' ? dependenciesUnavailable(app.state) : undefined,
    run: () => filters.setVillageLayout(value),
  });
  register({ id: 'snapshot', label: 'Save PNG snapshot', keywords: 'capture image screenshot retina',
    available: () => app.snapshot.available(), run: () => { void app.snapshot.capture(); } });
  register({ id: 'snapshot-stamp', label: () => `PNG repo/date stamp · ${app.state.snapshotStamp ? 'on' : 'off'}`,
    available: () => app.state.capabilities.recording, run: () => app.snapshot.setStamp(!app.state.snapshotStamp) });
  register({ id: 'follow-action', label: () => app.state.followSuspended ? 'Resume follow action' : `Follow action · ${app.state.followAction ? 'on' : 'off'}`,
    keywords: 'camera cinematic replay recording', run: () => app.state.followSuspended ? app.replay.resume() : app.replay.toggleFollow() });
  register({ id: 'zen', label: () => `${app.state.zenMode ? 'Exit' : 'Enter'} Zen mode (Z)`,
    keywords: 'kiosk hide display chrome', run: () => app.zen.toggle() });
  register({ id: 'record', label: () => app.state.tlRecording ? 'Stop recording timelapse' : 'Record timelapse',
    available: () => app.state.capabilities.recording && !!timelineSpan(app.state),
    run: () => { if (app.state.tlRecording) app.recorder.stopRecording(); else app.recorder.startRecording(); } });
}
