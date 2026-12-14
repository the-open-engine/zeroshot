/** Pure containment queries. Paths are opaque keys outside this folder implementation. */
export interface Grouping {
  /** The immediate parent, or the empty village root for a top-level key. */
  parentOf(path: string): string;
  /** Inclusive containment. The empty village root holds every key. */
  contains(parent: string, path: string): boolean;
  /** The top-level key, including the file itself for a root file. */
  topGroup(path: string): string;
  /** The most specific available holder of any path, keeping the first among ties. */
  deepestHolder<T>(path: string | readonly string[], holders: Iterable<T>, pathOf: (holder: T) => string | undefined): T | undefined;
  /** Ancestor keys from the top level through this key, without the empty root. */
  partsAt(path: string): string[];
}

function parentOf(path: string) {
  const slash = path.lastIndexOf('/');
  return slash > 0 ? path.slice(0, slash) : '';
}

function contains(parent: string, path: string) {
  return parent === '' || parent === path || path.startsWith(parent + '/');
}

function partsAt(path: string) {
  if (!path) return [];
  const parts = path.split('/');
  return parts.map((_, i) => parts.slice(0, i + 1).join('/'));
}

function deepestHolder<T>(path: string | readonly string[], holders: Iterable<T>, pathOf: (holder: T) => string | undefined) {
  const paths = typeof path === 'string' ? [path] : path;
  let best: T | undefined, depth = -1;
  for (const holder of holders) {
    const key = pathOf(holder);
    if (key === undefined || key.length <= depth || !paths.some(p => contains(key, p))) continue;
    best = holder;
    depth = key.length;
  }
  return best;
}

export const folders: Grouping = Object.freeze({
  parentOf, contains, topGroup: (path: string) => path.split('/')[0], deepestHolder, partsAt,
});

/** The selected grouping. Consumers do not depend on folder separators. */
export const grouping: Grouping = folders;

/** Display only. Callers choose their existing fallback for an empty final component. */
export function baseName(path: string) {
  return path.slice(path.lastIndexOf('/') + 1);
}

/** The top folder of a file, or no folder for a root file. */
export function topFolder(file: string) {
  return grouping.parentOf(file) ? grouping.topGroup(file) || undefined : undefined;
}

/** Replay buildings represent at most two folder levels above a file. */
export function buildingPath(file: string) {
  return grouping.partsAt(grouping.parentOf(file)).slice(0, 2).at(-1) ?? '';
}

/** A changed file's display path inside a folder. The '.' district holds root files only. */
export function folderRelativeFile(folder: string, file: string): string | undefined {
  if (folder === '.') return file.includes('/') ? undefined : file;
  return file.startsWith(folder + '/') ? file.slice(folder.length + 1) : undefined;
}

const groupings = new WeakMap<Map<string, string>, Grouping>();
export function treeGrouping(parents?: Map<string, string>): Grouping {
  if (!parents) return folders;
  const cached = groupings.get(parents);
  if (cached) return cached;
  const partsAt = (path: string) => {
    const parts = [], seen = new Set<string>();
    for (let key = path; key && !seen.has(key); key = parents.get(key) ?? '') {
      parts.unshift(key); seen.add(key);
    }
    return parts;
  };
  const contains = (parent: string, path: string) => !parent || partsAt(path).includes(parent);
  const result: Grouping = {
    parentOf: path => parents.get(path) ?? '', partsAt, contains,
    topGroup: path => partsAt(path)[0] ?? '',
    deepestHolder(path, holders, pathOf) {
      const paths = typeof path === 'string' ? [path] : path;
      let best, depth = -1;
      for (const holder of holders) {
        const key = pathOf(holder);
        if (key === undefined || !paths.some(p => contains(key, p))) continue;
        const d = partsAt(key).length;
        if (d > depth) { best = holder; depth = d; }
      }
      return best;
    },
  };
  groupings.set(parents, result);
  return result;
}
