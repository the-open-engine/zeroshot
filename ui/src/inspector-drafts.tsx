import { createContext, useContext, useEffect, useState, type ReactNode } from 'react';
import { allNodes, bindingFor, executable, type Document } from './domain';
import type { Selection } from './mcp';
import { useNumericDrafts } from './numeric-drafts';
import { usePendingText } from './pending-edits';

type Draft = {
  key: string;
  rows: Map<string, { custom: string; base?: Selection[string] }>;
};

const context = createContext<{
  draft: Draft;
  update: (draft: Draft) => void;
  rename: (name: string) => void;
} | null>(null);

export function useMcpDraft() {
  const value = useContext(context);
  if (!value) throw new Error('MCP fields require a document draft.');
  return value;
}

export function useInspectorDrafts() {
  const numeric = useNumericDrafts();
  const mcp = useMcpDraft();
  return {
    pendingMcp: !!mcp.draft.key || mcp.draft.rows.size > 0,
    rename(before: string, after: string) {
      numeric.rename(before, after);
      mcp.rename(after);
    },
  };
}

/** The inspector may close or switch nodes while a tool selection is incomplete. */
export function McpDraftProvider({
  document,
  node,
  children,
}: {
  document: Document;
  node: string;
  children: ReactNode;
}) {
  const [drafts, setDrafts] = useState(() => new Map<string, Draft>());
  usePendingText(drafts.size > 0);

  useEffect(() => {
    setDrafts((previous) => {
      if (!previous.size) return previous;
      const agents = new Set(
        allNodes(document.graph.root)
          .filter(executable)
          .map((item) => item.name)
      );
      const next = new Map(previous);
      for (const [name, draft] of previous) {
        const binding = bindingFor(document.runtime, name);
        if (!agents.has(name) || binding?.kind !== 'agent') {
          next.delete(name);
          continue;
        }
        const rows = new Map(draft.rows);
        for (const [key, row] of rows) {
          const saved =
            binding.mcp && Object.hasOwn(binding.mcp, key) ? binding.mcp[key] : undefined;
          if (JSON.stringify(saved) !== JSON.stringify(row.base)) rows.delete(key);
        }
        if (!draft.key && !rows.size) next.delete(name);
        else if (rows.size !== draft.rows.size) next.set(name, { ...draft, rows });
      }
      return next;
    });
  }, [document]);

  const draft: Draft = drafts.get(node) ?? { key: '', rows: new Map() };
  function update(value: Draft) {
    const next = new Map(drafts);
    if (value.key || value.rows.size) next.set(node, value);
    else next.delete(node);
    setDrafts(next);
  }
  function rename(name: string) {
    if (!drafts.has(node)) return;
    const next = new Map(drafts);
    next.delete(node);
    next.set(name, draft);
    setDrafts(next);
  }
  return <context.Provider value={{ draft, update, rename }}>{children}</context.Provider>;
}
