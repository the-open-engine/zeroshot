/** Floating spatial depth breadcrumb shown when zoomed inside an unfolded village courtyard. */
import { type TownId } from '../repository-bindings.js';
import { factoryLabel } from '../factory-types.js';
import { ChevronDown, ChevronRight, CornerLeftUp } from 'lucide-react';
import * as React from 'react';
import type { Camera } from '../camera';
import { collectDom } from '../dom';
import { centralCutaway, centralProfilesFor, isLiveProfile, liveStageBays } from '../layers/profiles/central';
import { runsBreakdown } from '../layers/profiles/runs/story';
import { visibleMapCamera } from '../viewport-size';
import { screenFocusWorld } from '../village-pack';
import type { CompoundVillageFrame, QuarterZone, XY } from '../village-types';
import { cn } from '../ui/cn';
import { useHud } from './hud-store';

function distTo(z: QuarterZone, pt: XY) {
  return Math.hypot(z.cx - pt[0], z.cy - pt[1]);
}

function zoneScore(z: QuarterZone, focusPt: XY) {
  const dist = distTo(z, focusPt);
  return { inside: dist <= z.r * 1.15 ? 1 : 0, edgeDist: Math.max(0, dist - z.r), dist };
}

function isBetterZone(a: QuarterZone, b: QuarterZone, focusPt: XY) {
  const sa = zoneScore(a, focusPt);
  const sb = zoneScore(b, focusPt);
  if (sa.inside !== sb.inside) return sa.inside > sb.inside;
  if (sa.inside) return a.depth !== b.depth ? a.depth > b.depth : sa.dist < sb.dist;
  return sa.edgeDist !== sb.edgeDist ? sa.edgeDist < sb.edgeDist : a.depth > b.depth;
}

function deepestZoneOf(frame: CompoundVillageFrame, focusPt: XY) {
  let best: QuarterZone | null = null;
  for (const z of frame.zones) {
    if (z.alpha < 0.35) continue;
    if (!best || isBetterZone(z, best, focusPt)) best = z;
  }
  return best;
}

function pickActiveFrame(frames: Map<TownId, CompoundVillageFrame>, focusPt: XY) {
  let best: { frame: CompoundVillageFrame; deepest: QuarterZone } | null = null;
  for (const frame of frames.values()) {
    const deepest = deepestZoneOf(frame, focusPt);
    if (!deepest) continue;
    if (!best || isBetterZone(deepest, best.deepest, focusPt)) {
      best = { frame, deepest };
    }
  }
  return best;
}

function closestZoneAtDepth(zones: QuarterZone[], depth: number, target: QuarterZone) {
  let best: QuarterZone | null = null;
  let bestDist = Infinity;
  for (const z of zones) {
    if (z.depth !== depth || z.alpha < 0.25) continue;
    const d = Math.hypot(z.cx - target.cx, z.cy - target.cy);
    if (d < bestDist) { best = z; bestDist = d; }
  }
  return best;
}

function activeDepthChain(frames?: Map<TownId, CompoundVillageFrame>, cam?: Camera, rightInset = 0) {
  if (!frames?.size || !cam) return null;
  const focusPt = screenFocusWorld(cam, rightInset);
  const pickedFrame = pickActiveFrame(frames, focusPt);
  if (!pickedFrame) return null;
  const { frame, deepest } = pickedFrame;
  const chain: QuarterZone[] = [];
  for (let d = 0; d <= deepest.depth; d++) {
    const picked = closestZoneAtDepth(frame.zones, d, deepest);
    if (picked) chain.push(picked);
  }
  return chain.length ? { townId: frame.townId, repo: frame.repo, zones: chain } : null;
}

export function depthSignature(frames?: Map<TownId, CompoundVillageFrame>, cam?: Camera, rightInset = 0) {
  if (!cam || cam.scale < 1.55) return '';
  const hit = activeDepthChain(frames, cam, rightInset);
  if (!hit) return '';
  return `${hit.townId}:${hit.zones.map((z) => z.path).join('>')}`;
}

function useBreadcrumbLayout(location: string | undefined) {
  const ref = React.useRef<HTMLElement>(null);
  const pathRef = React.useRef<HTMLDivElement>(null);
  const visible = location !== undefined;
  React.useLayoutEffect(() => {
    // Keep the current directory in view; ancestors remain available by scrolling.
    const path = pathRef.current;
    if (path) path.scrollLeft = path.scrollWidth;
  }, [location]);
  React.useLayoutEffect(() => {
    const nav = ref.current;
    if (!nav) return;
    const place = () => {
      document.documentElement.style.setProperty('--map-breadcrumb-height', `${nav.getBoundingClientRect().height}px`);
      const path = pathRef.current;
      if (path) path.scrollLeft = path.scrollWidth;
    };
    const observer = new ResizeObserver(place);
    observer.observe(nav);
    place();
    return () => {
      observer.disconnect();
      document.documentElement.style.removeProperty('--map-breadcrumb-height');
    };
  }, [visible]);
  return { ref, pathRef };
}

