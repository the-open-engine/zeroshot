/** Floating spatial corner islands over the full-bleed map canvas. */
import { Download, RefreshCw, Search, WifiOff } from 'lucide-react';
import { useLayoutEffect, useRef } from 'react';
import crowMark from '../assets/crow-mark.svg';
import { hostLinkUrl } from '../host-link';
import { Separator } from '../ui/separator';
import { useHud } from './hud-store';
import { ScopeSwitcher } from './ScopeSwitcher';
import { ReferenceButton } from './ReferencePanel';
import { timelineSpan } from '../timeline-state';
import { SkinMenu } from './SkinMenu';
import { worldProfileExceptions, type FactoryException } from '../layers/profiles/central';

const ISLAND_CLS =
  'hud-island pointer-events-auto inline-flex h-[42px] items-center gap-1 rounded-[13px] border border-[var(--line-strong)] bg-[var(--surface)] px-1.5 backdrop-blur-xl shadow-[0_12px_32px_-8px_var(--shadow),0_2px_6px_var(--shadow-soft)]';

/** Shown while a map saved by an earlier launch stands in for live data. */
function SavedMapStatus() {
  const { savedMap } = useHud();
  return (
    <span
      id="map-sync"
      role="status"
      hidden={!savedMap}
      data-tip="Showing the map from your last session while history loads"
      className="inline-flex h-[26px] items-center gap-1.5 px-1.5 text-[11px] font-semibold text-[var(--muted)]"
    >
      Updating…
    </span>
  );
}

/** Optional same-origin link provided by a host in status.json / push status. */
function HostToolbarLink() {
  const { hostLink } = useHud();
  const base = typeof document !== 'undefined' ? document.baseURI : 'http://localhost/';
  const url = hostLinkUrl(hostLink, base);
  return (
    <span id="host-link" hidden={!url} className={url ? 'inline-flex items-center' : undefined}>
      {url && hostLink && (
        <a
          href={url.href}
          className="inline-flex h-[28px] items-center rounded-[8px] border border-[var(--line-strong)] bg-[var(--btn-bg)] px-2.5 text-[11.5px] font-medium text-[var(--ink-2)] no-underline transition-colors hover:border-[var(--accent-border)] hover:bg-[var(--accent-soft)] hover:text-[var(--accent)]"
        >
          {hostLink.label}
        </a>
      )}
    </span>
  );
}

function TopbarRightIsland() {
  const { offline, actions, state, transport } = useHud();

  return (
    <div
      id="bar-right"
      className={`${ISLAND_CLS} ml-auto flex-none whitespace-nowrap text-[12px] text-[var(--muted)]`}
    >
      <HostToolbarLink />
      <button
        id="search-btn"
        type="button"
        data-topbar-focus="search"
        aria-label="Search settlements, graph profiles and commands"
        data-tip="Search & commands"
        onClick={() => actions.openPalette()}
        className="inline-flex h-[28px] items-center gap-1.5 rounded-[8px] border border-transparent bg-transparent px-2 text-[12px] font-medium text-[var(--muted)] cursor-pointer transition-colors hover:bg-[var(--inset)] hover:text-[var(--ink)] focus-visible:outline-none focus-visible:border-[var(--accent)] focus-visible:ring-2 focus-visible:ring-[var(--focus-ring)]"
      >
        <Search className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
        <kbd className="rounded-[5px] border border-[var(--line)] bg-[var(--inset)] px-1 py-0.5 font-mono text-[10px] leading-none text-[var(--subtle)]">
          ⌘K
        </kbd>
      </button>
      <Separator orientation="vertical" className="mx-0.5 h-[18px]" />
      <SkinMenu />
      {state.capabilities.localActions && transport.refreshHistory && (
        <button type="button" aria-label="Refresh history" data-tip="Refresh history"
          disabled={state.hydrating || state.tlRecording}
          className="flex size-7 items-center justify-center rounded-lg hover:bg-[var(--inset)] hover:text-[var(--ink)] disabled:opacity-50"
          onClick={() => void actions.reloadStatus()}>
          <RefreshCw size={14} className={state.hydrating ? 'animate-spin' : ''} />
        </button>
      )}
      <ReferenceButton />
      {state.capabilities.recording && timelineSpan(state) && (
        <button id="export-video" type="button" aria-label={state.tlRecording ? 'Stop and save video' : 'Export video'}
          data-tip={state.tlRecording ? 'Stop and save' : 'Export the selected range as video'} data-tip-kbd="R"
          onClick={() => state.tlRecording ? actions.timelineStopRecording() : actions.timelineStartRecording()}
          className="inline-flex h-7 items-center gap-1.5 rounded-lg border border-[var(--accent-border)] bg-[var(--accent-soft)] px-2.5 font-semibold text-[var(--accent)] hover:brightness-95">
          <Download size={14} /><span>{state.tlRecording ? 'Stop' : 'Export'}</span>
        </button>
      )}
      <SavedMapStatus />

      <span
        id="connection-status"
        role="status"
        hidden={!offline}
        className="inline-flex h-[26px] items-center gap-1 rounded-full border border-[var(--warn-border)] bg-[var(--warn-soft)] px-2 text-[11px] font-semibold text-[var(--warn)]"
      >
        <WifiOff className="h-3 w-3 shrink-0" aria-hidden="true" />
        Offline
      </span>
    </div>
  );
}

