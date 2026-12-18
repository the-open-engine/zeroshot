/** Searchable settlement scope switcher popover with repo visibility selection and Add repo. */
import { factoryLabel } from '../factory-types.js';
import { factoryById } from '../repository-bindings.js';
import { ChevronDown } from 'lucide-react';
import * as React from 'react';
import { isVisible, visibleTownIds } from '../selectors';
import { Button } from '../ui/button';
import { cn } from '../ui/cn';
import { Popover, PopoverContent, PopoverTrigger } from '../ui/popover';
import { useHud } from './hud-store';
import { ScopeJumpList } from './ScopeJumpList';

type PopoverMode = 'jump' | 'edit' | 'add';

function ScopeTriggerButton({
  open,
  focusedName,
}: {
  open: boolean;
  focusedName: string | null;
}) {
  return (
    <PopoverTrigger asChild>
      <Button
        id="scope-btn"
        variant="ghost"
        aria-haspopup="listbox"
        aria-expanded={open}
        className={cn(
          'h-[30px] max-w-[236px] rounded-[9px] border border-transparent px-2 font-semibold text-[var(--ink)]',
          'hover:bg-[var(--inset)]',
          open && 'border-[var(--line-strong)] bg-[var(--inset)]',
        )}
      >
        <span className="name truncate">{focusedName ?? 'Overview'}</span>
        <ChevronDown
          className={cn('h-3.5 w-3.5 shrink-0 text-[var(--muted)] transition-transform duration-150', open && 'rotate-180 text-[var(--ink)]')}
          aria-hidden="true"
        />
      </Button>
    </PopoverTrigger>
  );
}

function focusedTownName(state: ReturnType<typeof useHud>['state']) {
  const f = state.focusTownId !== '' ? factoryById(state.factories, state.focusTownId) : null;
  return f && isVisible(state, f) ? factoryLabel(f) : null;
}

export function ScopeSwitcher() {
  const { state, actions, local } = useHud();
  const [query, setQuery] = React.useState('');
  const [mode, setMode] = React.useState<PopoverMode>('jump');
  const [moreExpanded, setMoreExpanded] = React.useState(false);
  const inputRef = React.useRef<HTMLInputElement>(null);
  const open = state.activePop === 'scope';
  const vis = visibleTownIds(state);
  const focusedName = focusedTownName(state);
  const showSearch = vis.length > 5 || state.factories.length > 5 || query.trim().length > 0;

  const showSearchRef = React.useRef(showSearch);
  showSearchRef.current = showSearch;

  React.useLayoutEffect(() => {
    if (!open) {
      setQuery('');
      setMode('jump');
      setMoreExpanded(false);
      return;
    }
    void actions.loadTargetsCatalog();
    if (!showSearchRef.current) return;
    const anchor = document.activeElement;
    if (!anchor?.closest('#scope-btn, #scope-pop')) return;
    const id = setTimeout(() => {
      if (state.activePop === 'scope' && document.activeElement === anchor) inputRef.current?.focus();
    }, 0);
    return () => clearTimeout(id);
  }, [open, state, actions]);

  return (
    <Popover open={open} onOpenChange={(next) => actions.toggleMenu(next ? 'scope' : null)}>
      <ScopeTriggerButton open={open} focusedName={focusedName} />
      <PopoverContent
        id="scope-pop"
        portal={false}
        onOpenAutoFocus={(ev) => ev.preventDefault()}
        onCloseAutoFocus={(ev) => ev.preventDefault()}
        align="start"
        className="w-[308px] max-h-[min(68vh,480px)] p-0"
        aria-label="Repositories"
      >
        {mode === 'add' && local && state.capabilities.localActions ? (
          <local.ScopeAddRepoView onBack={() => setMode('jump')} />
        ) : mode === 'edit' && local && state.capabilities.localActions ? (
          <local.ScopeEditView onDone={() => setMode('jump')} onAdd={() => setMode('add')} />
        ) : (
          <ScopeJumpList
            vis={vis}
            query={query}
            showSearch={showSearch}
            inputRef={inputRef}
            moreExpanded={moreExpanded}
            onQueryChange={setQuery}
            onToggleMore={() => setMoreExpanded((prev) => !prev)}
            onAdd={() => setMode('add')}
            onEdit={() => setMode('edit')}
          />
        )}
      </PopoverContent>
    </Popover>
  );
}
