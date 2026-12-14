import { readSnapshot } from './snapshot-contract.js';
import type { PushHandlers, WorldSnapshot, WorldTransport } from './types.js';

/** A single local JSON request, with no live endpoints, streams or pollers. Reload to reread. */
export class SnapshotTransport implements WorldTransport {
  readonly capabilities = { localActions: false, chat: false, village: false, recording: true };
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
    const snapshot = readSnapshot(await response.json());
    return { ...snapshot, host: { localActions: false, chat: false, village: false } };
  }

  fetchStatus() { return this.pending ??= this.load(); }
  async fetchSkins() { return { skins: [] }; }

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
