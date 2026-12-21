import { readSnapshot } from './snapshot-contract.js';
import { StaticVillageStore } from './static-village.js';
import type { PushHandlers, WorldSnapshot, WorldTransport } from './types.js';
import type { VillagePage } from './village-model.js';
import type { VillageRequestOptions } from './village-stream.js';

/** A single local JSON request, with no live endpoints, streams or pollers. Reload to reread. */
export class SnapshotTransport implements WorldTransport {
  readonly capabilities = { localActions: false, village: false, recording: true };
  private readonly staticVillages = new StaticVillageStore();
  private pending?: Promise<WorldSnapshot>;

  constructor(
    private readonly url: string,
    private readonly request: typeof fetch = globalThis.fetch.bind(globalThis),
    private readonly base = document.baseURI,
  ) {}

  private async load() {
    const url = new URL(this.url, this.base);
    if (!/^https?:$/.test(url.protocol) || url.origin !== new URL(this.base).origin || url.username || url.password) {
      throw new Error('Snapshot URL must be on this origin');
    }
    const response = await this.request(url.href, { cache: 'no-store', redirect: 'error' });
    if (!response.ok) throw new Error(`Snapshot returned ${response.status}`);
    const raw = await response.json();
    const snapshot = readSnapshot(raw);
    const hasVillage = this.staticVillages.registerMap((raw as Record<string, unknown> | null)?.villages);
    this.capabilities.village = hasVillage;
    return { ...snapshot, host: { localActions: false, village: hasVillage } };
  }

  fetchStatus() { return this.pending ??= this.load(); }
  async fetchSkins() { return { skins: [] }; }

  fetchVillage(
    repo: string,
    version?: string,
    tiles: number[] = [],
    paths: string[] = [],
    options: VillageRequestOptions = {},
  ): Promise<VillagePage> {
    if (!this.capabilities.village) return Promise.reject(new Error('Village is disabled'));
    const cached = this.staticVillages.fetch(repo, version, tiles, paths, options);
    if (!cached) return Promise.reject(new Error('Village unavailable'));
    return Promise.resolve(cached);
  }

  subscribePush(handlers: PushHandlers) {
    let stopped = false;
    void this.fetchStatus().then(snapshot => {
      if (stopped) return;
      handlers.onCapabilities?.(this.capabilities);
      handlers.onStatus?.(snapshot);
    }).catch(error => { if (!stopped) handlers.onError?.(String(error)); });
    return () => { stopped = true; };
  }
}
