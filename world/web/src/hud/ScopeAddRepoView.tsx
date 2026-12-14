/** Inline add-repository panel inside the scope popover with local suggestions and native Browse. */
import { ArrowLeft, Folder, FolderGit2, FolderOpen, Plus, Settings2 } from 'lucide-react';
import * as React from 'react';
import type { RepoSuggestion } from '../target-types';
import { Button } from '../ui/button';
import { cn } from '../ui/cn';
import { Input } from '../ui/input';
import { useHud } from './hud-store';
import { compactPath } from './scope-meta';

function SuggestionIcon({ kind }: { kind: RepoSuggestion['kind'] }) {
  if (kind === 'factory') return <Settings2 className="h-3.5 w-3.5 shrink-0 text-[var(--muted)]" aria-hidden="true" />;
  if (kind === 'dir') return <Folder className="h-3.5 w-3.5 shrink-0 text-[var(--subtle)]" aria-hidden="true" />;
  return <FolderGit2 className="h-3.5 w-3.5 shrink-0 text-[var(--muted)]" aria-hidden="true" />;
}

function SuggestionRow({
  item,
  busy,
  onPick,
}: {
  item: RepoSuggestion;
  busy: boolean;
  onPick: (item: RepoSuggestion) => void;
}) {
  return (
    <button
      type="button"
      disabled={busy || item.alreadyAdded}
      onClick={() => onPick(item)}
      title={item.path}
      className={cn(
        'flex w-full items-center gap-2 rounded-[var(--r-sm)] border-0 px-2 py-1.5 text-left text-[12px] transition-colors',
        item.alreadyAdded ? 'cursor-default opacity-55' : 'cursor-pointer hover:bg-[var(--inset)]',
      )}
    >
      <SuggestionIcon kind={item.kind} />
      <span className="min-w-0 flex-1">
        <span className="block truncate font-medium text-[var(--ink)]">{item.name}</span>
        <span className="block truncate font-mono text-[10px] text-[var(--subtle)]">
          {compactPath(item.path)}
        </span>
      </span>
      {item.alreadyAdded ? (
        <span className="shrink-0 text-[10.5px] text-[var(--subtle)]">Added</span>
      ) : item.kind === 'dir' ? (
        <span className="shrink-0 text-[10.5px] text-[var(--subtle)]">Open</span>
      ) : (
        <span className="inline-flex shrink-0 items-center gap-0.5 rounded-[5px] border border-[var(--line)] bg-[var(--surface-lit)] px-1.5 py-0.5 text-[10.5px] font-medium text-[var(--ink-2)]">
          <Plus className="h-2.5 w-2.5" aria-hidden="true" />
          Add
        </span>
      )}
    </button>
  );
}

function AddRepoHeader({
  canBrowse,
  busy,
  onBack,
  onBrowse,
}: {
  canBrowse: boolean;
  busy: boolean;
  onBack: () => void;
  onBrowse: () => void;
}) {
  return (
    <div className="flex flex-none items-center gap-1.5 border-b border-[var(--line)] px-2.5 py-2">
      <button
        type="button"
        onClick={onBack}
        aria-label="Back to repositories"
        className="inline-flex h-6 w-6 items-center justify-center rounded-[6px] border-0 bg-transparent text-[var(--muted)] cursor-pointer hover:bg-[var(--inset)] hover:text-[var(--ink)]"
      >
        <ArrowLeft className="h-3.5 w-3.5" aria-hidden="true" />
      </button>
      <span className="flex-1 text-[12.5px] font-semibold text-[var(--ink)]">Add repository</span>
      {canBrowse && (
        <Button
          id="scope-browse-btn"
          variant="default"
          size="sm"
          disabled={busy}
          onClick={onBrowse}
          className="h-6 gap-1 px-2 text-[11px]"
        >
          <FolderOpen className="h-3 w-3" aria-hidden="true" />
          Browse…
        </Button>
      )}
    </div>
  );
}

function AddRepoSuggestions({
  isPathMode,
  loading,
  suggestions,
  busy,
  onPick,
}: {
  isPathMode: boolean;
  loading: boolean;
  suggestions: RepoSuggestion[];
  busy: boolean;
  onPick: (item: RepoSuggestion) => void;
}) {
  return (
    <div id="scope-suggestions" className="hud-scroll min-h-[120px] flex-1 overflow-auto p-1.5">
      <div className="px-2 pt-1 pb-1 text-[10.5px] font-semibold uppercase tracking-[0.04em] text-[var(--subtle)]">
        {isPathMode ? 'Matching folders' : 'Nearby repositories'}
      </div>
      {suggestions.map((item) => (
        <SuggestionRow key={item.path} item={item} busy={busy} onPick={onPick} />
      ))}
      {!loading && suggestions.length === 0 && (
        <div className="px-2.5 py-4 text-center text-[11.5px] text-[var(--muted)]">
          {isPathMode
            ? 'No matching Git repositories found at this path.'
            : 'No unadded sibling repositories found. Enter a full path or click Browse…'}
        </div>
      )}
    </div>
  );
}

function isPathQuery(raw: string): boolean {
  const trimmed = raw.trim();
  return trimmed.startsWith('/') || trimmed.startsWith('~') || trimmed.startsWith('.');
}

