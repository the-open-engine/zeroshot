/** Session-only Zen state preserves the mounted HUD, inspector selection and timeline. */
import type { AppState } from './world-types';

export function createZenMode(state: AppState, changed: () => void, doc = document) {
  let previous: HTMLElement | null = null;
  function toggle() {
    state.zenMode = !state.zenMode;
    if (state.zenMode) previous = doc.activeElement as HTMLElement | null;
    doc.body.classList.toggle('zen-mode', state.zenMode);
    changed();
    if (state.zenMode) doc.getElementById('scene')?.focus({ preventScroll: true });
    else if (previous?.isConnected && previous.getClientRects().length) previous.focus({ preventScroll: true });
  }
  return { toggle, dispose() { doc.body.classList.remove('zen-mode'); state.zenMode = false; } };
}
