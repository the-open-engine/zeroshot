import type { TreeGroup } from './tree';

function letters(index: number) {
  let result = '';
  for (let n = index + 1; n > 0; n = Math.floor((n - 1) / 26)) {
    result = String.fromCharCode(65 + (n - 1) % 26) + result;
  }
  return result;
}

/** Label the full graph before packing or playback can hide any members.
 * Largest groups come first within each depth. Keep original paths for inspection. */
export function clusterCaptions(root: TreeGroup, repo: string) {
  const captions = new Map<TreeGroup, string>();
  let next = 0;
  let level = [root];
  while (level.length) {
    level = level.flatMap(parent => parent.groups);
    const clusters = level.filter(group => group.ward.cluster);
    clusters.sort((a, b) => b.ward.count - a.ward.count || a.ward.id - b.ward.id);
    for (const group of clusters) {
      let caption = 'Cluster ' + letters(next++);
      if (caption === repo) caption = 'Cluster ' + letters(next++);
      captions.set(group, caption);
    }
  }
  return captions;
}
