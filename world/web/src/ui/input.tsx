import * as React from 'react';
import { cn } from './cn';

const fieldBase = [
  'w-full rounded-[var(--r-md)] border border-[var(--line-strong)] bg-[var(--surface-lit)]',
  'text-[var(--ink)] placeholder:text-[var(--subtle)]',
  'shadow-[inset_0_1px_2px_var(--shadow-soft)] outline-none',
  'transition-[border-color,box-shadow,background-color] duration-150',
  'hover:not-focus:border-[var(--ink-2)]',
  'focus:border-[var(--accent)] focus:ring-3 focus:ring-[var(--focus-ring)]',
].join(' ');

export const Input = React.forwardRef<HTMLInputElement, React.InputHTMLAttributes<HTMLInputElement>>(
  ({ className, ...props }, ref) => (
    <input
      ref={ref}
      className={cn(fieldBase, 'h-8 px-2.5 text-[12.5px] leading-none', className)}
      {...props}
    />
  ),
);
Input.displayName = 'Input';

export const Textarea = React.forwardRef<HTMLTextAreaElement, React.TextareaHTMLAttributes<HTMLTextAreaElement>>(
  ({ className, ...props }, ref) => (
    <textarea
      ref={ref}
      className={cn(fieldBase, 'px-3 py-2 text-[13px] leading-[1.45]', className)}
      {...props}
    />
  ),
);
Textarea.displayName = 'Textarea';
