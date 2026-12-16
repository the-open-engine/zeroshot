/** Versioned per-repo tile stream; stale replies cannot install into a newer revision. */
import type { Tiles, VillagePage, VillageTarget, Ward } from './village-types.js';
export type { VillageTarget };

export type VillageRequestOptions = Pick<VillageTarget, 'repoId' | 'grouping'>;

export type FetchVillage = (
  repo: string,
  version?: string,
  tiles?: number[],
  paths?: string[],
  options?: VillageRequestOptions,
) => Promise<VillagePage>;

export class VillageStream {
  locations: Record<string, number[]> = Object.create(null);
  tiles: Tiles = new Map();
  root?: Ward;
  version?: string;
  error = '';
  private arrived = new Map<number, number>();
  private busy = false;
  private pendingRefresh = false;
  private disposed = false;
  private timer?: ReturnType<typeof setTimeout>;
  private historyTimer?: ReturnType<typeof setTimeout>;
  private historyDelay = 1000;
  dispose() { this.disposed = true; clearTimeout(this.timer); clearTimeout(this.historyTimer); }
  /** Ask for the root again, once at a time and backing off: the server replaces a head-only atlas after its history replay. */
  awaitHistory(delayMs?: number) {
    if (this.disposed || this.historyTimer) return;
    const delay = delayMs ?? this.historyDelay;
    this.historyTimer = setTimeout(() => { this.historyTimer = undefined; void this.refresh(); }, delay);
    if (delayMs === undefined) this.historyDelay = Math.min(10_000, this.historyDelay * 2);
  }
  private retry(delay: number) {
    clearTimeout(this.timer);
    this.nextRetry = Date.now() + delay;
    if (!this.disposed) this.timer = setTimeout(() => void this.refresh(), delay);
  }
  private nextRetry = 0;

  readonly target: VillageTarget;

  constructor(
    target: string | VillageTarget,
    private fetch: FetchVillage,
    private changed: () => void,
  ) {
    this.target = typeof target === 'string' ? { factory: target, grouping: 'folders' } : { ...target, grouping: target.grouping ?? 'folders' };
  }

  private page(version?: string, ids?: number[], paths?: string[]) {
    return this.fetch(this.target.factory, version, ids, paths, { repoId: this.target.repoId, grouping: this.target.grouping });
  }

  opacity(id: number, now: number, instant = false) {
    if (instant) return 1;
    return Math.min(1, (now - (this.arrived.get(id) ?? -Infinity)) / 180);
  }

  private applyRoot(page: VillagePage) {
    if ('unavailable' in page) throw Error(String(page.unavailable));
    if (!page.root || !page.version) throw Error('Village unavailable');
    if (page.version !== this.version) {
      this.tiles = new Map();
      this.arrived.clear();
      this.locations = Object.create(null);
    }
    this.version = page.version;
    this.root = page.root;
    this.install(page);
  }

  async refresh(force = false) {
    if (this.disposed) return;
    if (force) {
      clearTimeout(this.timer);
      this.nextRetry = 0;
    }
    if (this.busy) {
      if (force) this.pendingRefresh = true;
      return;
    }
    if (!force && Date.now() < this.nextRetry) return;
    this.busy = true;
    this.pendingRefresh = false;
    try {
      const page = await this.page();
      if (this.disposed) return;
      if (page.loading) { this.retry(300); return; }
      this.applyRoot(page);
    } catch (error) {
      this.error = error instanceof Error ? error.message : 'Could not load this village';
      this.nextRetry = Date.now() + 3000;
    } finally {
      this.busy = false;
      if (!this.disposed) {
        this.changed();
        if (this.pendingRefresh) {
          this.pendingRefresh = false;
          void this.refresh(true);
        }
      }
    }
  }
  request(ids: number[], paths: string[] = []) {
    if (this.disposed || this.busy || !this.version || Date.now() < this.nextRetry) return;
    const unique = [...new Set(ids)].filter(id => !this.tiles.has(id));
    const missing = [...new Set(paths)].filter(path => !Object.hasOwn(this.locations, path));
    if (unique.length || missing.length) void this.load(unique.slice(0, 32), missing.slice(0, 32));
  }

  private async load(ids: number[], paths: string[]) {
    this.busy = true;
    const expected = this.version;
    try {
      const page = await this.page(expected, ids, paths);
      if (this.disposed) return;
      if (page.loading) { this.retry(300); return; }
      if (this.version === expected) {
        this.install(page);
        for (const path of paths) {
          if (!Object.hasOwn(this.locations, path)) this.locations[path] = [];
        }
      }
    } catch {
      this.error = 'Could not load these streets';
      this.retry(2000);
    } finally {
      this.busy = false;
      if (!this.disposed) {
        this.changed();
        if (this.pendingRefresh) {
          this.pendingRefresh = false;
          void this.refresh(true);
        }
      }
    }
  }

  private install(page: VillagePage) {
    Object.assign(this.locations, page.locations);
    const now = performance.now();
    for (const [key, tile] of Object.entries(page.tiles)) {
      const id = Number(key);
      if (!this.tiles.has(id) && id !== this.root?.id) this.arrived.set(id, now);
      this.tiles.set(id, tile);
    }
    this.error = '';
  }
}