function FactoryAttentionPill() {
  const { state, actions } = useHud();
  const { awaiting, stalled } = worldProfileExceptions(state.world);
  if (!awaiting.length && !stalled.length) return null;

  const awaitingTotal = awaiting.reduce((sum, e) => sum + e.count, 0);
  const stalledTotal = stalled.reduce((sum, e) => sum + e.count, 0);

  const jumpTo = (ex: FactoryException) => {
    actions.closeMenus();
    if (!state.pinnedProfileByTown) state.pinnedProfileByTown = new Map();
    state.pinnedProfileByTown.set(ex.townId, ex.profile.key);
    actions.openInspect({
      kind: 'layer:profiles',
      layerId: 'profiles',
      itemId: ex.profile.key,
      townId: ex.townId,
      label: ex.profile.name,
    });
  };

  return (
    <div id="bar-attention" className={`${ISLAND_CLS} flex-none gap-1 px-1.5 text-[11.5px]`}>
      {awaitingTotal > 0 && (
        <button
          type="button"
          data-tip={`${awaiting[0].townLabel} · ${awaiting[0].profile.name}`}
          onClick={() => jumpTo(awaiting[0])}
          className="inline-flex h-[26px] items-center gap-1 rounded-full border border-[var(--warn-border)] bg-[var(--warn-soft)] px-2.5 font-semibold text-[var(--warn)] cursor-pointer transition-colors hover:brightness-95"
        >
          <span>{awaitingTotal} needs you</span>
        </button>
      )}
      {stalledTotal > 0 && (
        <button
          type="button"
          data-tip={`${stalled[0].townLabel} · ${stalled[0].profile.name}`}
          onClick={() => jumpTo(stalled[0])}
          className="inline-flex h-[26px] items-center gap-1 rounded-full border border-[var(--bad-border)] bg-[var(--bad-soft)] px-2.5 font-semibold text-[var(--bad)] cursor-pointer transition-colors hover:brightness-95"
        >
          <span>{stalledTotal} stalled</span>
        </button>
      )}
    </div>
  );
}

export function Topbar() {
  const ref = useRef<HTMLElement>(null);
  useLayoutEffect(() => {
    const bar = ref.current;
    if (!bar) return;
    // Map navigation, sheets and reference panels share the wrapped toolbar clearance.
    const place = () => document.documentElement.style.setProperty('--map-toolbar-bottom', `${bar.getBoundingClientRect().bottom}px`);
    const observer = new ResizeObserver(place);
    observer.observe(bar);
    window.addEventListener('resize', place);
    place();
    return () => {
      observer.disconnect();
      window.removeEventListener('resize', place);
      document.documentElement.style.removeProperty('--map-toolbar-bottom');
    };
  }, []);
  const { state, actions } = useHud();

  return (
    <header
      ref={ref}
      id="bar"
      className="hud-bar pointer-events-none fixed top-[calc(14px+var(--safe-top))] right-[calc(14px+var(--safe-right))] left-[calc(14px+var(--safe-left))] z-35 flex items-start justify-between gap-3"
    >
      <div className="flex min-w-0 max-w-full items-center gap-2">
        <div id="bar-left" className={`${ISLAND_CLS} min-w-0 max-w-full`}>
          <div className="bar-scope inline-flex min-w-0 items-center gap-1">
            <button
              id="brand-home"
              type="button"
              data-tip="Fit all"
              aria-label="Fit all settlements"
              onClick={() => {
                actions.closeMenus();
                actions.fitAll();
              }}
              className="group inline-flex h-[30px] w-[30px] flex-none items-center justify-center rounded-[9px] border border-transparent bg-transparent text-[var(--ink)] cursor-pointer transition-colors hover:bg-[var(--inset)] hover:text-[var(--accent)]"
            >
              <img
                src={crowMark}
                alt=""
                aria-hidden="true"
                draggable={false}
                className="brand-crow block h-[22px] w-[22px] -rotate-2 object-contain transition-transform duration-200 group-hover:-rotate-6 group-hover:scale-105"
              />
            </button>

            <Separator orientation="vertical" className="mx-0.5 h-[18px]" />
            <ScopeSwitcher />
          </div>
        </div>
        <FactoryAttentionPill />
      </div>

      <TopbarRightIsland />
    </header>
  );
}
