// Portable reads are separate from the convenience repository/run WorldPatch adapter.
import type {
  Changes, Checkpoint, EntityId, ViewIdentity, WorkspaceState,
} from '../generated/world-read-v1.js';
import { checkRevision } from './project.js';

function sameView(a: ViewIdentity, b: ViewIdentity) {
  return a.id === b.id && a.scope.id === b.scope.id
    && JSON.stringify([...new Set(a.scope.sources)].sort()) === JSON.stringify([...new Set(b.scope.sources)].sort());
}
const key = (id: EntityId) => JSON.stringify([id.source, id.id]);
function sameRecord(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (!a || !b || typeof a !== 'object' || typeof b !== 'object' || Array.isArray(a) !== Array.isArray(b)) return false;
  // Optional object fields set to undefined are omitted by the wire serializer.
  const entries = Object.entries(a).filter(([, value]) => Array.isArray(a) || value !== undefined);
  return entries.length === Object.entries(b).filter(([, value]) => Array.isArray(b) || value !== undefined).length && entries.every(([key, value]) =>
    Object.hasOwn(b, key) && sameRecord(value, (b as Record<string, unknown>)[key]));
}
const collections = ['repositories', 'factories', 'graphs', 'runs', 'executions', 'sessions', 'artifacts', 'work'] as const;
const relationCollections = ['eligibility', 'repositoryRelations', 'aliases'] as const;

type Edits<T> = { upsert: T[]; remove: EntityId[] };

function edit<T extends { id: EntityId }>(rows: T[], edits: Edits<T>): T[] {
  const changed = new Set<string>();
  for (const id of [...edits.remove, ...edits.upsert.map(row => row.id)]) {
    if (changed.has(key(id))) throw new Error('Conflicting World edits');
    changed.add(key(id));
  }
  const index = new Map(rows.map(row => [key(row.id), row]));
  for (const id of edits.remove) index.delete(key(id));
  for (const row of edits.upsert) index.set(key(row.id), row);
  return [...index.values()];
}

function validate(checkpoint: Checkpoint) {
  checkRevision(checkpoint.position.revision);
  const view = checkpoint.position.view;
  if (!view.id || !view.scope.id || checkpoint.state.scope.id !== view.scope.id
    || !sameView(view, { ...view, scope: checkpoint.state.scope })) throw new Error('Invalid World scope');
  const observations = checkpoint.state.extensionObservations;
  if (observations !== undefined && !Array.isArray(observations)) throw new Error('Invalid World extension observations');
  for (const name of relationCollections) {
    if (!Array.isArray(checkpoint.state[name])) throw new Error('Invalid World relation collection');
  }
  for (const name of collections) {
    if (!Array.isArray(checkpoint.state[name])) throw new Error('Invalid World entity collection');
    const seen = new Set<string>();
    for (const row of checkpoint.state[name]) {
      if (!row.id.source || !row.id.id || !view.scope.sources.includes(row.id.source) || seen.has(key(row.id))) throw new Error('Invalid World identity');
      seen.add(key(row.id));
    }
  }
}

/** Own one authenticated view. A reset or any invalid change immediately clears retained rows. */
export class WorldViewCache {
  #view: ViewIdentity;
  #checkpoint?: Checkpoint;
  constructor(view: ViewIdentity) { this.#view = structuredClone(view); }
  get checkpoint(): Checkpoint | undefined { return this.#checkpoint && structuredClone(this.#checkpoint); }
  changeView(view: ViewIdentity) {
    if (!sameView(view, this.#view)) this.#checkpoint = undefined;
    this.#view = structuredClone(view);
  }
  replace(checkpoint: Checkpoint) {
    this.#checkpoint = undefined;
    if (!sameView(this.#view, checkpoint.position.view)) throw new Error('World checkpoint required');
    validate(checkpoint);
    this.#checkpoint = structuredClone(checkpoint);
  }
  apply(change: Changes) {
    try {
      change = structuredClone(change);
      const base = this.#checkpoint;
      if (!base || !sameView(this.#view, change.position.view) || change.baseRevision !== base.position.revision
        || change.position.revision <= change.baseRevision) throw new Error('World checkpoint required');
      checkRevision(change.baseRevision);
      checkRevision(change.position.revision);
      for (const name of collections) {
        const edits = change.changes[name];
        if (!Array.isArray(edits?.upsert) || !Array.isArray(edits?.remove)) throw new Error('Invalid World edits');
      }
      const next = structuredClone(base);
      for (const graph of change.changes.graphs.upsert) {
        const previous = next.state.graphs.find(row => key(row.id) === key(graph.id));
        if (previous && !sameRecord(previous, graph)) throw new Error('Changed World graph version');
      }
      // Each collection has the same edit semantics; retain its generated element type.
      const replace = <K extends typeof collections[number]>(name: K) => {
        next.state[name] = edit(next.state[name] as Array<{ id: EntityId }>, change.changes[name] as Edits<{ id: EntityId }>) as WorkspaceState[K];
      };
      for (const name of collections) replace(name);
      for (const name of relationCollections) {
        const rows = change.changes[name];
        if (rows !== undefined) Object.assign(next.state, { [name]: rows });
      }
      if (change.changes.extensionObservations === null) delete next.state.extensionObservations;
      else if (change.changes.extensionObservations !== undefined) next.state.extensionObservations = change.changes.extensionObservations;
      if (change.changes.extensions !== undefined) {
        if (!change.changes.extensions || typeof change.changes.extensions !== 'object' || Array.isArray(change.changes.extensions)) throw new Error('Invalid World extensions');
        const old = next.state as WorkspaceState & Record<string, unknown>;
        for (const name of Object.keys(old)) {
          if (!collections.includes(name as typeof collections[number]) && !['scope', 'eligibility', 'repositoryRelations', 'aliases', 'extensionObservations'].includes(name)) delete old[name];
        }
        for (const name of Object.keys(change.changes.extensions)) {
          if (collections.includes(name as typeof collections[number]) || ['scope', 'eligibility', 'repositoryRelations', 'aliases', 'extensionObservations'].includes(name)) throw new Error('Reserved World extension');
        }
        next.state = { ...old, ...change.changes.extensions };
      }
      next.position = structuredClone(change.position);
      next.coverage = structuredClone(change.coverage);
      next.capabilities = structuredClone(change.capabilities);
      validate(next);
      this.#checkpoint = next;
    } catch (error) {
      this.#checkpoint = undefined;
      throw error;
    }
  }
}