function activeCentralFactory(state: ReturnType<typeof useHud>['state'], cam: Camera | undefined) {
  if (!cam || !state.world?.compounds.length) return null;
  const focusPt = screenFocusWorld(cam, state.inspect ? 340 : 0);
  let best: { comp: NonNullable<typeof state.world>['compounds'][number]; dist: number } | null = null;
  for (const comp of state.world.compounds) {
    if (centralCutaway(cam, comp) < 0.5) continue;
    const dist = Math.hypot(comp.cx - focusPt[0], comp.cy - focusPt[1]);
    if (!best || dist < best.dist) best = { comp, dist };
  }
  if (!best) return null;
  const all = centralProfilesFor(best.comp);
  if (!all.length) return null;
  const pinned = state.pinnedProfileByTown?.get(best.comp.townId) ?? null;
  const stage = liveStageBays(all, pinned);
  return { comp: best.comp, all, stage, pinned };
}

export function DepthBreadcrumb() {
  const { state, actions } = useHud();
  const [menuOpen, setMenuOpen] = React.useState(false);
  const drawerOpen = Boolean(state.inspect);
  const cam = visibleMapCamera(collectDom(), state);
  const central = activeCentralFactory(state, cam);
  const active = central ? null : (state.cam.scale < 1.55 ? null : activeDepthChain(state.villageFrames, cam));
  const location = central
    ? `central:${central.comp.townId}:${central.stage.map(p => p.key).join(',')}`
    : active ? `${active.townId}:${active.zones.map(z => z.path).join('>')}` : undefined;
  const { ref, pathRef } = useBreadcrumbLayout(location);

  React.useEffect(() => {
    setMenuOpen(false);
  }, [central?.comp.townId]);

  if (central) {
    const repoName = factoryLabel(central.comp.f);
    const idleCount = central.all.filter(p => !isLiveProfile(p)).length;
    const summaryLabel = central.stage.length === 1
      ? central.stage[0].name
      : `${central.stage.length} live`;

    return (
      <nav
        ref={ref}
        id="depth-breadcrumb"
        aria-label="Central factory location"
        className={cn(
          'hud-island pointer-events-auto absolute top-[var(--map-overlay-top)] left-[calc(14px+var(--safe-left))] z-20 flex h-8 items-center gap-0.5 rounded-[11px]',
          'border border-[var(--line-strong)] bg-[var(--surface)] px-1.5 text-[12px] backdrop-blur-xl',
          'shadow-[0_12px_32px_-8px_var(--shadow),0_2px_6px_var(--shadow-soft)]',
          drawerOpen ? 'max-w-[calc(100%-410px)]' : 'max-w-[calc(100%-28px)]',
        )}
      >
        <button
          type="button"
          data-tip={`Zoom out to ${repoName}`}
          aria-label={`Zoom out to ${repoName}`}
          onClick={() => { setMenuOpen(false); actions.focusOn(central.comp.townId, false); }}
          className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-[6px] text-[var(--muted)] transition-colors hover:bg-[var(--inset)] hover:text-[var(--ink)] cursor-pointer"
        >
          <CornerLeftUp className="h-3.5 w-3.5" aria-hidden="true" />
        </button>

        <button
          type="button"
          title={repoName}
          onClick={() => { setMenuOpen(false); actions.focusOn(central.comp.townId, false); }}
          className="max-w-[140px] truncate rounded-[5px] px-1.5 py-0.5 text-[var(--muted)] transition-colors hover:bg-[var(--inset)] hover:text-[var(--ink)] cursor-pointer"
        >
          {repoName}
        </button>

        <ChevronRight className="h-3 w-3 shrink-0 text-[var(--subtle)] opacity-70" aria-hidden="true" />

        <div className="relative">
          <button
            type="button"
            aria-expanded={menuOpen}
            onClick={() => setMenuOpen(open => !open)}
            className="inline-flex max-w-[200px] items-center gap-1 rounded-[5px] px-1.5 py-0.5 font-medium text-[var(--ink)] transition-colors hover:bg-[var(--inset)] cursor-pointer"
          >
            <span className="truncate">{summaryLabel}</span>
            {central.all.length > 1 && (
              <span className="shrink-0 text-[11px] font-normal text-[var(--muted)]">
                ({central.all.length})
              </span>
            )}
            {central.all.length > 1 && <ChevronDown className="h-3 w-3 shrink-0 text-[var(--muted)]" aria-hidden="true" />}
          </button>

          {menuOpen && central.all.length > 1 && (
            <div
              role="menu"
              className="absolute top-[calc(100%+6px)] left-0 z-30 w-[240px] rounded-[11px] border border-[var(--line-strong)] bg-[var(--surface-solid)] p-1.5 shadow-[0_14px_34px_-8px_var(--shadow),0_2px_6px_var(--shadow-soft)]"
            >
              <div className="px-2 py-1 text-[10.5px] font-semibold uppercase tracking-wider text-[var(--muted)]">
                Factories in {repoName} {idleCount > 0 ? `· ${idleCount} idle` : ''}
              </div>
              {central.all.map(profile => {
                const onStage = central.stage.some(p => p.key === profile.key);
                const summary = runsBreakdown(profile) || (profile.output.length ? `${profile.output.length} done` : 'Idle');
                return (
                  <button
                    key={profile.key}
                    type="button"
                    role="menuitem"
                    onClick={() => {
                      setMenuOpen(false);
                      if (!state.pinnedProfileByTown) state.pinnedProfileByTown = new Map();
                      state.pinnedProfileByTown.set(central.comp.townId, profile.key);
                      actions.openInspect({
                        kind: 'layer:profiles',
                        layerId: 'profiles',
                        itemId: profile.key,
                        townId: central.comp.townId,
                        label: profile.name,
                      });
                    }}
                    className={cn(
                      'flex w-full items-center justify-between gap-2 rounded-[7px] px-2 py-1.5 text-left text-[12px] transition-colors hover:bg-[var(--inset)] cursor-pointer',
                      onStage ? 'font-medium text-[var(--ink)]' : 'text-[var(--muted)]',
                    )}
                  >
                    <span className="truncate">{profile.name}</span>
                    <span className="shrink-0 text-[11px] text-[var(--subtle)]">{summary}</span>
                  </button>
                );
              })}
            </div>
          )}
        </div>
      </nav>
    );
  }

  if (!active) return null;

  const parentZone = active.zones.length >= 2 ? active.zones[active.zones.length - 2] : null;
  const stepUp = () => {
    if (parentZone) actions.focusWorldArea(parentZone.cx, parentZone.cy, Math.max(0.012, parentZone.r * 1.12));
    else actions.focusOn(active.townId, false);
  };

  return (
    <nav
      ref={ref}
      id="depth-breadcrumb"
      aria-label="Zoom location"
      className={cn(
        'hud-island pointer-events-auto absolute top-[var(--map-overlay-top)] left-[calc(14px+var(--safe-left))] z-20 flex h-8 items-center gap-0.5 overflow-hidden rounded-[11px]',
        'border border-[var(--line-strong)] bg-[var(--surface)] px-1.5 text-[12px] backdrop-blur-xl',
        'shadow-[0_12px_32px_-8px_var(--shadow),0_2px_6px_var(--shadow-soft)]',
        drawerOpen ? 'max-w-[calc(100%-410px)]' : 'max-w-[calc(100%-28px)]',
      )}
    >
      <button
        type="button"
        data-tip={parentZone ? `Zoom out to ${parentZone.label}/` : `Zoom out to ${active.repo}`}
        aria-label={parentZone ? `Zoom out to ${parentZone.label}/` : `Zoom out to ${active.repo}`}
        onClick={stepUp}
        className="inline-flex h-6 w-6 shrink-0 items-center justify-center rounded-[6px] text-[var(--muted)] transition-colors hover:bg-[var(--inset)] hover:text-[var(--ink)] cursor-pointer"
      >
        <CornerLeftUp className="h-3.5 w-3.5" aria-hidden="true" />
      </button>

      <div ref={pathRef} className="depth-path contents">
        <button
          type="button"
          title={active.repo}
          onClick={() => actions.focusOn(active.townId, false)}
          className="max-w-[140px] truncate rounded-[5px] px-1.5 py-0.5 text-[var(--muted)] transition-colors hover:bg-[var(--inset)] hover:text-[var(--ink)] cursor-pointer"
        >
          {active.repo}
        </button>

        {active.zones.map((z, idx) => {
          const isLast = idx === active.zones.length - 1;
          return (
            <React.Fragment key={`${z.depth}:${z.path}`}>
              <ChevronRight className="h-3 w-3 shrink-0 text-[var(--subtle)] opacity-70" aria-hidden="true" />
              <button
                type="button"
                title={z.label}
                aria-current={isLast ? 'location' : undefined}
                onClick={() => actions.focusWorldArea(z.cx, z.cy, Math.max(0.012, z.r * 1.12))}
                className={cn(
                  'max-w-[150px] truncate rounded-[5px] px-1.5 py-0.5 transition-colors cursor-pointer',
                  isLast
                    ? 'font-medium text-[var(--ink)] hover:bg-[var(--inset)]'
                    : 'text-[var(--muted)] hover:bg-[var(--inset)] hover:text-[var(--ink)]',
                )}
              >
                {z.label}
              </button>
            </React.Fragment>
          );
        })}
      </div>
    </nav>
  );
}
