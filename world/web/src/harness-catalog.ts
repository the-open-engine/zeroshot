import type { HarnessStyle, HarnessIdentity, HarnessDescriptor } from './generated/snapshot';
export type { HarnessStyle, HarnessIdentity, HarnessDescriptor } from './generated/snapshot';

let catalog: HarnessDescriptor[] = [];
const modelColors = new Map<string, string | null>();
let styles = new Map<string, HarnessStyle>();

export function setHarnessCatalog(descriptors: HarnessDescriptor[] = []) {
  catalog = descriptors;
  modelColors.clear();
  styles = new Map(descriptors.map(d => [d.id.toLowerCase(), { name: d.label, ...d.style }]));
}
export function harnessCatalog() { return catalog; }
export function harnessStyle(id: string) { return styles.get(id.toLowerCase()); }
export function modelHarnessColor(model: string): string | null {
  const lower = model.toLowerCase();
  if (!modelColors.has(lower)) modelColors.set(lower, catalog.find(d => d.models?.some(m => lower.includes(m.toLowerCase())))?.style.color ?? null);
  return modelColors.get(lower)!;
}
