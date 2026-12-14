import type { HostSnapshot, WorldData, WorldPatch, WorldUpdate } from './model.js';
import { Checkpoint } from './checkpoint.js';
import { projectPatch, type WorldDelta } from './patch.js';
import { checkRevision, timestamp, toWorldSnapshot } from './project.js';

export interface ResyncRequest {
  afterRevision?: number;
  minimumRevision?: number;
}

export interface Publication {
  snapshot: HostSnapshot;
  delta?: WorldDelta;
}

/** A revision gap suspends deltas until the next complete snapshot. */
export class WorldFeed {
  private last?: Checkpoint;
  private recovery?: ResyncRequest;

  constructor(private onGap: (request: ResyncRequest) => void) {}

  get index() { return this.recovery ? undefined : this.last; }

  get current() { return this.index?.snapshot(); }

  clear() {
    this.last = undefined;
    this.recovery = undefined;
  }

  private pause(minimumRevision?: number) {
    if (this.recovery) {
      if (minimumRevision != null && minimumRevision > (this.recovery.minimumRevision ?? -1)) {
        this.recovery.minimumRevision = minimumRevision;
      }
      return;
    }
    this.recovery = { afterRevision: this.last?.revision, minimumRevision };
    this.onGap({ ...this.recovery });
  }

  private stale(input: WorldUpdate) {
    if (input.revision !== undefined) checkRevision(input.revision);
    const previous = this.last;
    if (!previous) return false;
    if (previous.revision !== undefined) {
      return input.revision === undefined || input.revision <= previous.revision;
    }
    return timestamp(input.at) < timestamp(previous.at);
  }

  private replace(input: WorldData) {
    const minimum = this.recovery?.minimumRevision;
    if (minimum !== undefined && (input.revision === undefined || input.revision < minimum)) {
      this.onGap({ ...this.recovery });
      return;
    }
    const snapshot = toWorldSnapshot(input);
    this.last = new Checkpoint(snapshot);
    this.recovery = undefined;
    return "full" as const;
  }

  private change(input: WorldPatch) {
    checkRevision(input.baseRevision);
    checkRevision(input.revision);
    if (input.revision <= input.baseRevision) throw new Error('Invalid World patch revision');
    if (!this.index || input.baseRevision !== this.index.revision) {
      this.pause(input.revision);
      return;
    }
    const delta = projectPatch(this.index.repositories, input);
    this.index.apply(delta);
    return delta;
  }

  update(input: WorldUpdate): Publication | undefined {
    const change = this.ingest(input);
    if (change) return { snapshot: this.current!, delta: change === 'full' ? undefined : change };
  }

  ingest(input: WorldUpdate) {
    try {
      if (this.stale(input)) return;
      return 'baseRevision' in input ? this.change(input) : this.replace(input);
    } catch (error) {
      this.pause(Number.isSafeInteger(input?.revision) ? input.revision : undefined);
      throw error;
    }
  }
}
