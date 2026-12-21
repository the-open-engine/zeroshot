/** Reconcile changed groupings through the same lazy lookup used by the inspector. */
import type { AppState, Selection, World } from '../world-types';
import type { VillageTarget, VillageTile, Ward } from '../village-model';

type Lookup = (target: VillageTarget, path: string) => { ward: Ward; tile?: VillageTile } | null | undefined;

export function reconcileLayoutSelection(state: AppState, previous: World | null, lookup: Lookup, pending?: string): string | undefined {
  const sel = state.inspect;
  if (!sel || (sel.kind !== 'folder' && sel.kind !== 'ward')) return;
  const town = state.world?.compounds.find(c => c.townId === sel.townId);
  const old = previous?.compounds.find(c => c.townId === sel.townId);
  if (!town) return;
  const path = sel.kind === 'folder' ? sel.folder.name : sel.wardPath;
  const key = JSON.stringify([sel.townId, path, town.f.layoutDefinition?.grouping]);
  if (pending !== key && town.f.layoutDefinition?.grouping === old?.f.layoutDefinition?.grouping) return;
  const resolved = resolveGroup(town, path, lookup);
  if (resolved === undefined) {
    // Records and quarter geometry belong to the old atlas; retain only the pending path.
    if (sel.kind === 'ward') state.inspect = { kind: 'ward', townId: sel.townId, wardPath: path, wardId: sel.wardId };
    return key;
  }
  state.inspect = resolved;
  state.hovered = null;
}

function resolveGroup(town: World['compounds'][number], path: string, lookup: Lookup): Selection | null | undefined {
  const folder = !town.f.layoutTree && town.districts.find(d => d.name === path);
  if (folder) return { kind: 'folder', townId: town.townId, folder };
  const found = lookup(town.f, path);
  if (found === undefined) return undefined;
  return found ? { kind: 'ward', townId: town.townId, wardPath: path, wardId: found.ward.id, wardObj: found.ward } : null;
}
