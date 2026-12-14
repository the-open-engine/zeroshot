import type { Site } from './layout/types';

// The west side holds the material stack. Keep up to 4 builders/reviewers on the other faces.
const SPOTS = [[1.05, 0.5], [1.02, -0.56], [-0.30, 1.08], [0.46, 1.02]];
export function siteBuilders(site: Site) {
  const members = site.activeMembers.length ? site.activeMembers : [{ step: site.stepLabel, graphKind: site.isVerifier ? 'verifier' : 'step' }];
  return members.slice(0, SPOTS.length).map((member, i) => ({ member, x: site.x + SPOTS[i][0], y: site.y + SPOTS[i][1] }));
}
