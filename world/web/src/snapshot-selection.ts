/** Keep inspection identity separate from live membership and array ordering. */
import { factoryById } from './repository-bindings.js';
import type { AppState } from './world-types';

function restoreSelectionDetail(state: AppState, ins: NonNullable<AppState['inspect']>, laneName: string | undefined) {
  if (laneName && ins.kind === 'site') {
    const index = factoryById(state.factories, ins.townId)?.lanes?.findIndex(l => l.lane === laneName);
    if (index != null && index >= 0) ins.k = index;
  }
  if (ins.kind === 'folder') {
    const name = ins.folder.name;
    ins.folder = factoryById(state.factories, ins.townId)?.folders?.find(f => f.name === name) || ins.folder;
  }
}

function removedHostedRun(state: AppState, selection: NonNullable<AppState['inspect']>) {
  if (selection.kind !== 'expedition' || selection.exp.runDetails?.source !== 'hosted') return false;
  const sameRun = (item: { run: string }) => item.run === selection.exp.run;
  return !state.expeditions.some(sameRun) && !state.expeditionTimeline?.some(sameRun);
}

export function preserveInspection(state: AppState, closeInspect: () => void) {
  const factories = state.factories;
  const focused = factoryById(factories, state.focusTownId);
  const ins = state.inspect;
  const selected = ins?.townId == null ? undefined : factoryById(factories, ins.townId);
  const laneName = ins?.kind === 'site' ? selected?.lanes?.[ins.k]?.lane : undefined;
  if (ins) {
    ins.lastFactory = selected || ins.lastFactory;
    ins.lastAgent = state.externalAgents.find(a => a.id === ins.agentId) || ins.lastAgent;
  }
  return () => {
    if (focused && !factoryById(state.factories, state.focusTownId)) state.focusTownId = '';
    if (!ins) return;
    if (removedHostedRun(state, ins)) return closeInspect();
    if (!selected) return;
    if (!factoryById(state.factories, ins.townId)) {
      closeInspect();
      return;
    }
    restoreSelectionDetail(state, ins, laneName);
  };
}
