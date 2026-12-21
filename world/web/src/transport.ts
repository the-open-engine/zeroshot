import { reducePatch, type WorldDelta } from './host/patch';
import { HOST_PROTOCOL } from './host/protocol';
import { readSnapshot, WORLD_SCHEMA_VERSION } from './snapshot-contract.js';
import { StaticVillageStore } from './static-village.js';
import { WorldEvents } from './world-events';
import type { BrowseFolderResult, RepoSuggestion, TargetCatalog, TargetMutationResult } from './target-types';
import type { VillageRequestOptions } from './village-stream.js';
import type { VillagePage } from './village-model.js';
import type {
  PushHandlers, SkinCatalog, WorldCapabilities,
  WorldEntity, WorldSnapshot, WorldTransport,
} from './types';

export class LoopbackTransport implements WorldTransport {
  readonly capabilities: WorldCapabilities = { localActions: true, recording: true, village: true };

  private readonly events = new WorldEvents();
  private readonly staticVillages = new StaticVillageStore();

  constructor(private readonly request: typeof fetch = globalThis.fetch.bind(globalThis)) {}

  applyHost(snapshot: WorldSnapshot) {
    const host = snapshot.host;
    this.capabilities.localActions = host?.localActions !== false;
    const hasStatic = this.staticVillages.registerMap((snapshot as Record<string, unknown>).villages);
    this.capabilities.village = hasStatic || this.staticVillages.size > 0 || host?.village !== false;
  }

  private async json<T>(path: string): Promise<T> {
    const response = await this.request(path);
    if (!response.ok) throw new Error(`${path} returned ${response.status}`);
    return response.json();
  }

  fetchVillage(repo: string, version?: string, tiles: number[] = [], paths: string[] = [], options: VillageRequestOptions = {}) {
    if (!this.capabilities.village) return Promise.reject(new Error('Village is disabled'));
    const cached = this.staticVillages.fetch(repo, version, tiles, paths, options);
    if (cached) return Promise.resolve(cached);
    const { repoId, grouping = 'folders' } = options;
    const query = new URLSearchParams({repo, grouping});
    if (repoId) query.set('repoId', repoId);
    if (version) query.set('version', version);
    if (paths.length) query.set('paths',JSON.stringify(paths));
    if (tiles.length) query.set('tiles', tiles.join(','));
    // Older servers ignore view and return the requested batch instead.
    if (grouping === 'dependencies' && version && tiles.length && !paths.length) query.set('view', 'tree');
    return this.json<VillagePage>('api/village?' + query);
  }

  async fetchStatus() {
    const snapshot = readSnapshot(await this.json<unknown>('status.json'));
    this.applyHost(snapshot);
    return snapshot;
  }
  fetchSkins() { return this.json<SkinCatalog>('skins.json'); }

  private async postJson<T>(path: string, body: unknown): Promise<T> {
    const response = await this.request(path, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    });
    const payload = await response.json().catch(() => ({ error: `HTTP ${response.status}` }));
    if (!response.ok) throw new Error(payload?.error || `Request failed (HTTP ${response.status})`);
    return payload as T;
  }

  private requireLocalActions() {
    if (!this.capabilities.localActions) throw new Error('Local actions are disabled');
  }


  async refreshHistory() {
    this.requireLocalActions();
    await this.postJson('api/refresh', {});
  }

  async fetchTargets() { this.requireLocalActions(); return this.json<TargetCatalog>('api/targets'); }

  async suggestTargets(query: string) {
    this.requireLocalActions();
    const res = await this.json<{ suggestions: RepoSuggestion[] }>(
      `api/targets/suggest?q=${encodeURIComponent(query)}`,
    );
    return res.suggestions || [];
  }

  async addTarget(path: string) {
    this.requireLocalActions();
    return this.postJson<TargetMutationResult>('api/targets/add', { path });
  }

  async removeTarget(target: string, alsoHide = false) {
    this.requireLocalActions();
    return this.postJson<TargetMutationResult>('api/targets/remove', { target, alsoHide });
  }

  async setTargetVisibility(target: string, visible: boolean, promote = false) {
    this.requireLocalActions();
    return this.postJson<TargetMutationResult>('api/targets/visibility', { target, visible, promote });
  }

  async clearHiddenTargets() {
    this.requireLocalActions();
    return this.postJson<TargetMutationResult>('api/targets/clear-hidden', {});
  }

  async browseTargetFolder(initialDir?: string) {
    this.requireLocalActions();
    return this.postJson<BrowseFolderResult>('api/targets/browse', initialDir ? { initialDir } : {});
  }

  subscribeStatus(receive: (data: WorldSnapshot) => void, connection: (open: boolean) => void) {
    return this.events.subscribe(event => {
      if (event.type === 'error') connection(false);
      try {
        if (event.type !== 'status') return;
        const data = readSnapshot(JSON.parse(event.data));
        this.applyHost(data);
        connection(true);
        receive(data);
      } catch { connection(false); }
    });
  }


}

