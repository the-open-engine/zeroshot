import type { Factory } from './factory-types.js';

/** Display names can swap when discovery order changes; auto repos belong to their root. */
export function settlementIdentity(factory: Factory | undefined): string {
  if (!factory) return '';
  return factory.auto && factory.kind === 'repo' && factory.repoRoot ? factory.repoRoot : factory.factory;
}
