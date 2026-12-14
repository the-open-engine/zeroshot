import type { Checkpoint } from './checkpoint.js';
import { WorldFeed, type ResyncRequest } from './feed.js';
import type { WorldUpdate } from './model.js';
import { negotiate } from './protocol.js';
import { RunHistoryError } from './source.js';

export interface SessionOptions {
  toolbarLink?: { label: string; href: string };
  loadRun?(id: string): Promise<void>;
  onOpenRun?(id: string): void;
  onOpenRepository?(id: string): void;
  onError?(error: Error): void;
  onResync?(request: ResyncRequest): void;
}

type Send = (type: string, payload: unknown) => void;

function open(snapshot: Checkpoint, options: SessionOptions, entity: { kind: string; id: string }) {
  if (entity.kind === 'run' && snapshot.run(entity.id)) options.onOpenRun?.(entity.id);
  if (entity.kind === 'repository' && snapshot.repositories.has(entity.id)) options.onOpenRepository?.(entity.id);
}

function historyMessage(error: unknown) {
  if (error instanceof RunHistoryError && error.reason === 'removed') return 'This run is no longer available.';
  return 'History unavailable. Reopen Details to retry.';
}

export class HostSession {
  private readonly feed: WorldFeed;
  private features = negotiate();
  private ready = false;
  private generation = 0;

  constructor(private options: SessionOptions, private send: Send) {
    this.feed = new WorldFeed(request => {
      if (this.ready) this.capabilities(false);
      if (options.onResync) options.onResync(request);
      else options.onError?.(new Error('World needs a replacement snapshot'));
    });
  }

  private capabilities(enabled: boolean) {
    this.send('capabilities', {
      openRun: enabled && !!this.options.onOpenRun, openRepository: enabled && !!this.options.onOpenRepository,
      runHistory: enabled && !!this.options.loadRun,
      localActions: false, chat: false, village: false, recording: false, runActions: false,
    });
  }

  private full() {
    const snapshot = this.feed.current;
    if (snapshot && this.options.toolbarLink) snapshot.host = { ...snapshot.host, toolbarLink: { ...this.options.toolbarLink } };
    this.capabilities(!!snapshot);
    if (snapshot) this.send('status', snapshot);
  }

  update(data: WorldUpdate) {
    const publication = this.feed.ingest(data);
    if (!publication) return;
    if (!this.ready) return;
    if (this.features.patches && publication !== 'full') this.send('patch', publication);
    else this.full();
  }

  private connect({ schemaVersion, hostProtocol }: { schemaVersion: number; hostProtocol?: Parameters<typeof negotiate>[0] }) {
    this.generation++;
    this.ready = schemaVersion === 1;
    if (!this.ready) return this.options.onError?.(new Error('Incompatible World viewer'));
    this.features = negotiate(hostProtocol);
    this.full();
  }

  private async history({ id, runId }: { id: number; runId: string }) {
    const generation = this.generation;
    try {
      if (!this.feed.index?.run(runId)) throw new RunHistoryError('removed');
      if (!this.options.loadRun) throw new RunHistoryError('failed');
      await this.options.loadRun(runId);
      if (generation === this.generation) this.send('history-result', { id });
    } catch (error) {
      if (generation === this.generation) this.send('history-result', { id, error: historyMessage(error) });
    }
  }

  private navigate(entity: { kind: string; id: string }) {
    if (this.feed.index) open(this.feed.index, this.options, entity);
  }

  receive(message: MessageEvent['data']) {
    const { type, payload } = message ?? {};
    if (type === 'zeroshot-world:ready') return this.connect(message);
    if (!this.ready) return;
    if (type === 'zeroshot-world:resync') return this.full();
    if (!payload) return;
    if (type === 'zeroshot-world:navigate') return this.navigate(payload);
    if (type === 'zeroshot-world:history') void this.history(payload);
    if (type === 'zeroshot-world:error') this.options.onError?.(new Error(String(payload.message)));
  }

  close() {
    this.feed.clear();
    this.generation++;
    this.ready = false;
  }
}
