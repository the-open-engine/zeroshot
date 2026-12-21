import { useEffect, useState } from 'react';
import type { Document, GraphNode } from './domain';
import { calledProfiles, type SavedProfile, type SavedProfiles } from './profile-calls';
import type { ProfileStore } from './workspace-services';

const none: SavedProfiles = {};

/**
 * The saved profiles a draft runs, and those they run in turn, each read once. `version` is
 * anything that changes when a profile is saved: everything the draft runs is then read again, and
 * what was read before stays in place until the new reading arrives. What the draft does not run
 * at that moment is dropped, so a draft that runs it later reads it as it was saved.
 */
export function useCalledProfiles(
  store: ProfileStore,
  document: Document | undefined,
  version: unknown
): SavedProfiles {
  const [read, setRead] = useState<{ version: unknown; saved: SavedProfiles }>({
    version,
    saved: none,
  });
  const { saved } = read;
  const stale = read.version !== version;
  const wanted = new Set<string>();
  const reach = (root: GraphNode) => {
    for (const name of calledProfiles(root)) {
      if (wanted.has(name)) continue;
      wanted.add(name);
      const profile = saved[name];
      if (profile) reach(profile.graph.root);
    }
  };
  if (document) reach(document.graph.root);
  const missing = [...wanted].filter((name) => stale || !Object.hasOwn(saved, name)).sort();
  const key = missing.join('\n');
  useEffect(() => {
    if (!missing.length) {
      // Nothing on view to read again; what an earlier draft read may have been saved since.
      if (stale) setRead({ version, saved: none });
      return;
    }
    let live = true;
    void Promise.all(
      missing.map((name) =>
        store.load(name).then(
          ({ profile }): [string, SavedProfile | null] => [
            name,
            { graph: profile.graph, runtime: profile.runtime },
          ],
          (): [string, SavedProfile | null] => [name, null]
        )
      )
    ).then((entries) => {
      if (live)
        setRead((previous) => ({
          version,
          // Readings of one version add up; the first reading of a new version replaces them.
          saved: { ...(stale ? none : previous.saved), ...Object.fromEntries(entries) },
        }));
    });
    return () => {
      live = false;
    };
  }, [store, key, version]);
  return saved;
}
