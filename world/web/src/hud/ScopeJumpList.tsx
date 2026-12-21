/** Default jump-list view inside the scope switcher popover, with collapsed discovered/hidden disclosure. */
import { factoryLabel } from '../factory-types.js';
import { type TownId, factoryById } from '../repository-bindings.js';
import { ChevronDown, ChevronRight, Plus, Search, SlidersHorizontal } from 'lucide-react';
import * as React from 'react';
import { isActive, isRepo } from '../selectors';
import { excludedTownIds } from '../target-visibility';
import { cn } from '../ui/cn';
import { Input } from '../ui/input';
import { Separator } from '../ui/separator';
import { useHud } from './hud-store';
import { scopeRowMeta, settlementIdentity, sortScopeTowns } from './scope-meta';

const META_TONE: Record<string, string> = {
  ok: 'text-[var(--ok)]',
  bad: 'text-[var(--bad)]',
  warn: 'text-[var(--warn)]',
};

function ScopeGroup({ title, townIds }: { title: string | null; townIds: TownId[] }) {
  const { state, actions } = useHud();
  if (!townIds.length) return null;
  return (
    <>
      {title && (
        <div className="px-2.5 pt-2 pb-1 text-[10.5px] font-semibold uppercase tracking-[0.04em] text-[var(--subtle)]">
          {title}
        </div>
      )}
      {townIds.map((townId) => {
        const f = factoryById(state.factories, townId);
        const [metaText, metaCls] = scopeRowMeta(state, f);
        const current = state.focusTownId === townId;
        const identity = settlementIdentity(f);
        return (
          <button
            key={townId}
            type="button"
            role="option"
            data-topbar-focus={`scope:${identity}`}
            aria-current={current ? 'true' : 'false'}
            onClick={() => {
              actions.closeMenus();
              actions.focusOn(townId);
            }}
            className={cn(
              'pop-item flex w-full items-center gap-2 rounded-[var(--r-sm)] border-0 px-2.5 py-1.5 text-left text-[12.5px] leading-[1.3] cursor-pointer transition-colors',
              current
                ? 'bg-[var(--inset)] font-semibold text-[var(--ink)]'
                : 'bg-transparent text-[var(--ink)] hover:bg-[var(--inset)]',
            )}
          >
            <span className="label flex-1 min-w-0 truncate">{factoryLabel(f)}</span>
            {metaText && (
              <span className={cn('shrink-0 font-mono text-[11px] tabular-nums text-[var(--muted)]', META_TONE[metaCls])}>
                {metaText}
              </span>
            )}
          </button>
        );
      })}
    </>
  );
}

function ScopeOverviewRow({ total, hasDivider }: { total: number; hasDivider: boolean }) {
  const { state, actions } = useHud();
  const current = state.focusTownId === '';
  return (
    <>
      <button
        type="button"
        role="option"
        data-topbar-focus="scope:overview"
        aria-current={current ? 'true' : 'false'}
        onClick={() => { actions.closeMenus(); actions.fitAll(); }}
        className={cn(
          'pop-item flex w-full items-center gap-2 rounded-[var(--r-sm)] border-0 px-2.5 py-1.5 text-left text-[12.5px] cursor-pointer transition-colors',
          current ? 'bg-[var(--inset)] font-semibold text-[var(--ink)]' : 'bg-transparent text-[var(--ink)] hover:bg-[var(--inset)]',
        )}
      >
        <span className="label flex-1 truncate">Overview</span>
        <span className="font-mono text-[11px] tabular-nums text-[var(--muted)]">{total}</span>
      </button>
      {hasDivider && <Separator className="my-1.5" />}
    </>
  );
}

function moreSectionLabel(discoveredCount: number, hiddenCount: number): string {
  if (discoveredCount > 0 && hiddenCount > 0) {
    return `${discoveredCount} discovered · ${hiddenCount} hidden`;
  }
  if (hiddenCount > 0) return `${hiddenCount} hidden`;
  return `${discoveredCount} discovered`;
}

