/** Map display rows (lighting, zen mode, label density, hover tooltips, and PNG capture) inside the topbar Display popover. */
import { LAYOUT_OPTIONS, dependenciesUnavailable, layoutProgress, parseVillageLayout } from '../village-layouts/controls';
import { LIGHTING_OPTIONS } from '../lighting/mood';
import { Button } from '../ui/button';
import { resolvedLabelMode } from '../filter-actions';
import type { LabelMode } from '../ui-types';
import { Segmented } from '../ui/segmented';
import { Separator } from '../ui/separator';
import { Switch } from '../ui/switch';
import { useHud } from './hud-store';

const LABEL_OPTIONS: readonly { value: LabelMode; label: string }[] = [
  { value: 'off', label: 'Off' },
  { value: 'minimal', label: 'Sparse' },
  { value: 'all', label: 'All' },
];

export function DisplayControls() {
  const { state, actions } = useHud();
  const reason = dependenciesUnavailable(state);
  const progress = layoutProgress(state);
  const shortcut = /Mac|iPhone|iPad/.test(navigator.platform) ? '⇧⌘S' : 'Ctrl+Shift+S';
  return (
    <>
      <Separator className="my-1.5" />
      <div className="flex items-center justify-between gap-2 px-2 py-1 text-[12.5px] text-[var(--ink)]">
        <span>Layout</span>
        <Segmented id="display-layout" ariaLabel="Map layout" value={parseVillageLayout(state.villageLayout ?? 'folders')}
          onChange={actions.setVillageLayout} options={LAYOUT_OPTIONS.map(option => ({ ...option,
            disabled: option.value === 'dependencies' && !!reason,
            title: option.value === 'dependencies' ? reason : undefined,
          }))} />
      </div>
      {progress && <div role="status" className="px-2 pb-1 text-[11.5px] text-[var(--muted)]">{progress}</div>}
      <div className="flex items-center justify-between gap-2 px-2 py-1 text-[12.5px] text-[var(--ink)]">
        <span>Lighting</span>
        <Segmented id="display-lighting" ariaLabel="Map lighting" value={state.lightingMode ?? 'day'}
          onChange={actions.setLightingMode} options={LIGHTING_OPTIONS} />
      </div>
      <div className="flex items-center justify-between gap-2 px-2 py-1 text-[12.5px] text-[var(--ink)]">
        <span>Zen mode <span className="text-[var(--muted)]">Z</span></span>
        <Switch id="display-zen" checked={state.zenMode} onCheckedChange={() => actions.toggleZen()} aria-label="Zen mode" />
      </div>
      <div className="flex items-center justify-between gap-2 px-2 py-1 text-[12.5px] text-[var(--ink)]">
        <span>Labels</span>
        <Segmented
          id="display-labels"
          ariaLabel="Map labels"
          value={resolvedLabelMode(state)}
          onChange={(mode) => actions.setLabelMode(mode)}
          options={LABEL_OPTIONS}
        />
      </div>
      <div className="flex items-center justify-between gap-2.5 px-2 py-1 text-[12.5px] text-[var(--ink)]">
        <span>Tooltips</span>
        <Switch
          id="display-tooltips"
          checked={state.showTooltips !== false}
          onCheckedChange={(checked) => actions.setTooltips(checked)}
          aria-label="Tooltips"
        />
      </div>
      {state.capabilities.recording && <>
        <Separator className="my-1.5" />
        <Button id="snapshot-btn" variant="ghost" className="w-full justify-between px-2 text-[12.5px]"
          disabled={state.loading || !state.world || state.tlRecording || state.snapshotBusy}
          onClick={() => actions.captureSnapshot()} aria-keyshortcuts="Meta+Shift+S Control+Shift+S">
          <span>{state.snapshotBusy ? 'Saving PNG…' : 'Save PNG snapshot'}</span><span className="text-[var(--muted)]">{shortcut}</span>
        </Button>
        <div className="flex items-center justify-between gap-2.5 px-2 py-1 text-[12.5px] text-[var(--ink)]">
          <span>Repo/date stamp</span>
          <Switch id="snapshot-stamp" checked={!!state.snapshotStamp} onCheckedChange={actions.setSnapshotStamp} aria-label="PNG repo/date stamp" />
        </div>
      </>}
    </>
  );
}
