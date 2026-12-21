import * as React from 'react';
import type { ReferenceLandmark, ReferenceSignal } from '../reference-actors';
import { DORMANCY_NOTE, LAYOUT_NOTES, LEGEND_DISTRICTS, legendHarnesses, LEGEND_ROADS, shortcutGroups } from '../reference-data';
import { paintReferenceSample, type ReferenceSample } from '../reference-preview';
import { useHud } from './hud-store';

function MapSample({ sample }: { sample: ReferenceSample }) {
  const { state, skins } = useHud();
  const ref = React.useRef<HTMLCanvasElement>(null);
  const skin = skins.loaded.get(skins.activeId);
  // Only repaint when sample or theme changes, never on status/animation updates.
  const signature = JSON.stringify(sample);
  React.useLayoutEffect(() => {
    if (ref.current && skin) paintReferenceSample(ref.current, skin, state, JSON.parse(signature));
  }, [skin, signature, state]);
  return <canvas ref={ref} className="reference-sample" aria-hidden="true" />;
}

const LANDMARKS = [
  { sample: 'expedition', label: 'Zeroshot runs', detail: 'Standalone multi-stage runs with worker and verifier stage pips' },
  { sample: 'station', label: 'Workflow stations', detail: 'Scheduled or recurring repository operations' },
  { sample: 'meta', label: 'Control towers', detail: 'Higher-level factories overseeing linked settlements' },
  { sample: 'courier', label: 'Couriers', detail: 'Changes moving through the PR pipeline' },
  { sample: 'backlog', label: 'Issues', detail: 'Open issues waiting for work' },
  { sample: 'pr', label: 'Pull requests', detail: 'Open PRs and their review or check state' },
] satisfies { sample: ReferenceLandmark; label: string; detail: string }[];

const SIGNALS = [
  { sample: 'reading', label: 'Reading', detail: 'Cyan scan cone aimed at the file or folder being inspected' },
  { sample: 'testing', label: 'Testing', detail: 'Expanding green ring while running checks or builds' },
  { sample: 'needsInput', label: 'Awaiting input', detail: 'Vertical beacon when an agent pauses for your reply' },
  { sample: 'contextHigh', label: 'High context', detail: 'Amber pack when context usage crosses 85%' },
  { sample: 'drone', label: 'Subagent helper', detail: 'Tethered diamond drone launched by a parent agent' },
] satisfies { sample: ReferenceSignal; label: string; detail: string }[];

export function ReferenceLegend() {
  return <div className="reference-content">
    <section>
      <h3>Settlement scale</h3>
      <p>More lines of code (LOC) grow taller, broader settlements. Size is not agent count or project quality.</p>
      <div className="reference-scale">
        {[400, 18000, 150000].map(loc => <div key={loc}><MapSample sample={{ settlementLoc: loc }} /><span>{loc.toLocaleString('en')} LOC</span></div>)}
      </div>
    </section>
    <section>
      <h3>Layout</h3>
      {LAYOUT_NOTES.map(row => <div key={row.label}><h4>{row.label}</h4><p>{row.detail}</p></div>)}
      <p>Choose Layout in Display or the command palette. The map remembers your choice.</p>
    </section>
    <section>
      <h3>Architecture archetypes</h3>
      <p>Folder names and technology stacks choose the architecture. Zoom in to see nested modules and files.</p>
      <div className="reference-grid">
        {LEGEND_DISTRICTS.map(row => <div className="reference-row" key={row.name}>
          <MapSample sample={{ name: row.name }} /><div><h4>{row.label}</h4><p>{row.detail}</p></div>
        </div>)}
      </div>
    </section>
    <section>
      <h3>Dormancy and ruins</h3>
      <div className="reference-row"><MapSample sample={{ name: 'src', ruin: 0.85 }} /><p>{DORMANCY_NOTE}</p></div>
    </section>
    <section>
      <h3>Roads and submodules</h3>
      <div className="reference-grid">
        {LEGEND_ROADS.map(row => <div className="reference-row" key={row.grade}>
          <MapSample sample={{ grade: row.grade }} /><div><h4>{row.label}</h4><p>{row.detail}</p></div>
        </div>)}
      </div>
      <p>Road grades show reference strength. A submodule is a separate repository linked into its parent.</p>
    </section>
    <section>
      <h3>Work and pipeline</h3>
      <div className="reference-grid">
        <div className="reference-row"><MapSample sample={{ landmark: 'construction' }} /><div><h4>Construction sites</h4><p>Active work in branches and linked checkouts</p></div></div>
        {LANDMARKS.map(({ sample, label, detail }) => <div className="reference-row" key={label}>
          <MapSample sample={{ landmark: sample }} /><div><h4>{label}</h4><p>{detail}</p></div>
        </div>)}
      </div>
      <p>Pipeline landmarks appear when their data is available.</p>
    </section>
    <section>
      <h3>Agent signals and helpers</h3>
      <p>Recorded activity shows where each agent worked at the selected time.</p>
      <div className="reference-grid">
        {SIGNALS.map(({ sample, label, detail }) => <div className="reference-row" key={label}>
          <MapSample sample={{ signal: sample }} /><div><h4>{label}</h4><p>{detail}</p></div>
        </div>)}
      </div>
    </section>
    <HarnessLegend />
  </div>;
}

export function ReferenceShortcuts() {
  const { state } = useHud();
  return <div className="reference-content">
    <p>Single-key map actions are ignored while typing. ⌘K / Ctrl+K opens search from text fields, and Esc still dismisses the active view.</p>
    {shortcutGroups(state.capabilities).map(group => <section key={group.title}>
      <h3>{group.title}</h3>
      <dl className="reference-shortcuts">{group.rows.map(([keys, detail]) => <div key={keys}><dt><kbd>{keys}</kbd></dt><dd>{detail}</dd></div>)}</dl>
    </section>)}
  </div>;
}

function HarnessLegend() {
  return <section>
    <h3>Coding-agent harnesses</h3>
    <p>Workers represent coding agents. Harness colours identify their runtime, while resting workers are idle.</p>
    <div className="reference-harnesses">
      {legendHarnesses().map(row => <div key={row.id}>
        <MapSample sample={{ harness: row.id }} /><span>{row.label}</span>
      </div>)}
      <div><MapSample sample={{ harness: 'other' }} /><span>Other harness</span></div>
    </div>
  </section>;
}
