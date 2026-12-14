/** Single React HUD tree mounted into static shell slots while keeping the Canvas engine outside React. */
import * as React from 'react';
import { createPortal, flushSync } from 'react-dom';
import { createRoot } from 'react-dom/client';
import { HudContext, type HudStore } from './hud-store';
import { MapOverlays } from './MapOverlays';
import { TimelineBar } from './TimelineBar';
import { ReferencePanel } from './ReferencePanel';
import { Topbar } from './Topbar';

interface HudMountTargets {
  rootEl: HTMLElement;
  barHost: HTMLElement;
  mapEl: HTMLElement;
  workspaceEl: HTMLElement;
}

function WorldHud({ store, targets }: { store: HudStore; targets: HudMountTargets }) {
  return (
    <HudContext.Provider value={store}>
      {createPortal(<Topbar />, targets.barHost)}
      {createPortal(
        <>
          <MapOverlays />
          <TimelineBar />
        </>,
        targets.mapEl,
      )}
      {createPortal(<ReferencePanel />, document.body)}
    </HudContext.Provider>
  );
}

export function mountWorldHud(store: HudStore, targets: HudMountTargets) {
  const root = createRoot(targets.rootEl);
  flushSync(() => {
    root.render(<WorldHud store={store} targets={targets} />);
  });
  return () => root.unmount();
}
