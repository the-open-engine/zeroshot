/** Whether an empty live profile floor is verified idle, and what to do when it is not. */
import type { RunDiscovery } from '../../generated/snapshot';

export interface ActivityNotice { label: string; remedy: string; warn: boolean }
export type DiscoveryInput = { runDiscovery?: RunDiscovery; loading?: boolean; cached?: boolean };

const UPGRADE = 'Put zeroshot 17.8.0 or later on the server’s PATH, or set ZEROSHOT_BIN.';

function failure(reason: RunDiscovery['reason']) {
  if (reason === 'spawn_failed') return 'zeroshot did not start. ' + UPGRADE;
  if (reason === 'timeout') return 'Listing runs timed out. Retrying.';
  if (reason === 'overdue') return 'No run listing has finished recently. Check that zeroshot can list runs on the server.';
  return 'zeroshot could not list runs. Run “zeroshot list” on the server to see why.';
}

/** Only a fresh, compatible listing makes an empty floor idle. Saved snapshots without
 * discovery health, the startup preview and loading never count as checked. */
export function activityNotice(input: DiscoveryInput, unmatched: number): ActivityNotice | null {
  const d = input.runDiscovery;
  if (input.loading || input.cached || d?.state === 'checking') return { label: 'Checking runs', remedy: 'Waiting for the first run listing.', warn: false };
  if (!d) return { label: 'Activity unknown', remedy: 'This snapshot does not report run discovery.', warn: false };
  if (d.state === 'unavailable') return { label: 'Runs unavailable', remedy: failure(d.reason), warn: true };
  if (d.state === 'incompatible') return { label: 'CLI too old', remedy: 'This zeroshot cannot export run graphs, so runs cannot be matched to this floor. ' + UPGRADE, warn: true };
  if (d.state === 'stale') return { label: 'Runs stale', remedy: 'Showing the last good listing. ' + failure(d.reason), warn: true };
  if (unmatched) return {
    label: unmatched === 1 ? '1 unmatched run' : unmatched + ' unmatched runs',
    remedy: 'Live runs here have no readable graph history, so they may belong to this floor.', warn: true,
  };
  return null;
}
