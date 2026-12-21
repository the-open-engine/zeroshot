/** Map stage overlays: loading indicator, empty-filter state, and non-modal error toast. */
import { X } from 'lucide-react';
import type { AppState } from '../world-types';
import { DepthBreadcrumb } from './DepthBreadcrumb';
import { Button } from '../ui/button';
import { cn } from '../ui/cn';
import { useHud } from './hud-store';

function emptyFilterMessage(state: AppState) {
  if (state.onlyWorked24h) return 'No matching repositories with agent work in the last 24 hours.';
  if (state.onlyActive && state.onlyFactories) return 'No active factories right now.';
  if (state.onlyActive) return 'Nothing active right now.';
  if (state.onlyFactories) return 'No factories registered.';
  if (state.hiddenTargets.size > 0) return 'All repositories are hidden.';
  return 'No repositories selected.';
}

function shouldShowEmptyFilter(state: AppState) {
  const hasFilters =
    state.onlyActive || state.onlyWorked24h || state.onlyFactories || state.hiddenTargets.size > 0;
  if (state.loading || !hasFilters) return false;
  const hasAny = state.factories.length > 0 || state.expeditions.length > 0 || state.externalAgents.length > 0;
  return hasAny && !state.world?.coast;
}

function ErrorToast() {
  const { toastError, clearError } = useHud();
  if (!toastError) return null;
  return (
    <div
      id="hud-error"
      role="alert"
      className="hud-surface pointer-events-auto absolute top-[66px] left-1/2 z-40 flex max-w-[min(460px,calc(100%-32px))] -translate-x-1/2 items-center gap-2 rounded-[10px] border border-[var(--bad-border)] bg-[var(--surface-solid)] px-3 py-2 text-[12px] font-medium text-[var(--bad)] shadow-[0_14px_32px_-8px_var(--shadow),0_2px_6px_var(--shadow-soft)]"
    >
      <span className="min-w-0 flex-1 break-words">{toastError}</span>
      <button
        type="button"
        aria-label="Dismiss error"
        onClick={clearError}
        className="inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-[5px] border-0 bg-transparent text-current opacity-75 cursor-pointer hover:bg-[var(--bad-soft)] hover:opacity-100"
      >
        <X className="h-3.5 w-3.5" aria-hidden="true" />
      </button>
    </div>
  );
}

export function MapOverlays() {
  const { state, actions } = useHud();
  const showEmpty = shouldShowEmptyFilter(state);

  return (
    <>
      {state.zenMode && <button id="zen-exit" onClick={() => actions.toggleZen()} aria-label="Exit Zen mode">Exit Zen · Z / Esc</button>}
      <DepthBreadcrumb />
      <ErrorToast />
      <div
        id="loading-banner"
        className={cn(
          'hud-surface pointer-events-none absolute top-1/2 left-1/2 z-22 -translate-x-1/2 -translate-y-1/2',
          'items-center gap-2.5 rounded-[10px] border border-[var(--line-strong)] bg-[var(--surface-solid)]',
          'px-4 py-2.5 text-[13px] font-medium text-[var(--ink)] shadow-[0_14px_32px_-8px_var(--shadow),0_2px_6px_var(--shadow-soft)]',
          state.loading ? 'flex' : 'hidden',
        )}
      >
        <span>Reading history…</span>
      </div>

      <div
        id="empty-filter"
        style={{ display: showEmpty ? 'flex' : 'none' }}
        className={cn(
          'hud-surface absolute top-1/2 left-1/2 z-22 -translate-x-1/2 -translate-y-1/2',
          'items-center gap-3 rounded-[10px] border border-[var(--line-strong)] bg-[var(--surface-solid)]',
          'px-4 py-2.5 text-[13px] font-medium text-[var(--ink)] shadow-[0_14px_32px_-8px_var(--shadow),0_2px_6px_var(--shadow-soft)]',
        )}
      >
        <span>{emptyFilterMessage(state)}</span>
        <Button variant="primary" size="sm" data-topbar-focus="show-all" onClick={() => actions.resetFilters()}>
          Show all
        </Button>
      </div>
    </>
  );
}
