/** Which run or station of one compound the pointer or inspector is on. Resolved per frame by lookup only. */
import type { AppState, Selection } from '../../world-types';
import type { FloorStation, ProfileFactory } from './model';
import type { Belt } from './routes';
import { beltKey } from './routes';
import type { RunUnit } from './units';

export interface Focus {
  /** A run traced from its courtyard unit up to its stations. */
  unit?: RunUnit;
  /** A station whose courtyard units are picked out. */
  station?: string;
  /** Whether `station` comes from the inspector rather than the pointer. */
  selected?: boolean;
}

function fromSelection(sel: Selection | null, item: ProfileFactory): Focus | null {
  if (!sel) return null;
  if (sel.kind === 'layer:profile-station' && sel.itemId === item.key) return sel.step ? { station: sel.step } : null;
  if (sel.kind !== 'expedition' || !sel.exp) return null;
  const unit = item.units.find(u => u.run.run === sel.exp!.run);
  if (!unit) return null;
  return sel.step ? { station: sel.step } : { unit };
}

/** The pointer wins over the inspector, so hovering another run traces it without a click. */
export function factoryFocus(state: AppState, item: ProfileFactory): Focus {
  const hovered = fromSelection(state.hovered, item);
  if (hovered) return hovered;
  const picked = fromSelection(state.inspect, item);
  return picked ? { ...picked, selected: !!picked.station } : {};
}

export function stationLit(focus: Focus, node: FloorStation) {
  const { unit } = focus;
  if (!unit) return true;
  return [unit.nodes, unit.rejected, unit.repairing, unit.accepted].some(names => names.includes(node.name));
}

export function beltLit(focus: Focus, belt: Belt) {
  if (focus.unit) return focus.unit.edges.includes(beltKey(belt));
  if (focus.station) return belt.from === focus.station || belt.to === focus.station;
  return true;
}

export function unitLit(focus: Focus, unit: RunUnit) {
  if (focus.unit) return focus.unit === unit;
  if (focus.station) return unit.nodes.includes(focus.station);
  return true;
}

export type Verdict = 'rejected' | 'repairing' | 'accepted' | 'active' | '';

/** One run's verdicts while it is traced, otherwise only an unambiguous single run's. */
export function verdictAt(focus: Focus, node: FloorStation): Verdict {
  const unit = focus.unit;
  if (!unit) return node.rejected ? 'rejected' : node.repairing ? 'repairing' : node.accepted ? 'accepted' : node.runs.length ? 'active' : '';
  if (unit.rejected.includes(node.name)) return 'rejected';
  if (unit.repairing.includes(node.name)) return 'repairing';
  if (unit.accepted.includes(node.name)) return 'accepted';
  return unit.nodes.includes(node.name) ? 'active' : '';
}
