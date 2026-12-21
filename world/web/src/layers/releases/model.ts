/** Git tag releases as a town's own milestone: one banner per town hall, collapsed and placed at world rebuilds. */
import type { Marker } from '../../generated/snapshot';
import type { TownId } from '../../repository-bindings.js';
import type { Position } from '../../layout/types';
import type { AppState, Compound } from '../../world-types';
import { isReleaseMarker, markerFactory, markerTimes } from '../markers/model';
import { secondsSinceReached, timelineSpan } from '../../timeline-state';
import { townRx } from '../../math';

/** A replayed section is cut into this many display windows: about 1.2 s each in a 15 s clip at even pace. */
export const RELEASE_WINDOWS = 12;
/** Clip or playback seconds a new stable release stays highlighted before the banner settles. */
export const HIGHLIGHT_S = 0.45;
/** Steps per display window at which a burst's banner may move on to a newer tag. */
const HOLD_STEPS = 4;

export interface PlacedRelease extends Position {
  townId: TownId;
  /** The newest release at this moment. Its marker keeps the tag, time and provenance for the inspector. */
  marker: Marker;
  text: string;
  prerelease: boolean;
  /** Older releases folded into this banner while the burst is fresh. */
  more: number;
  /** Progress through the highlight, 0 to 1, or null once settled, while the replay stands still and under reduced motion. */
  flash: number | null;
  maturity: number;
}

const VERSION = /^v?(\d+)(?:\.(\d+))?(?:\.(\d+))?(.*)$/i;
const PRERELEASE_WORD = /(^|[^a-z])(alpha|beta|rc|canary|next|nightly|experimental|preview)([^a-z]|$)/i;

/** The version part of a tag: `next@15.0.0` → `15.0.0`, `release-2.1` → `2.1`, `tools/v1.4.0` → `v1.4.0`. */
function versionPart(tag: string) {
  const unscoped = tag.trim().replace(/^.*[@/](?=[^@/]+$)/, '');
  return unscoped.replace(/^(release|rel|version|ver)[-_]?(?=v?\d)/i, '');
}

/**
 * Banner text for a tag: `v19.0.0` → `v19.0`, `v19.0.2` → `v19.0.2`, `next@15.1.0-canary.3` → `v15.1-canary.3`.
 * A zero patch is noise; other patches distinguish releases. Tags that are not versions are kept, shortened.
 */
export function releaseText(tag: string) {
  const part = versionPart(tag);
  const m = VERSION.exec(part);
  if (!m) return shorten(part, 16);
  const [, major, minor, patch, rest] = m;
  // A date such as `2024-01-05` or a word after the number is not a version.
  if (rest && (minor === undefined || !/^[-+]/.test(rest))) return shorten(part, 16);
  const text = `v${major}${minor === undefined ? '' : `.${minor}`}${patch === undefined || patch === '0' ? '' : `.${patch}`}`;
  return shorten(text + rest.replace(/^\+.*$/, ''), 18);
}

function shorten(text: string, max: number) {
  return text.length > max ? `${text.slice(0, max - 1)}…` : text;
}

/**
 * Prereleases never highlight. A tag is one when its version carries a SemVer prerelease suffix (`1.2.0-rc.1`)
 * or it names alpha, beta, rc, canary, next, nightly, experimental or preview as a word. The package name of a
 * monorepo tag is ignored, so `next@15.0.0` is a stable release.
 */
export function isPrerelease(tag: string) {
  const part = versionPart(tag);
  return /^v?\d+\.\d+(?:\.\d+)?-/i.test(part) || PRERELEASE_WORD.test(part);
}

export interface ReleaseMoment { marker: Marker; more: number; flashFrom: number | null }
interface Timed { marker: Marker; from: number }

/**
 * The one release a town shows at `at`, never one per tag and never one tagged after `at`. Releases fall into bursts
 * anchored at their first tag: every release less than `windowMs` after it joins. Inside a burst the banner shows the
 * newest tag so far, but moves on only every quarter window, so a run of tags reads as a few steps rather than a
 * flicker. The burst's last tag shows at once. `more` counts the burst's earlier tags for a window after the shown
 * one. A burst highlights once, when its first stable release shows, and never if it holds only prereleases.
 */
