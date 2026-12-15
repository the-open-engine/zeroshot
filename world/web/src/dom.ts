/** Canvas stage elements plus live lookups into React-mounted HUD landmarks. */
export function collectDom() {
  const byId = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;
  return {
    canvas: byId<HTMLCanvasElement>('scene'),
    mini: byId<HTMLCanvasElement>('minimap'),
    miniBox: byId('minimap-box'),
    labelsEl: byId('labels'),
    tipEl: byId('tip'),
    mapEl: byId('map'),
    workspaceEl: byId('workspace'),
    barHost: byId('hud-bar'),
    hudRoot: byId('hud-root'),
    get tlBar(): HTMLElement | null {
      return document.getElementById('timeline-bar');
    },
    get tlTrack(): HTMLElement | null {
      return document.getElementById('tl-track');
    },
  };
}

export type WorldDom = ReturnType<typeof collectDom>;
