/** Topbar display popover: theme selector and map display controls. */
import { Check, ChevronDown } from 'lucide-react';
import { builtinSkins } from '../skin-catalog';
import type { ResolvedSkin } from '../skin-types';
import type { SkinCatalogItem } from '../types';
import { Button } from '../ui/button';
import { cn } from '../ui/cn';
import { Popover, PopoverContent, PopoverTrigger } from '../ui/popover';
import { DisplayControls } from './DisplayControls';
import { useHud } from './hud-store';

const BASE_WORLD_TOKENS = builtinSkins[0].tokens;

function skinTokens(item: SkinCatalogItem, loaded: ResolvedSkin | undefined) {
  return loaded?.tokens || builtinSkins.find((s) => s.id === item.id)?.tokens || BASE_WORLD_TOKENS;
}

function skinPreview(item: SkinCatalogItem, loaded: ResolvedSkin | undefined) {
  const tok = skinTokens(item, loaded);
  return {
    title: loaded?.name || item.name || item.id,
    bg: tok.minimap?.bg || BASE_WORLD_TOKENS.minimap.bg,
    acc1: tok.roofs?.[0] || BASE_WORLD_TOKENS.roofs[0],
    acc2: tok.roofs?.[1] || BASE_WORLD_TOKENS.roofs[1],
  };
}

function SkinCardItem({
  item,
  loaded,
  current,
  onSelect,
}: {
  item: SkinCatalogItem;
  loaded: ResolvedSkin | undefined;
  current: boolean;
  onSelect: () => void;
}) {
  const { title, bg, acc1, acc2 } = skinPreview(item, loaded);
  return (
    <button
      type="button"
      role="menuitemradio"
      aria-checked={current}
      aria-current={current ? 'true' : 'false'}
      onClick={onSelect}
      className={cn(
        'flex w-full items-center gap-2 rounded-[var(--r-md)] border px-2 py-1.5 text-left cursor-pointer transition-colors',
        current
          ? 'border-[var(--line-strong)] bg-[var(--surface-lit)] font-semibold text-[var(--ink)]'
          : 'border-transparent bg-transparent text-[var(--ink-2)] hover:bg-[var(--inset)] hover:text-[var(--ink)]',
      )}
    >
      <span
        className="relative h-4 w-6 shrink-0 overflow-hidden rounded-[4px] border border-[var(--line-strong)]"
        style={{ background: bg }}
      >
        <span className="absolute inset-y-0 left-0 w-1/3" style={{ background: acc2 }} />
        <span className="absolute -right-1 -bottom-1 h-3.5 w-3.5 rotate-45 opacity-95" style={{ background: acc1 }} />
      </span>
      <span className="flex-1 min-w-0 truncate text-[12.5px] leading-tight">{title}</span>
      {current && <Check className="h-3.5 w-3.5 shrink-0 text-[var(--accent)]" aria-hidden="true" />}
    </button>
  );
}

export function SkinMenu() {
  const { state, skins, actions } = useHud();
  const open = state.activePop === 'skin';
  const activeSkin = skins.loaded.get(skins.activeId);
  const gemBg = activeSkin?.tokens.minimap?.bg || BASE_WORLD_TOKENS.minimap.bg;
  const gemAcc = activeSkin?.tokens.roofs?.[1] || BASE_WORLD_TOKENS.roofs[1];

  return (
    <Popover open={open} onOpenChange={(next) => actions.toggleMenu(next ? 'skin' : null)}>
      <PopoverTrigger asChild>
        <Button
          id="skin-btn"
          variant="ghost"
          aria-haspopup="menu"
          aria-expanded={open}
          className={cn(
            'h-[30px] rounded-[var(--r-md)] border border-transparent px-2 text-[var(--ink-2)] hover:bg-[var(--inset)] hover:text-[var(--ink)]',
            open && 'border-[var(--line-strong)] bg-[var(--inset)] text-[var(--ink)]',
          )}
        >
          <span
            id="skin-gem"
            className="h-[11px] w-[11px] shrink-0 rounded-[3.5px] border border-[var(--line-strong)]"
            style={{ background: `linear-gradient(135deg, ${gemBg} 52%, ${gemAcc} 52%)` }}
          />
          <span id="skin-label">Display</span>
          <ChevronDown
            className={cn('h-3.5 w-3.5 shrink-0 opacity-75 transition-transform duration-150', open && 'rotate-180')}
            aria-hidden="true"
          />
        </Button>
      </PopoverTrigger>
      <PopoverContent
        id="skin-pop"
        portal={false}
        forceMount
        hidden={!open}
        onOpenAutoFocus={(ev) => ev.preventDefault()}
        onCloseAutoFocus={(ev) => ev.preventDefault()}
        onClick={(ev) => ev.stopPropagation()}
        align="end"
        className={cn('w-[284px] p-1.5', !open && 'hidden')}
        role="menu"
        aria-label="Display"
      >
        <div id="skin-list" className="hud-scroll flex flex-col gap-0.5 overflow-auto">
          {skins.catalog.map((item) => (
            <SkinCardItem
              key={item.id}
              item={item}
              loaded={skins.loaded.get(item.id)}
              current={item.id === skins.activeId}
              onSelect={() => {
                actions.closeMenus();
                actions.selectSkin(item.id);
              }}
            />
          ))}
        </div>
        <DisplayControls />
      </PopoverContent>
    </Popover>
  );
}