function useRepoSuggestions(query: string, targetsVersion: number) {
  const { actions } = useHud();
  const [suggestions, setSuggestions] = React.useState<RepoSuggestion[]>([]);
  const [loading, setLoading] = React.useState(true);

  React.useEffect(() => {
    let cancelled = false;
    setLoading(true);
    const id = setTimeout(() => {
      void actions.suggestTargets(query).then((items) => {
        if (cancelled) return;
        setSuggestions(items);
        setLoading(false);
      });
    }, query ? 110 : 0);
    return () => {
      cancelled = true;
      clearTimeout(id);
    };
  }, [actions, query, targetsVersion]);

  return { suggestions, loading };
}

function AddRepoForm({
  inputRef,
  value,
  busy,
  onChange,
  onSubmit,
  onEscape,
}: {
  inputRef: React.RefObject<HTMLInputElement | null>;
  value: string;
  busy: boolean;
  onChange: (next: string) => void;
  onSubmit: () => void;
  onEscape: () => void;
}) {
  return (
    <form
      className="flex flex-none items-center gap-1.5 border-b border-[var(--line)] p-2.5"
      onSubmit={(ev) => { ev.preventDefault(); onSubmit(); }}
    >
      <Input
        ref={inputRef}
        id="scope-add-input"
        type="text"
        value={value}
        disabled={busy}
        onChange={(ev) => onChange(ev.target.value)}
        onKeyDown={(ev) => { if (ev.key === 'Escape') { ev.stopPropagation(); onEscape(); } }}
        placeholder="Path or nearby repo name…"
        autoComplete="off"
        className="h-[30px] flex-1 text-[12px]"
      />
      <Button
        id="scope-add-submit"
        type="submit"
        variant="primary"
        size="sm"
        disabled={busy || !value.trim()}
        className="h-[30px] px-2.5 text-[11.5px]"
      >
        Add
      </Button>
    </form>
  );
}

function AddRepoStatus({ error, notice }: { error: string | null; notice: string | null }) {
  return (
    <>
      {error && (
        <div role="alert" className="flex-none border-b border-[var(--bad-border)] bg-[var(--bad-soft)] px-3 py-1.5 text-[11.5px] text-[var(--bad)]">
          {error}
        </div>
      )}
      {notice && (
        <div role="status" className="flex-none border-b border-[var(--ok-border)] bg-[var(--ok-soft)] px-3 py-1.5 text-[11.5px] text-[var(--ok)]">
          {notice}
        </div>
      )}
    </>
  );
}

export function ScopeAddRepoView({ onBack }: { onBack: () => void }) {
  const { state, actions } = useHud();
  const [pathInput, setPathInput] = React.useState('');
  const [busy, setBusy] = React.useState(false);
  const [error, setError] = React.useState<string | null>(null);
  const [notice, setNotice] = React.useState<string | null>(null);
  const inputRef = React.useRef<HTMLInputElement>(null);
  const { suggestions, loading } = useRepoSuggestions(pathInput, state.configuredTargets.size);

  React.useEffect(() => { inputRef.current?.focus(); }, []);

  async function submitPath(raw: string) {
    const trimmed = raw.trim();
    if (!trimmed || busy) return;
    setBusy(true); setError(null); setNotice(null);
    const res = await actions.addTargetPath(trimmed);
    setBusy(false);
    if (!res.ok) { setError(res.error || 'Could not add repository'); return; }
    setPathInput('');
    setNotice(`Added ${res.name || 'repository'} — loading on map…`);
  }

  async function handleBrowse() {
    if (busy) return;
    setBusy(true); setError(null); setNotice(null);
    const res = await actions.browseTargetFolder();
    if (res.cancelled) { setBusy(false); return; }
    if (res.error || !res.path) {
      setBusy(false);
      setError(res.error || 'Selected folder is not a Git repository');
      return;
    }
    const added = await actions.addTargetPath(res.path);
    setBusy(false);
    if (!added.ok) { setError(added.error || 'Could not add repository'); return; }
    setNotice(`Added ${added.name || res.name || 'repository'} — loading on map…`);
  }

  function handlePickSuggestion(item: RepoSuggestion) {
    if (item.kind !== 'dir') { void submitPath(item.path); return; }
    setPathInput(item.path.endsWith('/') ? item.path : `${item.path}/`);
    setError(null);
    inputRef.current?.focus();
  }

  return (
    <div id="scope-add-view" className="flex min-h-0 flex-1 flex-col">
      <AddRepoHeader canBrowse={state.canBrowseTargets} busy={busy} onBack={onBack} onBrowse={() => void handleBrowse()} />
      <AddRepoForm
        inputRef={inputRef}
        value={pathInput}
        busy={busy}
        onChange={(next) => { setPathInput(next); setError(null); }}
        onSubmit={() => void submitPath(pathInput)}
        onEscape={onBack}
      />
      <AddRepoStatus error={error} notice={notice} />
      <AddRepoSuggestions
        isPathMode={isPathQuery(pathInput)}
        loading={loading}
        suggestions={suggestions}
        busy={busy}
        onPick={handlePickSuggestion}
      />
    </div>
  );
}
