/** Checkbox selection mode inside the scope popover for choosing which repos and factories appear on the map. */
import { factoryLabel } from '../factory-types.js';
import { type TownId, factoryById, townIdOf } from '../repository-bindings.js';
import { Check, Plus, Search, X } from 'lucide-react';
import * as React from 'react';
import { isActive, isRepo } from '../selectors';
import {
  isCollapsedDiscovered,
  isExcludedFromMap,
  settlementMatchesSet,
} from '../target-visibility';
import { Button } from '../ui/button';
import { cn } from '../ui/cn';
import { Input } from '../ui/input';
import { useHud } from './hud-store';
import { compactPath, settlementIdentity, sortScopeTowns } from './scope-meta';

function EditRow({
  townId,
  shown,
  configured,
}: {
  townId: TownId;
  shown: boolean;
  configured: boolean;
}) {
  const { state, actions } = useHud();
  const f = factoryById(state.factories, townId);
  const pathTip = compactPath(f.repoRoot);

  return (
    <div
      className={cn(
        'group flex w-full items-center gap-1 rounded-[var(--r-sm)] pr-1 transition-colors hover:bg-[var(--inset)]',
      )}
    >
      <button
        type="button"
        role="checkbox"
        aria-checked={shown}
        data-scope-edit-item={settlementIdentity(f)}
        title={pathTip || factoryLabel(f)}
        onClick={() => void actions.setSettlementVisible(townId, !shown)}
        className="flex min-w-0 flex-1 items-center gap-2 border-0 bg-transparent px-2 py-1.5 text-left text-[12.5px] leading-[1.3] cursor-pointer"
      >
        <span
          className={cn(
            'flex h-[15px] w-[15px] shrink-0 items-center justify-center rounded-[4px] border transition-colors',
            shown
              ? 'border-[var(--ok)] bg-[var(--ok)] text-white'
              : 'border-[var(--line-strong)] bg-[var(--surface-lit)]',
          )}
          aria-hidden="true"
        >
          {shown && <Check className="h-3 w-3 stroke-[2.75]" />}
        </span>
        <span className={cn('min-w-0 flex-1 truncate', shown ? 'text-[var(--ink)]' : 'text-[var(--muted)]')}>
          {factoryLabel(f)}
        </span>
      </button>
      {configured && state.targetsEditable && (
        <button
          type="button"
          title="Remove from saved targets"
          aria-label={`Remove ${factoryLabel(f)}`}
          onClick={(ev) => {
            ev.stopPropagation();
            void actions.removeTarget(townId);
          }}
          className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-[5px] border-0 bg-transparent text-[var(--subtle)] opacity-0 cursor-pointer transition-opacity group-hover:opacity-100 hover:bg-[var(--bad-soft)] hover:text-[var(--bad)] focus-visible:opacity-100"
        >
          <X className="h-3 w-3" aria-hidden="true" />
        </button>
      )}
    </div>
  );
}

function EditSection({
  title,
  townIds,
  state,
}: {
  title: string;
  townIds: TownId[];
  state: ReturnType<typeof useHud>['state'];
}) {
  if (!townIds.length) return null;
  return (
    <div className="mb-1">
      <div className="px-2 pt-2 pb-1 text-[10.5px] font-semibold uppercase tracking-[0.04em] text-[var(--subtle)]">
        {title}
      </div>
      {townIds.map((townId) => {
        const f = factoryById(state.factories, townId);
        const shown = !isExcludedFromMap(state, f, isActive);
        const configured = settlementMatchesSet(state.configuredTargets, f);
        return <EditRow key={townId} townId={townId} shown={shown} configured={configured} />;
      })}
    </div>
  );
}

