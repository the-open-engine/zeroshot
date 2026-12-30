import { bindingFor, type Binding, type Document } from './domain';

export type Selection = NonNullable<Binding['mcp']>;
export type McpOption = {
  key: string;
  tools?: string[];
  source?: 'personal' | 'org';
  account?: 'user' | 'shared';
};

export function validMcpCatalog(value: unknown): boolean {
  if (value === undefined) return true;
  if (!Array.isArray(value)) return false;
  const seen = new Set();
  for (const entry of value) {
    if (!entry || typeof entry.key !== 'string' || !entry.key || seen.has(entry.key)) return false;
    seen.add(entry.key);
    if (entry.source !== undefined && !['personal', 'org'].includes(entry.source)) return false;
    if (entry.account !== undefined && !['user', 'shared'].includes(entry.account)) return false;
    if (
      entry.tools !== undefined &&
      (!Array.isArray(entry.tools) ||
        !entry.tools.every((name: unknown) => typeof name === 'string' && name.length > 0))
    )
      return false;
  }
  return true;
}

export function withMcp(doc: Document, name: string, selection: Selection): Document {
  const binding = bindingFor(doc.runtime, name);
  if (binding?.kind !== 'agent') throw new Error('Select an agent for MCP tools.');
  const next: Binding = { ...binding, mcp: selection };
  if (!Object.keys(selection).length) delete next.mcp;
  return { ...doc, runtime: { ...doc.runtime, nodes: { ...doc.runtime.nodes, [name]: next } } };
}
