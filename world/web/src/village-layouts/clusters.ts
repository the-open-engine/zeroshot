/** Bound street routing and floor plans without cutting a community from the import hierarchy. */
import { clusterCaptions } from './cluster-captions';
import { baseName } from '../village-grouping';
import type { Lot, Tiles, Ward } from '../village-types';
import { treeGroups, treeParents, type LayoutTree, type TreeGroup } from './tree';

const DISTRICTS = 20;
const HOUSES = 10; // Outdoor houses per street neighborhood; interiors below still obey room caps.
const ROOMS = 4; // Leave space for the group's own file beside its child rooms.
const CRATES = 12;

type Item = TreeGroup | Lot;
const pathOf = (item: Item) => 'ward' in item ? item.ward.path : item.path;
const sizeOf = (item: Item) => 'ward' in item ? item.ward.count : 1;
const isCommunity = (item: Item): item is TreeGroup => 'ward' in item && !!item.ward.clusterCaption;

function representative(item: Item): Lot | undefined {
  if (!('ward' in item)) return item;
  return item.lots.find(l => l.path === item.ward.file) ?? item.ward.landmarks[0] ?? item.lots[0]
    ?? (item.groups.length ? representative(item.groups[0]) : undefined);
}

// The server emits children before parents. Restore that order after the spatial
// packer has rotated the blocks, so the hierarchy's largest communities lead.
function peers(node: TreeGroup) {
  const children = [...node.groups].sort((a, b) => a.ward.id - b.ward.id);
  return [...children, ...node.lots.filter(l => l.path !== node.ward.file)];
}

class Clusters {
  readonly tiles: Tiles = new Map();
  private nextId = 0;
  /** Every key in the tree and the last segment an inspector row shows for it. */
  private readonly used = new Set<string>();

  constructor(tree: LayoutTree, root: TreeGroup, private readonly captions: Map<TreeGroup, string>) {
    for (const id of tree.tiles.keys()) this.nextId = Math.max(this.nextId, id + 1);
    for (const key of treeParents(root).keys()) this.used.add(key).add(baseName(key));
  }

  /**
   * A bundle is a run of leftover siblings, so it reads as that run: `first … last`. Community names
   * belong to the server; a bundle never claims one, a folder's label or another bundle's.
   */
  private label(items: Item[]) {
    const base = `${baseName(pathOf(items[0]))} … ${baseName(pathOf(items[items.length - 1]))}`;
    let label = base;
    for (let n = 2; this.used.has(label); n++) label = `${base} (${n})`;
    this.used.add(label);
    return label;
  }

  // A one-file leaf needs a crate, not an extra room containing only that crate.
  private leaf(item: Item): Item {
    if (!('ward' in item) || item.groups.length || item.lots.length !== 1 || item.ward.file !== item.lots[0].path) return item;
    this.tiles.delete(item.ward.id);
    return item.lots[0];
  }

  private cluster(items: Item[], street: boolean, depth: number): TreeGroup {
    const count = items.reduce((n, item) => n + sizeOf(item), 0);
    const candidates = items.map(representative).filter((l): l is Lot => !!l);
    const hubs = candidates.sort((a, b) => (b.importers ?? 0) - (a.importers ?? 0) || (b.loc ?? 0) - (a.loc ?? 0));
    const path = this.label(items);
    const ward: Ward = { id: this.nextId++, path, bundleLabel: path, cluster: true, count, landmarks: hubs.slice(0, 1), at: [0, 0], hull: [], r: 0 };
    const children = items.map(item => this.leaf(item));
    const loose = !street && children.every(item => !('ward' in item));
    return this.pack({ ward, groups: [], lots: [] }, children, street ? HOUSES : loose ? CRATES : ROOMS, depth);
  }

  /** Reserve districts for import communities before packing uncovered folders and files.
   * Never mix the two in a bundle, even when the graph itself exceeds the street budget. */
  private districts(items: Item[], limit: number): Item[] {
    if (items.length <= limit) return items;
    const communities = items.filter(isCommunity);
    const other = items.filter(item => !isCommunity(item));
    const slots = Math.min(communities.length, limit - (other.length ? 1 : 0));
    return [...this.split(communities, slots, 0), ...this.split(other, limit - slots, 0)];
  }

  /** Keep the largest siblings separate. Group the rest by path, or by assigned
   * letter for overflow communities, without consulting the replay clock. */
  private split(items: Item[], limit: number, depth: number): Item[] {
    if (items.length <= limit) return items;
    const inner = depth === 0 ? HOUSES : limit === CRATES ? CRATES : ROOMS;
    const bundles = Math.min(limit, Math.ceil((items.length - limit) / (inner - 1)));
    const ranked = items.map((item, i) => ({ item, i })).sort((a, b) => sizeOf(b.item) - sizeOf(a.item) || a.i - b.i);
    const kept = new Set(ranked.slice(0, limit - bundles).map(e => e.item));
    const rest = ranked.slice(limit - bundles).map(e => e.item);
    // peers() already breaks size ties by ward ID, just like clusterCaptions.
    const letters = depth === 0 && rest.every(isCommunity)
      ? rest.map(group => group.ward.clusterCaption!.slice('Cluster '.length)) : undefined;
    if (!letters) rest.sort((a, b) => pathOf(a) < pathOf(b) ? -1 : pathOf(a) > pathOf(b) ? 1 : 0);
    const result: Item[] = items.filter(item => kept.has(item));
    for (let i = 0; i < bundles; i++) {
      const start = Math.floor(i * rest.length / bundles);
      const end = Math.floor((i + 1) * rest.length / bundles);
      const bundle = this.cluster(rest.slice(start, end), depth === 0, depth + 1);
      if (letters) bundle.ward.clusterRange = `Clusters ${letters[start]}–${letters[end - 1]}`;
      result.push(bundle);
    }
    return result;
  }

  private pack(node: TreeGroup, items: Item[], limit: number, depth: number): TreeGroup {
    const lots = node.lots.filter(l => l.path === node.ward.file);
    const groups: TreeGroup[] = [];
    const packed = depth === 0 ? this.districts(items, limit) : this.split(items, limit, depth);
    for (const item of packed) {
      if ('ward' in item) groups.push(item);
      else lots.push(item);
    }
    this.tiles.set(node.ward.id, { wards: groups.map(c => c.ward), lots, streets: [] });
    return { ward: node.ward, groups, lots };
  }

  visit(node: TreeGroup, depth = 0): TreeGroup {
    const groups = node.groups.map(child => this.visit(child, depth + 1));
    const caption = this.captions.get(node);
    const ward = caption ? { ...node.ward, clusterCaption: caption } : node.ward;
    const current: TreeGroup = { ward, groups, lots: node.lots };
    const limit = depth === 0 ? DISTRICTS : depth === 1 ? HOUSES : ROOMS;
    const items = depth > 1 ? peers(current).map(item => this.leaf(item)) : peers(current);
    const loose = depth > 1 && items.every(item => !('ward' in item));
    return this.pack(current, items, loose ? CRATES : limit, depth);
  }
}

export function clusterTree(tree: LayoutTree, repo = '') {
  const root = treeGroups(tree);
  const clusters = new Clusters(tree, root, clusterCaptions(root, repo));
  const grouped = clusters.visit(root);
  return { root: grouped, tree: { ...tree, tiles: clusters.tiles } };
}
