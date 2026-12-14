/** Reactive bridge between the pure-TS canvas/snapshot engine and the React HUD. */
import * as React from 'react';
import { flushSync } from 'react-dom';
import type { HostLink, WorldTransport } from '../types';
import type { AppState } from '../world-types';
import type { HudActions } from './hud-actions';
import type { SkinsHudState } from './hud-types';

function captureTopbarFocus() {
  if (typeof document === 'undefined') return null;
  const active = document.activeElement as HTMLElement | null;
  const key = active?.dataset?.topbarFocus;
  if (!key) return null;
  const fallbackId = active.closest('#scope-pop') ? 'scope-btn' : null;
  return { key, fallbackId };
}

function restoreTopbarFocus(saved: { key: string; fallbackId: string | null } | null) {
  if (!saved || typeof document === 'undefined') return;
  const active = document.activeElement as HTMLElement | null;
  if (active?.dataset?.topbarFocus === saved.key) return;
  const match =
    Array.from(document.querySelectorAll<HTMLElement>('[data-topbar-focus]')).find(
      (el) => el.dataset.topbarFocus === saved.key,
    ) || (saved.fallbackId ? document.getElementById(saved.fallbackId) : null);
  if (match?.getClientRects().length) match.focus({ preventScroll: true });
}

export interface LocalPlayer {
  ScopeAddRepoView: typeof import('./ScopeAddRepoView').ScopeAddRepoView;
  ScopeEditView: typeof import('./ScopeEditView').ScopeEditView;
  saveRecording: typeof import('../desktop-host').saveRecording;
}

export class HudStore {
  private version = 0;
  private listeners = new Set<() => void>();

  offline = false;
  /** A map saved by an earlier launch is on screen while live data loads. */
  savedMap = false;
  hostLink: HostLink | undefined = undefined;
  toastError: string | null = null;
  private errorTimer?: ReturnType<typeof setTimeout>;
  referenceOpen = false;
  toggleReference = () => {
    this.referenceOpen = !this.referenceOpen;
    if (this.referenceOpen) { this.state.activePop = null; }
    // The reference owns focus on entry and exit, so skip topbar focus restoration.
    this.emit();
  };
  closeReference = () => { this.referenceOpen = false; this.emit(); };
  skins: SkinsHudState = { catalog: [], loaded: new Map(), activeId: 'world' };
  actions!: HudActions;

  constructor(
    readonly state: AppState,
    readonly transport: WorldTransport,
    readonly local?: LocalPlayer,
  ) {}

  showError = (message: string) => {
    const text = message.trim();
    if (!text) return;
    clearTimeout(this.errorTimer);
    this.toastError = text;
    this.transport.reportError?.(text);
    this.notifySync();
    this.errorTimer = setTimeout(() => { this.clearError(); }, 6000);
  };

  clearError = () => {
    clearTimeout(this.errorTimer);
    if (this.toastError === null) return;
    this.toastError = null;
    this.notifySync();
  };

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  getSnapshot = () => this.version;

  private emit = () => {
    this.version += 1;
    for (const listener of this.listeners) listener();
  };

  notify = () => {
    const saved = captureTopbarFocus();
    if (saved) {
      flushSync(this.emit);
      restoreTopbarFocus(saved);
    } else {
      this.emit();
    }
  };

  notifySync = () => {
    const saved = captureTopbarFocus();
    flushSync(this.emit);
    restoreTopbarFocus(saved);
  };

  notifyLive = () => {
    this.notify();
  };

  dispose = () => {
    clearTimeout(this.errorTimer);
    this.listeners.clear();
  };
}

export const HudContext = React.createContext<HudStore | null>(null);

export function useHud() {
  const store = React.useContext(HudContext);
  if (!store) throw new Error('useHud must be used inside HudContext.Provider');
  React.useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
  return store;
}