function ScopeMoreSection({
  discovered,
  hidden,
  trimmed,
  expanded,
  onToggle,
}: {
  discovered: TownId[];
  hidden: TownId[];
  trimmed: string;
  expanded: boolean;
  onToggle: () => void;
}) {
  const { state, actions } = useHud();
  const match = (townId: TownId) => !trimmed || factoryLabel(factoryById(state.factories, townId)).toLowerCase().includes(trimmed);
  const items = sortScopeTowns(state, [...discovered, ...hidden].filter(match));
  if (!items.length) return null;
  const showRows = Boolean(trimmed) || expanded;

  return (
    <div className="mt-1.5 border-t border-[var(--line)] pt-1">
      {!trimmed ? (
        <button
          id="scope-more-toggle"
          type="button"
          aria-expanded={expanded}
          onClick={onToggle}
          className="flex w-full items-center gap-1.5 rounded-[var(--r-sm)] border-0 bg-transparent px-2 py-1.5 text-left text-[11.5px] font-medium text-[var(--muted)] cursor-pointer transition-colors hover:bg-[var(--inset)] hover:text-[var(--ink)]"
        >
          {expanded ? <ChevronDown className="h-3.5 w-3.5 shrink-0" /> : <ChevronRight className="h-3.5 w-3.5 shrink-0" />}
          <span className="flex-1 truncate">{moreSectionLabel(discovered.length, hidden.length)}</span>
        </button>
      ) : (
        <div className="px-2.5 pt-1.5 pb-1 text-[10.5px] font-semibold uppercase tracking-[0.04em] text-[var(--subtle)]">
          Not on map
        </div>
      )}
      {showRows && items.map((townId) => {
        const f = factoryById(state.factories, townId);
        return (
          <div
            key={townId}
            className="flex w-full items-center gap-1.5 rounded-[var(--r-sm)] px-2.5 py-1 text-[12px] text-[var(--muted)] transition-colors hover:bg-[var(--inset)] hover:text-[var(--ink)]"
          >
            <span className="min-w-0 flex-1 truncate">{factoryLabel(f)}</span>
            <button
              type="button"
              data-scope-show={settlementIdentity(f)}
              onClick={() => void actions.setSettlementVisible(townId, true)}
              className="inline-flex h-5 shrink-0 items-center gap-0.5 rounded-[5px] border border-[var(--line)] bg-[var(--surface-lit)] px-1.5 text-[10.5px] font-medium text-[var(--ink-2)] cursor-pointer hover:border-[var(--line-strong)] hover:text-[var(--ink)]"
            >
              <Plus className="h-2.5 w-2.5" aria-hidden="true" />
              Show
            </button>
          </div>
        );
      })}
    </div>
  );
}

function ScopeFooter({ onAdd, onEdit }: { onAdd: () => void; onEdit: () => void }) {
  const { state } = useHud();
  if (!state.capabilities.localActions || (!state.targetsEditable && state.factories.length === 0)) return null;
  return (
    <div className="flex flex-none items-center justify-between gap-2 border-t border-[var(--line)] px-2 py-1.5">
      {state.targetsEditable ? (
        <button
          id="scope-add-btn"
          type="button"
          onClick={onAdd}
          className="inline-flex h-7 items-center gap-1 rounded-[7px] border-0 bg-transparent px-2 text-[11.5px] font-medium text-[var(--ink-2)] cursor-pointer transition-colors hover:bg-[var(--inset)] hover:text-[var(--ink)]"
        >
          <Plus className="h-3.5 w-3.5" aria-hidden="true" />
          Add repo
        </button>
      ) : (
        <span />
      )}
      {state.factories.length > 0 && (
        <button
          id="scope-edit-btn"
          type="button"
          onClick={onEdit}
          className="inline-flex h-7 items-center gap-1.5 rounded-[7px] border-0 bg-transparent px-2 text-[11.5px] font-medium text-[var(--muted)] cursor-pointer transition-colors hover:bg-[var(--inset)] hover:text-[var(--ink)]"
        >
          <SlidersHorizontal className="h-3 w-3" aria-hidden="true" />
          Edit
        </button>
      )}
    </div>
  );
}