function emptySnapshot(): WorldSnapshot {
  return { schemaVersion: WORLD_SCHEMA_VERSION, loading: true, at: '', factories: [], expeditions: [], expeditionTimeline: [],
    externalAgents: [], externalAgentTimeline: [], relations: [] };
}

export class EmbeddedTransport implements WorldTransport {
  readonly capabilities: WorldCapabilities = { localActions: false, recording: true };
  private nextRequestId = 0;
  private status = emptySnapshot();
  private nextPaint?: number;
  private controlsOnly = true;
  private awaitingCheckpoint = false;
  private readonly staticVillages = new StaticVillageStore();

  constructor(
    private readonly host: Pick<Window, 'parent' | 'addEventListener' | 'removeEventListener'> = window,
    private readonly parentOrigin = new URL(document.referrer || document.baseURI).origin,
  ) {}

  navigate(entity: WorldEntity) {
    const allowed = entity.kind === 'repository' ? this.capabilities.openRepository : this.capabilities.openRun;
    if (allowed && entity.id) this.host.parent.postMessage({ type: 'zeroshot-world:navigate', payload: entity }, this.parentOrigin);
  }

  reportError(message: string) {
    this.host.parent.postMessage({ type: 'zeroshot-world:error', payload: { message } }, this.parentOrigin);
  }

  async fetchStatus() { return this.status; }
  async fetchSkins(): Promise<SkinCatalog> { return { skins: [] }; }

  private requestHost<T>(
    requestType: string,
    resultType: string,
    payload: Record<string, unknown>,
    parse: (reply: Record<string, unknown>) => T,
    timeoutMessage: string,
  ): Promise<T> {
    const id = ++this.nextRequestId;
    return new Promise((resolve, reject) => {
      const cleanup = () => {
        clearTimeout(timer);
        this.host.removeEventListener('message', receive);
      };
      const receive = (event: MessageEvent) => {
        if (!this.fromHost(event) || event.data?.type !== resultType) return;
        const reply = event.data.payload;
        if (reply?.id !== id) return;
        cleanup();
        try { resolve(parse(reply)); }
        catch (error) { reject(error); }
      };
      const timer = setTimeout(() => { cleanup(); reject(new Error(timeoutMessage)); }, 15000);
      this.host.addEventListener('message', receive);
      this.host.parent.postMessage({ type: requestType, payload: { id, ...payload } }, this.parentOrigin);
    });
  }

  fetchVillage(repo: string, version?: string, tiles: number[] = [], paths: string[] = [], options: VillageRequestOptions = {}): Promise<VillagePage> {
    if (!this.capabilities.village) return Promise.reject(new Error('Village is disabled'));
    const cached = this.staticVillages.fetch(repo, version, tiles, paths, options);
    if (cached) return Promise.resolve(cached);
    const { repoId, grouping = 'folders' } = options;
    return this.requestHost(
      'zeroshot-world:village-request',
      'zeroshot-world:village-result',
      { repo, repoId, version, tiles, paths, grouping },
      reply => {
        if (reply.error) throw new Error(String(reply.error));
        return reply.page as VillagePage;
      },
      'Host village request timed out',
    );
  }

  private fromHost(event: MessageEvent) {
    if (event.source === this.host.parent) return event.origin === this.parentOrigin;
    return false;
  }

