/** Passive activity density, cached independently of playback and drag updates. */
import * as React from 'react';
import { townIdOf } from '../repository-bindings.js';
import { activityDensity } from '../activity-model';
import type { TimelineSpan } from '../ui-types';
import { useHud } from './hud-store';

export function TimelineActivity({ span }: { span: TimelineSpan }) {
  const { state } = useHud();
  const scope = JSON.stringify(span.scoped.map(townIdOf).sort());
  const density = React.useMemo(() => activityDensity(state, span.minT, span.maxT),
    [state.factories, state.expeditionTimeline, state.externalAgentTimeline,
      state.focusTownId, state.onlyActive, state.onlyFactories, state.onlyWorked24h, scope, span.minT, span.maxT]);
  return (
    <svg className="tl-density" viewBox="0 0 256 12" preserveAspectRatio="none" aria-hidden="true">
      {Array.from(density, (value, i) => <rect key={i} x={i * 4} y={12 - value * 12} width={3} height={value * 12} />)}
    </svg>
  );
}