function buildJumpModel(state: ReturnType<typeof useHud>['state'], vis: TownId[], trimmed: string) {
  const matches = (townId: TownId) => factoryLabel(factoryById(state.factories, townId)).toLowerCase().includes(trimmed);
  const matched = trimmed ? vis.filter(matches) : vis;
  const facRows = sortScopeTowns(state, matched.filter((townId) => !isRepo(factoryById(state.factories, townId))));
  const repoRows = sortScopeTowns(state, matched.filter((townId) => isRepo(factoryById(state.factories, townId))));
  const { discovered, hidden } = excludedTownIds(state, isActive);
  const hasMoreMatch = Boolean(trimmed && [...discovered, ...hidden].some(matches));
  return {
    matched,
    facRows,
    repoRows,
    showHeaders: facRows.length > 0 && repoRows.length > 0,
    discovered,
    hidden,
    emptySearch: Boolean(trimmed && !matched.length && !hasMoreMatch),
  };
}

export function ScopeJumpList({
  vis,
  query,
  showSearch,
  inputRef,
  moreExpanded,
  onQueryChange,
  onToggleMore,
  onAdd,
  onEdit,
}: {
  vis: TownId[];
  query: string;
  showSearch: boolean;
  inputRef: React.RefObject<HTMLInputElement | null>;
  moreExpanded: boolean;
  onQueryChange: (next: string) => void;
  onToggleMore: () => void;
  onAdd: () => void;
  onEdit: () => void;
}) {
  const { state, actions } = useHud();
  const trimmed = query.trim().toLowerCase();
  const model = buildJumpModel(state, vis, trimmed);

  const selectFirstMatch = () => {
    if (!trimmed) {
      actions.closeMenus();
      actions.fitAll();
      return;
    }
    const townId = model.facRows[0] ?? model.repoRows[0];
    if (townId == null) return;
    actions.closeMenus();
    actions.focusOn(townId);
  };

  return (
    <>
      {showSearch && (
        <div id="scope-search-wrap" className="relative flex-none border-b border-[var(--line)] p-2">
          <Search className="pointer-events-none absolute left-4.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-[var(--subtle)]" aria-hidden="true" />
          <Input
            ref={inputRef}
            id="scope-search"
            type="search"
            value={query}
            onChange={(ev) => onQueryChange(ev.target.value)}
            onKeyDown={(ev) => {
              if (ev.key === 'Escape') actions.closeMenus();
              else if (ev.key === 'Enter') selectFirstMatch();
            }}
            placeholder="Filter repositories…"
            autoComplete="off"
            className="h-[30px] border-[var(--line)] bg-[var(--inset)] pl-7 text-[12px] shadow-none focus:bg-[var(--surface-lit)]"
          />
        </div>
      )}
      <div id="scope-list" role="listbox" className="hud-scroll flex-1 overflow-auto p-1.5">
        {!trimmed && <ScopeOverviewRow total={vis.length} hasDivider={model.matched.length > 0} />}
        <ScopeGroup title={model.showHeaders ? 'Factories' : null} townIds={model.facRows} />
        <ScopeGroup title={model.showHeaders ? 'Repositories' : null} townIds={model.repoRows} />
        <ScopeMoreSection
          discovered={model.discovered}
          hidden={model.hidden}
          trimmed={trimmed}
          expanded={moreExpanded}
          onToggle={onToggleMore}
        />
        {model.emptySearch && (
          <div className="px-3 py-4 text-center text-[12px] text-[var(--muted)]">No matching repositories.</div>
        )}
      </div>
      <ScopeFooter onAdd={onAdd} onEdit={onEdit} />
    </>
  );
}
