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
   * A bundle is a run of leftover siblings in path order, so it reads as that run: `first … last`. Community names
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

  /**
   * Too many siblings for one level. The largest keep their own block, so a community from the import hierarchy is
   * never cut or merged into another, and only the smallest are bundled, in path order so a bundle holds neighbouring
   * folders. Nothing here reads file history: a bundle stands from its first file and keeps its head plot in replay.
   */
  private split(items: Item[], limit: number, depth: number): Item[] {
    const inner = limit === DISTRICTS ? HOUSES : limit === CRATES ? CRATES : ROOMS;
    // Enough bundles that each fits one level below without splitting again.
    const bundles = Math.min(limit, Math.ceil((items.length - limit) / (inner - 1)));
    const ranked = items.map((item, i) => ({ item, i })).sort((a, b) => sizeOf(b.item) - sizeOf(a.item) || a.i - b.i);
    const kept = new Set(ranked.slice(0, limit - bundles).map(e => e.item));
    const rest = items.filter(item => !kept.has(item)).sort((a, b) => pathOf(a) < pathOf(b) ? -1 : pathOf(a) > pathOf(b) ? 1 : 0);
    const result: Item[] = items.filter(item => kept.has(item));
    for (let i = 0; i < bundles; i++) {
      const part = rest.slice(Math.floor(i * rest.length / bundles), Math.floor((i + 1) * rest.length / bundles));
      result.push(part.length === 1 ? part[0] : this.cluster(part, limit === DISTRICTS, depth + 1));
    }
    return result;
  }

  private pack(node: TreeGroup, items: Item[], limit: number, depth: number): TreeGroup {
    const lots = node.lots.filter(l => l.path === node.ward.file);
    const groups: TreeGroup[] = [];
    for (const item of items.length > limit ? this.split(items, limit, depth) : items) {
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
