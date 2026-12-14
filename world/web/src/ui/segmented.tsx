import * as React from 'react';
import { cn } from './cn';

export interface SegmentedOption<T extends string | number | boolean> {
  value: T;
  label: React.ReactNode;
  title?: string;
  disabled?: boolean;
  dataAttr?: Record<string, string>;
}

interface SegmentedProps<T extends string | number | boolean> {
  options: readonly SegmentedOption<T>[];
  value: T | null;
  onChange: (value: T) => void;
  size?: 'sm' | 'md';
  pill?: boolean;
  className?: string;
  id?: string;
  role?: string;
  ariaLabel?: string;
}

export function Segmented<T extends string | number | boolean>({
  options,
  value,
  onChange,
  size = 'sm',
  pill = false,
  className,
  id,
  role = 'group',
  ariaLabel,
}: SegmentedProps<T>) {
  const itemClass =
    size === 'md'
      ? 'h-7 px-3 text-[12px] rounded-[var(--r-sm)]'
      : pill
        ? 'h-6 px-2 text-[11px] rounded-full'
        : 'h-[22px] px-2 text-[11.5px] rounded-[calc(var(--r-sm)-1px)]';
  return (
    <div
      id={id}
      role={role}
      aria-label={ariaLabel}
      className={cn(
        'inline-flex items-center gap-0.5',
        pill
          ? 'rounded-full border-0 bg-transparent p-0'
          : 'rounded-[var(--r-md)] border border-[var(--line)] bg-[var(--seg-bg)] p-[2.5px]',
        className,
      )}
    >
      {options.map((opt) => {
        const active = value === opt.value;
        return (
          <button
            key={String(opt.value)}
            type="button"
            data-tip={opt.title}
            aria-pressed={active}
            aria-disabled={opt.disabled || undefined}
            aria-description={opt.disabled ? opt.title : undefined}
            {...opt.dataAttr}
            onClick={() => { if (!opt.disabled) onChange(opt.value); }}
            className={cn(
              'inline-flex items-center justify-center gap-1 border-0 font-medium leading-none cursor-pointer whitespace-nowrap transition-colors',
              itemClass,
              opt.disabled && 'opacity-50 cursor-not-allowed',
              active
                ? pill
                  ? 'bg-[var(--seg-active)] font-semibold text-[var(--ink)] shadow-[0_1px_2px_var(--shadow-soft),0_0_0_1px_var(--line-strong)]'
                  : 'bg-[var(--seg-active)] font-semibold text-[var(--ink)] shadow-[0_1px_2px_var(--shadow-soft),0_0_0_1px_var(--line)]'
                : 'bg-transparent text-[var(--muted)] hover:bg-[var(--inset)] hover:text-[var(--ink)]',
            )}
          >
            {opt.label}
          </button>
        );
      })}
    </div>
  );
}
