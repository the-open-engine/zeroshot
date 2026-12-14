import type { WorldApp } from './app-types';
import { skinCommands, createCommandRegistry, registerCoreCommands } from './palette-commands';
import { createSearchIndex, searchPalette, type SearchEntry, type SearchGroup, type SearchIndex } from './palette-search';
import { paletteTargets } from './palette-targets';
import './command-palette.css';

function el<K extends keyof HTMLElementTagNameMap>(tag: K, cls?: string | null, text?: string) {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text != null) node.textContent = text;
  return node;
}

function paletteDom() {
  const dialog = el('dialog'); dialog.id = 'command-palette'; dialog.ariaLabel = 'Global search and commands';
  const header = el('div', 'palette-head');
  const input = el('input'); input.id = 'palette-query'; input.type = 'text'; input.autocomplete = 'off';
  input.setAttribute('role', 'combobox'); input.setAttribute('aria-autocomplete', 'list');
  input.setAttribute('aria-expanded', 'true'); input.setAttribute('aria-controls', 'palette-results');
  const close = el('button', 'palette-close', 'Esc'); close.type = 'button'; close.ariaLabel = 'Close command palette';
  const list = el('div'); list.id = 'palette-results'; list.setAttribute('role', 'listbox'); list.ariaLabel = 'Search results';
  const foot = el('div', 'palette-foot');
  const status = el('div', 'palette-status'); status.setAttribute('role', 'status'); status.setAttribute('aria-live', 'polite');
  const help = el('div', 'palette-help', '↑↓ · ↵');
  foot.append(status, help);
  header.append(input, close); dialog.append(header, list, foot); document.body.append(dialog);
  return { dialog, input, list, close, status };
}
type PaletteDom = ReturnType<typeof paletteDom>;

function renderGroups(dom: PaletteDom, groups: SearchGroup[], activate: (id: string) => void) {
  const nodes: HTMLElement[] = [];
  let index = 0;
  for (const group of groups) {
    const section = el('div', 'palette-section'); section.setAttribute('role', 'group'); section.ariaLabel = group.title;
    const heading = el('div', 'palette-heading', group.title); heading.setAttribute('aria-hidden', 'true'); section.append(heading);
    for (const entry of group.entries) {
      const row = el('div', 'palette-option'); row.id = `palette-option-${index++}`;
      if (entry.disabled) { row.setAttribute('aria-disabled', 'true'); row.dataset.tip = entry.disabled; }
      row.setAttribute('role', 'option'); row.dataset.entryId = entry.id;
      row.append(el('span', 'palette-label', entry.label), el('span', 'palette-detail', entry.detail));
      row.addEventListener('mousedown', ev => ev.preventDefault());
      row.onclick = () => activate(entry.id); section.append(row);
    }
    if (group.total > group.entries.length) section.append(el('div', 'palette-more', `${group.total - group.entries.length} more · keep typing to narrow`));
    nodes.push(section);
  }
  dom.list.replaceChildren(...nodes);
  dom.status.textContent = groups.length ? `${groups.reduce((n, g) => n + g.total, 0)} results` : 'No matches. Try another search.';
}

function restoreAnchor(anchor: HTMLElement | null, fallback: HTMLElement) {
  if (anchor?.isConnected) { anchor.focus({ preventScroll: true }); return; }
  const byId = anchor?.id ? document.getElementById(anchor.id) : null;
  (byId || fallback).focus({ preventScroll: true });
}

function keyboard(event: KeyboardEvent, move: (delta: number) => void, activate: () => void, close: () => void) {
  event.stopPropagation();
  if (event.key === 'ArrowDown' || event.key === 'ArrowUp') { event.preventDefault(); move(event.key === 'ArrowDown' ? 1 : -1); }
  if (event.key === 'Enter') { event.preventDefault(); activate(); }
  if (event.key === 'Escape' || ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k')) { event.preventDefault(); close(); }
}

class PaletteView {
  readonly dom = paletteDom();
  index: SearchIndex = [];
  rows: SearchEntry[] = [];
  recent: string[] = [];
  selected = '';
  anchor: HTMLElement | null = null;
  constructor(readonly app: WorldApp, readonly entries: () => SearchEntry[]) {
    const { dialog, input, close } = this.dom;
    input.oninput = () => { this.selected = ''; this.render(); };
    close.onclick = () => this.close();
    dialog.addEventListener('cancel', ev => { ev.preventDefault(); this.close(); });
    dialog.addEventListener('click', ev => { if (ev.target === dialog) this.close(); ev.stopPropagation(); });
    dialog.addEventListener('keydown', ev => {
      // Let the close button retain native Enter activation and the dialog trap Tab.
      if (ev.target === close && ev.key === 'Enter') { ev.stopPropagation(); return; }
      keyboard(ev, delta => this.move(delta), () => this.activate(this.selected), () => this.close());
    });
  }
  currentEntries() { return this.entries(); }
  refresh() {
    if (!this.dom.dialog.open) return;
    this.index = createSearchIndex(this.currentEntries()); this.render();
  }
  open() {
    if (this.dom.dialog.open) { this.close(); return; }
    this.anchor = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    this.app.viewport.clearHover(true);
    this.app.topbar.closeMenus();
    const prompt = 'Search anywhere or run a command';
    this.dom.dialog.ariaLabel = 'Global search and commands';
    this.dom.input.placeholder = prompt + '…';
    this.dom.input.ariaLabel = prompt;
    this.dom.input.value = ''; this.selected = '';
    this.dom.dialog.showModal(); this.refresh(); this.dom.input.focus();
  }
  close() {
    this.dom.dialog.close(); restoreAnchor(this.anchor, this.app.dom.canvas);
  }
  dispose() {
    if (this.dom.dialog.open) this.dom.dialog.close();
    this.dom.dialog.remove();
  }
  render() {
    const groups = searchPalette(this.index, this.dom.input.value, this.recent);
    this.rows = groups.flatMap(g => g.entries);
    if (!this.rows.some(row => row.id === this.selected)) this.selected = this.rows[0]?.id || '';
    renderGroups(this.dom, groups, id => this.activate(id)); this.syncSelection();
  }
  syncSelection() {
    const options = this.dom.list.querySelectorAll<HTMLElement>('[role=option]');
    this.dom.input.removeAttribute('aria-activedescendant');
    for (const option of options) {
      const selected = option.dataset.entryId === this.selected;
      option.setAttribute('aria-selected', String(selected));
      if (selected) { this.dom.input.setAttribute('aria-activedescendant', option.id); option.scrollIntoView({ block: 'nearest' }); }
    }
  }
  move(delta: number) {
    if (!this.rows.length) return;
    const index = this.rows.findIndex(row => row.id === this.selected);
    this.selected = this.rows[(index + delta + this.rows.length) % this.rows.length].id;
    this.syncSelection();
  }
  activate(id: string) {
    // Resolve again against current capabilities and snapshot identities before executing.
    const entry = this.currentEntries().find(row => row.id === id);
    if (!entry || entry.disabled) { this.refresh(); return; }
    if (entry.section !== 'Commands') this.recent = [id, ...this.recent.filter(key => key !== id)].slice(0, 8);
    this.close(); entry.run();
  }
}

export function createCommandPalette(app: WorldApp) {
  const registry = createCommandRegistry();
  registerCoreCommands(app, registry, app.topbar.filters);
  const view = new PaletteView(app, () => [...paletteTargets(app), ...registry.entries(), ...skinCommands(app.skins)]);
  return { open: () => view.open(), refresh: () => view.refresh(), register: registry.register, dispose: () => view.dispose() };
}