function partitionForEdit(state: ReturnType<typeof useHud>['state'], needle: string) {
  const all = (state.factories || [])
    .map((f) => { const townId = townIdOf(f); return ({ f, townId }); })
    .filter(({ f }) => {
      if (!f) return false;
      if (!needle) return true;
      return (
        (factoryLabel(f) || '').toLowerCase().includes(needle) ||
        (f.repoRoot || '').toLowerCase().includes(needle)
      );
    });
  const factories: TownId[] = [];
  const repos: TownId[] = [];
  const discovered: TownId[] = [];
  for (const { f, townId } of all) {
    if (!isRepo(f)) factories.push(townId);
    else if (isCollapsedDiscovered(state, f, isActive)) discovered.push(townId);
    else repos.push(townId);
  }
  return {
    factories: sortScopeTowns(state, factories),
    repos: sortScopeTowns(state, repos),
    discovered: sortScopeTowns(state, discovered),
  };
}

function EditFooter({ onAdd }: { onAdd: () => void }) {
  const { state, actions } = useHud();
  return (
    <div className="flex flex-none items-center justify-between gap-2 border-t border-[var(--line)] px-2.5 py-1.5">
      {state.targetsEditable ? (
        <button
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
      {state.hiddenTargets.size > 0 && (
        <button
          type="button"
          onClick={() => void actions.clearHiddenTargets()}
          className="inline-flex h-7 items-center rounded-[7px] border-0 bg-transparent px-2 text-[11.5px] font-medium text-[var(--muted)] cursor-pointer transition-colors hover:bg-[var(--inset)] hover:text-[var(--ink)]"
        >
          Show hidden ({state.hiddenTargets.size})
        </button>
      )}
    </div>
  );
}

export function ScopeEditView({
  onDone,
  onAdd,
}: {
  onDone: () => void;
  onAdd: () => void;
}) {
  const { state } = useHud();
  const [query, setQuery] = React.useState('');
  const needle = query.trim().toLowerCase();
  const groups = partitionForEdit(state, needle);
  const shownCount = (state.factories || []).filter((f) => f && !isExcludedFromMap(state, f, isActive)).length;
  const hasAnyMatch = groups.factories.length + groups.repos.length + groups.discovered.length > 0;

  return (
    <div id="scope-edit-view" className="flex min-h-0 flex-1 flex-col">
      <div className="flex flex-none items-center justify-between gap-2 border-b border-[var(--line)] px-3 py-2">
        <div className="flex min-w-0 items-center gap-1.5">
          <span className="truncate text-[12.5px] font-semibold text-[var(--ink)]">Repositories</span>
          <span className="rounded-full bg-[var(--inset)] px-1.5 py-0.5 font-mono text-[10.5px] tabular-nums text-[var(--muted)]">
            {shownCount} shown
          </span>
        </div>
        <Button id="scope-edit-done" variant="primary" size="sm" onClick={onDone} className="h-6 px-2.5 text-[11px]">
          Done
        </Button>
      </div>
      {(state.factories.length > 5 || needle.length > 0) && (
        <div className="relative flex-none border-b border-[var(--line)] p-2">
          <Search className="pointer-events-none absolute left-4.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-[var(--subtle)]" aria-hidden="true" />
          <Input
            id="scope-edit-search"
            type="search"
            value={query}
            onChange={(ev) => setQuery(ev.target.value)}
            onKeyDown={(ev) => { if (ev.key === 'Escape') { ev.stopPropagation(); onDone(); } }}
            placeholder="Filter all repositories…"
            autoComplete="off"
            className="h-[30px] pl-7 text-[12px]"
          />
        </div>
      )}
      <div id="scope-edit-list" className="hud-scroll flex-1 overflow-auto p-1.5">
        <EditSection title="Factories" townIds={groups.factories} state={state} />
        <EditSection title="Repositories" townIds={groups.repos} state={state} />
        <EditSection title="Discovered (not on map)" townIds={groups.discovered} state={state} />
        {!hasAnyMatch && (
          <div className="px-3 py-4 text-center text-[12px] text-[var(--muted)]">No matching repositories.</div>
        )}
      </div>
      <EditFooter onAdd={onAdd} />
    </div>
  );
}
