import { Slot } from '@radix-ui/react-slot';
import { cva, type VariantProps } from 'class-variance-authority';
import * as React from 'react';
import { cn } from './cn';

export const buttonVariants = cva(
  [
    'inline-flex items-center justify-center gap-1.5 whitespace-nowrap font-medium select-none',
    'rounded-[var(--r-md)] border text-[12.5px] leading-none cursor-pointer',
    'transition-[background-color,border-color,color,box-shadow,transform] duration-150',
    'active:translate-y-[0.5px] disabled:pointer-events-none disabled:opacity-45',
    'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--accent)] focus-visible:ring-offset-1 focus-visible:ring-offset-[var(--surface-solid)]',
  ].join(' '),
  {
    variants: {
      variant: {
        default:
          'hud-btn border-[var(--line-strong)] bg-[var(--btn-bg)] text-[var(--ink)] shadow-[0_1px_2px_var(--shadow-soft)] hover:border-[var(--ink-2)] hover:bg-[var(--btn-hover)]',
        primary:
          'hud-cta border-[var(--ink)] bg-[var(--ink)] text-[var(--surface-lit)] font-semibold shadow-[0_1px_2px_var(--shadow-soft)] hover:border-[var(--accent)] hover:bg-[var(--accent)] hover:text-[#fffcf6]',
        secondary:
          'hud-btn border-[var(--line-strong)] bg-[var(--btn-bg)] text-[var(--ink-2)] hover:border-[var(--ink-2)] hover:bg-[var(--btn-hover)] hover:text-[var(--ink)]',
        ghost:
          'border-transparent bg-transparent text-[var(--muted)] hover:border-[var(--line)] hover:bg-[var(--inset)] hover:text-[var(--ink)]',
        accentSoft:
          'border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent)] font-semibold hover:border-[var(--accent)] hover:bg-[var(--accent)] hover:text-[var(--surface-lit)]',
        destructive:
          'border-[var(--bad-border)] bg-[var(--bad-soft)] text-[var(--bad)] font-semibold hover:border-[var(--bad)] hover:bg-[var(--bad)] hover:text-[#fffcf6]',
      },
      size: {
        xs: 'h-6 px-2 text-[11px] rounded-[var(--r-sm)] gap-1',
        sm: 'h-7 px-2.5 text-[12px] rounded-[var(--r-sm)] gap-1.5',
        default: 'h-8 px-2.5 text-[12.5px] gap-1.5',
        icon: 'h-7 w-7 p-0 rounded-[var(--r-md)]',
        iconSm: 'h-6 w-6 p-0 rounded-[var(--r-sm)]',
      },
    },
    defaultVariants: {
      variant: 'default',
      size: 'default',
    },
  },
);

export interface ButtonProps
  extends React.ButtonHTMLAttributes<HTMLButtonElement>,
    VariantProps<typeof buttonVariants> {
  asChild?: boolean;
}

export const Button = React.forwardRef<HTMLButtonElement, ButtonProps>(
  ({ className, variant, size, asChild = false, type = 'button', ...props }, ref) => {
    const Comp = asChild ? Slot : 'button';
    return (
      <Comp
        ref={ref}
        type={asChild ? undefined : type}
        className={cn(buttonVariants({ variant, size }), className)}
        {...props}
      />
    );
  },
);
Button.displayName = 'Button';
