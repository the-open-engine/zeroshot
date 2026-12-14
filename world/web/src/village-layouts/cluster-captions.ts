import { isWrapperDirectory } from '../village-tree';
import { folders } from '../village-grouping';
import { descendants, type TreeGroup } from './tree';

/**
 * Name a group only when a real directory distinguishes it from its peers.
 * All members must live under it and at least four in five clustered files
 * there must belong to this group. Count peers before packing or replay
 * filtering so neither bundling nor the playhead changes the answer.
 */
function directoryCaptions(peers: TreeGroup[]) {
  const totals = new Map<string, number>();
  const candidates = new Map<TreeGroup, string[]>();
  for (const group of peers) {
    if (!group.ward.cluster) continue;
    const lots = descendants(group);
    if (!lots.length) continue;
    const shared = folders.partsAt(folders.parentOf(lots[0].path));
    for (const { path } of lots) {
      for (let dir = folders.parentOf(path); dir; dir = folders.parentOf(dir)) {
        totals.set(dir, (totals.get(dir) ?? 0) + 1);
      }
      while (shared.length && !folders.contains(shared[shared.length - 1], path)) shared.pop();
    }
    candidates.set(group, shared);
  }

  const captions = new Map<TreeGroup, string>();
  for (const [group, shared] of candidates) {
    if (!shared.length) continue;
    const total = totals.get(shared[shared.length - 1])!;
    if (descendants(group).length * 5 < total * 4) continue;
    // Drop redundant levels when the shorter path identifies exactly the same files.
    captions.set(group, shared.find(dir => totals.get(dir) === total)!);
  }
  return captions;
}

function letters(index: number) {
  let result = '';
  for (let n = index + 1; n > 0; n = Math.floor((n - 1) / 26)) {
    result = String.fromCharCode(65 + (n - 1) % 26) + result;
  }
  return result;
}

/** Assign landmarks once, largest first at each depth. Keep the graph keys for inspection. */
export function clusterCaptions(root: TreeGroup, repo: string) {
  const captions = new Map<TreeGroup, string>();
  const used = new Set([repo]);
  const anonymous: TreeGroup[] = [];
  let parents = [root];
  while (parents.length) {
    const groups: TreeGroup[] = [];
    for (const parent of parents) {
      const names = directoryCaptions(parent.groups);
      for (const group of parent.groups) {
        if (!group.ward.cluster) continue;
        groups.push(group);
        const name = names.get(group);
        if (!name || isWrapperDirectory(name) || used.has(name)) continue;
        captions.set(group, name);
        used.add(name);
      }
    }
    groups.sort((a, b) => b.ward.count - a.ward.count || a.ward.id - b.ward.id);
    for (const group of groups) if (!captions.has(group)) anonymous.push(group);
    parents = groups;
  }
  let next = 0;
  for (const group of anonymous) {
    let name = '';
    do { name = 'Cluster ' + letters(next++); } while (used.has(name));
    captions.set(group, name);
  }
  return captions;
}