export function releaseMoment(releases: readonly Timed[], at: number, windowMs: number): ReleaseMoment | null {
  let burst: readonly Timed[] | null = null;
  for (let i = 0; i < releases.length && releases[i].from <= at;) {
    let j = i + 1;
    while (j < releases.length && releases[j].from - releases[i].from < windowMs) j++;
    burst = releases.slice(i, j);
    i = j;
  }
  if (!burst) return null;
  const start = burst[0].from, last = burst[burst.length - 1], step = windowMs / HOLD_STEPS;
  const showsFrom = (r: Timed) => (r === last || step <= 0 ? r.from : start + Math.ceil((r.from - start) / step) * step);
  let shown = 0;
  burst.forEach((r, k) => { if (showsFrom(r) <= at) shown = k; });
  const stable = burst.slice(0, shown + 1).find(r => !isPrerelease(r.marker.label || ''));
  return {
    marker: burst[shown].marker,
    more: at < burst[shown].from + windowMs ? shown : 0,
    flashFrom: stable ? showsFrom(stable) : null,
  };
}

function releaseWindowMs(state: AppState) {
  const span = timelineSpan(state);
  if (!span) return 0;
  return ((span.maxT - span.minT) * Math.max(0.02, state.tlOut - state.tlIn)) / RELEASE_WINDOWS;
}

/** Releases grouped by town in time order, cached with the snapshot's marker list and repositories. */
const byTownCache = new WeakMap<Marker[], { factories: AppState['factories']; towns: Map<TownId, Timed[]> }>();
function releasesByTown(state: AppState) {
  const markers = state.markers || [];
  const hit = byTownCache.get(markers);
  if (hit?.factories === state.factories) return hit.towns;
  const cached = new Map<TownId, Timed[]>();
  for (const { marker, from } of markerTimes(markers)) {
    if (!isReleaseMarker(marker)) continue;
    const townId = markerFactory(state.factories, marker);
    if (!townId) continue;
    const list = cached.get(townId) ?? [];
    list.push({ marker, from });
    cached.set(townId, list);
  }
  for (const list of cached.values()) list.sort((a, b) => a.from - b.from || a.marker.id.localeCompare(b.marker.id));
  byTownCache.set(markers, { factories: state.factories, towns: cached });
  return cached;
}

/**
 * Ground a banner covers on screen: its pole, the strip under its cloth (which flies screen-right, +x -y) and the
 * ground in front of it (+x +y), where a standing flag would rise across the pole. A grid in screen-aligned
 * axes (u = x - y across, v = x + y down); with a flag's own clearance it keeps flags about 36 px left of the pole,
 * 80 px right of it and 40 px below its foot at full zoom.
 */
export function bannerGround(item: Position) {
  const steps = [0, 0.7, 1.4];
  return steps.flatMap(u => steps.map(v => ({ x: item.x + (u + v) / 2, y: item.y + (v - u) / 2, r: 0.4 })));
}

/** The newest release time among `scoped` towns, so a clip can end on a release tagged after the last commit. */
export function latestReleaseAt(state: AppState, scoped: readonly TownId[]) {
  let latest = -Infinity;
  for (const townId of scoped) for (const r of releasesByTown(state).get(townId) ?? []) latest = Math.max(latest, r.from);
  return latest;
}

/** The banner stands at the hall's east corner, clear of its front, crown and the town name above it. */
export function placeReleases(state: AppState, compounds: readonly Compound[], at: number): PlacedRelease[] {
  const towns = releasesByTown(state);
  if (!towns.size) return [];
  const windowMs = releaseWindowMs(state);
  return compounds.flatMap(c => {
    const releases = towns.get(c.townId);
    const moment = c.snap.founded && releases ? releaseMoment(releases, at, windowMs) : null;
    if (!moment) return [];
    const since = moment.flashFrom === null ? null : secondsSinceReached(state, moment.flashFrom);
    const progress = since === null ? 1 : since / HIGHLIGHT_S;
    const tag = moment.marker.label || moment.marker.id;
    const r = townRx(c.maturity);
    return [{
      x: c.cx + r + 0.15, y: c.cy - r - 0.15, townId: c.townId, marker: moment.marker,
      text: releaseText(tag), prerelease: isPrerelease(tag), more: moment.more,
      flash: progress >= 0 && progress < 1 ? progress : null, maturity: c.maturity,
    }];
  });
}
