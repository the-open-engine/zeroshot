import type { Expedition } from '../../factory-types';
import { esc } from '../../format';
import { runStory, storyLine } from '../../hud/run-live/run-story';
import { workTitle } from '../../run-details';
import { unitEvidence, type RunUnit } from './units';

/** Only a lone run is named on the sign. Several runs each stand in the courtyard, so the sign
 * counts them instead of listing arbitrary issue numbers. Durations stay in the hover card. */
export function workCaption(runs: Expedition[], units: RunUnit[], live: boolean) {
  if (runs.length !== 1) return '';
  const unit = units.find(u => u.run === runs[0]);
  const story = unit && runStory(unit.run, null, { live, evidence: unitEvidence(unit) });
  const detail = story ? storyLine(story) : '';
  return '<span class="job">' + esc(workTitle(runs[0])) + '</span>' + (detail ? '<span class="stage">' + esc(detail) + '</span>' : '');
}
