/** On-demand, non-modal reference. The Display popover stays usable alongside it. */
import * as React from 'react';
import * as TabsPrimitive from '@radix-ui/react-tabs';
import { X } from 'lucide-react';
import { isReferenceShortcut } from '../reference-data';
import { Tabs, TabsList, TabsTrigger } from '../ui/tabs';
import { useHud, type HudStore } from './hud-store';
import { ReferenceLegend, ReferenceShortcuts } from './ReferenceLegend';
import '../reference.css';

const TYPING = 'input, textarea, select, [contenteditable]:not([contenteditable="false"]), [role="textbox"]';
const REFERENCE_SURFACES = '#map-reference, #reference-btn, #skin-btn, #skin-pop';

function useReferenceKeys(hud: HudStore) {
  React.useEffect(() => {
    const onKey = (ev: KeyboardEvent) => {
      // Native modal dialogs own their dismissal and input.
      if (document.querySelector('dialog:modal')) return;
      const typing = ev.target instanceof Element && Boolean(ev.target.closest(TYPING));
      if (isReferenceShortcut(ev, typing)) {
        ev.preventDefault(); ev.stopImmediatePropagation();
        hud.toggleReference();
      } else if (hud.referenceOpen && ev.key === 'Escape') {
        ev.preventDefault(); ev.stopImmediatePropagation();
        hud.actions.closeMenus(); hud.closeReference();
      }
    };
    const onOutside = (ev: PointerEvent) => {
      if (hud.referenceOpen && ev.target instanceof Element && !ev.target.closest(REFERENCE_SURFACES)) hud.closeReference();
    };
    document.addEventListener('keydown', onKey, true);
    document.addEventListener('pointerdown', onOutside, true);
    return () => {
      document.removeEventListener('keydown', onKey, true);
      document.removeEventListener('pointerdown', onOutside, true);
    };
  }, [hud]);
}

function cycleTab(ev: React.KeyboardEvent<HTMLElement>) {
  if (ev.key !== 'Tab') return;
  // Radix retains inactive tabpanels with tabindex=0; only visible, active targets belong in the cycle.
  const items = Array.from(ev.currentTarget.querySelectorAll<HTMLElement>(
    'button:not([tabindex="-1"]):not(:disabled), [role="tabpanel"][data-state="active"][tabindex="0"]',
  )).filter(el => !el.closest('[hidden]') && el.getClientRects().length > 0);
  const first = items[0], last = items[items.length - 1];
  const edge = ev.shiftKey ? first : last;
  if (document.activeElement !== edge) return;
  ev.preventDefault();
  (ev.shiftKey ? last : first)?.focus();
}

function ReferenceContents() {
  const hud = useHud();
  const ref = React.useRef<HTMLElement>(null);
  React.useLayoutEffect(() => {
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const previousId = previous?.id;
    ref.current?.querySelector<HTMLElement>('[role="tab"]')?.focus();
    return () => {
      const target = previous?.isConnected ? previous : document.getElementById(previousId || 'scene');
      (target && target !== document.body ? target : document.getElementById('scene'))?.focus({ preventScroll: true });
    };
  }, [hud]);
  const skin = hud.skins.loaded.get(hud.skins.activeId);
  return <section ref={ref} id="map-reference" role="dialog" aria-modal="false" aria-labelledby="reference-title" data-skin={hud.skins.activeId}
    onKeyDown={ev => {
      cycleTab(ev);
      // S reaches the existing theme handler. Other map shortcuts must not fire from reference controls.
      if (ev.key.toLowerCase() !== 's') ev.stopPropagation();
    }}>
    <header className="reference-header">
      <div><h2 id="reference-title">Map reference</h2><p>{skin?.name || 'Custom theme'} <span>· press ? to close</span></p></div>
      <button id="reference-close" type="button" aria-label="Close map reference" onClick={hud.closeReference}><X size={18} aria-hidden="true" /></button>
    </header>
    <Tabs defaultValue="legend">
      <TabsList aria-label="Map reference views">
        <TabsTrigger value="legend">Map legend</TabsTrigger>
        <TabsTrigger value="shortcuts">Keyboard shortcuts</TabsTrigger>
      </TabsList>
      <TabsPrimitive.Content value="legend" className="reference-scroll"><ReferenceLegend /></TabsPrimitive.Content>
      <TabsPrimitive.Content value="shortcuts" className="reference-scroll"><ReferenceShortcuts /></TabsPrimitive.Content>
    </Tabs>
  </section>;
}

export function ReferencePanel() {
  const hud = useHud();
  useReferenceKeys(hud);
  return hud.referenceOpen ? <ReferenceContents /> : null;
}

export function ReferenceButton() {
  const hud = useHud();
  return <button id="reference-btn" type="button" aria-label="Map legend and keyboard shortcuts" aria-haspopup="dialog"
    aria-expanded={hud.referenceOpen} aria-controls={hud.referenceOpen ? 'map-reference' : undefined}
    data-topbar-focus="reference" data-tip="Map legend and keyboard shortcuts" data-tip-kbd="?"
    onClick={hud.toggleReference}>?</button>;
}
