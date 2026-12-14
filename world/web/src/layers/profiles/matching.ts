/** Which declared profile in a town owns a run: exact graph, same topology, or one unambiguous evolution of it. */
import type { GraphProfile, RunDetails } from '../../generated/snapshot';

type Key = 'graphId' | 'factoryId' | 'topologyId';
/** One profile per id, `null` when two profiles claim it. */
type Lookup = Map<string, GraphProfile | null>;

/** An evolved run shares at least this many executable nodes with its profile... */
const MIN_SHARED = 2;
/** ...and this share of the smaller node set lies inside the larger one. */
const MIN_CONTAINED = .75;

/** Resolve once per town. A duplicate key never wins by its position in the list. */
function lookup(profiles: GraphProfile[], key: Key): Lookup {
  const result: Lookup = new Map();
  for (const p of profiles) {
    const id = p[key];
    if (id) result.set(id, result.has(id) ? null : p);
  }
  return result;
}

/** The single declared profile a branch grew from, for example by adding a gate step.
 * Ties between sibling profiles leave the run outdoors rather than guessing. */
function evolvedFrom(profiles: GraphProfile[], nodes: RunDetails['nodes']) {
  const own = new Set(nodes.map(n => n.name));
  let best: GraphProfile | undefined, bestScore = 0, tied = false;
  for (const p of profiles) {
    const theirs = new Set(p.nodes.map(n => n.name));
    const shared = [...own].filter(name => theirs.has(name)).length;
    if (shared < MIN_SHARED || shared < MIN_CONTAINED * Math.min(own.size, theirs.size)) continue;
    const score = shared / (own.size + theirs.size - shared);
    if (score > bestScore) [best, bestScore, tied] = [p, score, false];
    else if (score === bestScore) tied = true;
  }
  return tied ? undefined : best;
}

export type ProfileMatcher = (details: RunDetails) => GraphProfile | undefined;

export function profileMatcher(profiles: GraphProfile[]): ProfileMatcher {
  const factories = lookup(profiles, 'factoryId');
  const graphs = lookup(profiles, 'graphId');
  const topologies = lookup(profiles, 'topologyId');
  // A hosted factory names its own runs; only checkout profiles can have evolved.
  const declared = profiles.filter(p => !p.factoryId);
  const sameGraph = (d: RunDetails, p: GraphProfile) =>
    !d.graphId || d.graphId === p.graphId || (!!d.topologyId && d.topologyId === p.topologyId);
  return d => {
    if (d.factoryId != null) {
      const profile = factories.get(d.factoryId);
      return profile && sameGraph(d, profile) ? profile : undefined;
    }
    // Without its own graph id the details may describe an earlier part of the run.
    if (!d.graphId) return undefined;
    const exact = graphs.has(d.graphId) ? graphs.get(d.graphId) : topologies.get(d.topologyId ?? '');
    if (exact !== undefined) return exact ?? undefined;
    return evolvedFrom(declared, d.nodes);
  };
}
