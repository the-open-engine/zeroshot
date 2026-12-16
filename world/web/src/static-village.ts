/** In-memory static village atlas store for backend-free interactive embeds. */
import type { VillagePage } from './village-model.js';
import type { VillageRequestOptions } from './village-stream.js';

function isVillagePage(value: unknown): value is VillagePage {
  if (!value || typeof value !== 'object') return false;
  const page = value as Partial<VillagePage>;
  return typeof page.grouping === 'string' && Boolean(page.root) && Boolean(page.tiles && typeof page.tiles === 'object');
}

function keyFor(key: string, grouping: string) {
  return `${grouping}\0${key}`;
}

export class StaticVillageStore {
  private readonly atlases = new Map<string, VillagePage>();

  get size() {
    return this.atlases.size;
  }

  registerPage(key: string, page: VillagePage) {
    if (!key || !isVillagePage(page)) return false;
    this.atlases.set(keyFor(key, page.grouping || 'folders'), page);
    return true;
  }

  registerMap(map: unknown) {
    if (!map || typeof map !== 'object') return false;
    let added = false;
    for (const [key, value] of Object.entries(map as Record<string, unknown>)) {
      if (isVillagePage(value) && this.registerPage(key, value)) added = true;
    }
    return added;
  }

  registerPayload(payload: Record<string, unknown>) {
    let added = false;
    if (payload.atlases) added = this.registerMap(payload.atlases) || added;
    if (isVillagePage(payload.page)) {
      const repoId = typeof payload.repoId === 'string' ? payload.repoId : '';
      const repo = typeof payload.repo === 'string' ? payload.repo : '';
      if (repoId) added = this.registerPage(repoId, payload.page) || added;
      if (repo) added = this.registerPage(repo, payload.page) || added;
    }
    return added;
  }

  private resolve(repo: string, { repoId, grouping = 'folders' }: VillageRequestOptions = {}) {
    if (repoId) {
      const byId = this.atlases.get(keyFor(repoId, grouping));
      if (byId) return byId;
    }
    return this.atlases.get(keyFor(repo, grouping));
  }

  fetch(
    repo: string,
    version?: string,
    tiles: number[] = [],
    paths: string[] = [],
    options: VillageRequestOptions = {},
  ): VillagePage | undefined {
    const atlas = this.resolve(repo, options);
    if (!atlas || !atlas.root) return undefined;
    const grouping = atlas.grouping || options.grouping || 'folders';
    if (!version) {
      return {
        grouping,
        version: atlas.version ?? 'public',
        root: atlas.root,
        tiles: atlas.tiles,
      };
    }
    const subset: VillagePage['tiles'] = {};
    for (const id of tiles) {
      const tile = atlas.tiles[String(id)];
      if (tile) subset[String(id)] = tile;
    }
    const locations: Record<string, number[]> = {};
    for (const path of paths) locations[path] = [];
    return { grouping, tiles: subset, locations };
  }
}