  private updateCapabilities(patch: Partial<WorldCapabilities>) {
    for (const key of ['recording', 'village', 'openRepository', 'openRun'] as const) {
      if (typeof patch[key] === 'boolean') this.capabilities[key] = patch[key];
    }
  }

  private cancelPaint() {
    if (this.nextPaint !== undefined) cancelAnimationFrame(this.nextPaint);
    this.nextPaint = undefined;
    this.controlsOnly = true;
  }

  private checkpoint(payload: unknown, handlers: PushHandlers) {
    try {
      const next = readSnapshot(payload);
      const previous = this.status.hostRevision;
      if (previous != null && (next.hostRevision == null || next.hostRevision < previous)) return;
      this.cancelPaint();
      this.status = next;
      this.awaitingCheckpoint = false;
      const inlineVillages = (payload as Record<string, unknown> | null)?.villages;
      if (this.staticVillages.registerMap(inlineVillages)) {
        if (!this.capabilities.village) {
          this.capabilities.village = true;
          handlers.onCapabilities?.(this.capabilities);
        }
        handlers.onVillageAtlas?.();
      }
    } catch (error) {
      this.reportError(String(error));
      return;
    }
    handlers.onStatus?.(this.status);
  }

  private patch(delta: WorldDelta, handlers: PushHandlers) {
    if (this.awaitingCheckpoint) return;
    const current = this.status;
    if (current.hostRevision != null && delta.revision <= current.hostRevision) return;
    try {
      if (current.loading || current.hostRevision == null) throw new Error('World needs a checkpoint');
      const change = reducePatch(current, delta);
      this.status = change.snapshot;
      this.controlsOnly &&= change.controlsOnly;
    } catch {
      this.awaitingCheckpoint = true;
      this.capabilities.runActions = false;
      handlers.onCapabilities?.(this.capabilities);
      this.host.parent.postMessage({ type: 'zeroshot-world:resync' }, this.parentOrigin);
      return;
    }
    // Reduce every transition. Publish a burst to the layout engine only once per paint.
    const flush = () => {
      const controlsOnly = this.controlsOnly;
      this.nextPaint = undefined;
      this.controlsOnly = true;
      handlers.onStatus?.(this.status, controlsOnly);
    };
    if (typeof requestAnimationFrame !== 'function') return flush();
    this.nextPaint ??= requestAnimationFrame(flush);
  }

  subscribePush(handlers: PushHandlers) {
    const receive = (event: MessageEvent) => {
      if (!this.fromHost(event) || !event.data?.payload) return;
      const { type, payload } = event.data;
      switch (type) {
        case 'zeroshot-world:status':
          this.checkpoint(payload, handlers);
          break;
        case 'zeroshot-world:patch':
          this.patch(payload, handlers);
          break;
        case 'zeroshot-world:capabilities':
          this.updateCapabilities(payload);
          if (this.staticVillages.size > 0) this.capabilities.village = true;
          handlers.onCapabilities?.(this.capabilities);
          break;
        case 'zeroshot-world:village-atlas':
          if (this.staticVillages.registerPayload(payload)) {
            if (!this.capabilities.village) {
              this.capabilities.village = true;
              handlers.onCapabilities?.(this.capabilities);
            }
            handlers.onVillageAtlas?.();
          }
          break;
        case 'zeroshot-world:visibility':
          if (typeof payload.paused === 'boolean') handlers.onVisibility?.(payload.paused);
          break;
        case 'zeroshot-world:display': {
          const skin = typeof payload.skin === 'string' ? payload.skin : undefined;
          const lighting = payload.lighting === 'day' || payload.lighting === 'night' ? payload.lighting : undefined;
          if (skin !== undefined || lighting !== undefined) handlers.onDisplay?.({ skin, lighting });
          break;
        }
      }
    };
    this.host.addEventListener('message', receive);
    this.host.parent.postMessage({ type: 'zeroshot-world:ready', schemaVersion: WORLD_SCHEMA_VERSION, hostProtocol: HOST_PROTOCOL }, this.parentOrigin);
    return () => {
      this.cancelPaint();
      this.host.removeEventListener('message', receive);
    };
  }
}
