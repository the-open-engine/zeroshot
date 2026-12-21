/** Load presentation directly from the real descriptors, without a second built-in palette. */
import { readFileSync, readdirSync } from 'node:fs';
import { setHarnessCatalog, type HarnessDescriptor, type HarnessStyle } from '../src/harness-catalog';
const root = new URL('../../core/src/agents/harnesses/builtin/', import.meta.url);
export function readDescriptor(path: URL): HarnessDescriptor {
  const raw = readFileSync(path, 'utf8');
  const field = (key: string) => JSON.parse(raw.match(new RegExp(`^${key} = (.+)$`, 'm'))![1]);
  return { id: field('id'), name: field('name'), label: field('label'), models: raw.includes('models =') ? field('models') : [],
    style: { color: field('color'), cloak: field('cloak'), glow: field('glow') } };
}
export const harnessDescriptors = readdirSync(root).filter(n => n.endsWith('.toml')).map(name => readDescriptor(new URL(name, root)));
setHarnessCatalog(harnessDescriptors);
export const HARNESS_STYLE: Record<string, HarnessStyle> = Object.fromEntries(harnessDescriptors.map(d => [d.id, { name: d.label, ...d.style }]));
