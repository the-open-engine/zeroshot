import * as PopoverPrimitive from '@radix-ui/react-popover';
import * as React from 'react';
import { cn } from './cn';

export function Popover({ modal = false, ...props }: PopoverPrimitive.PopoverProps) {
  // Non-modal avoids react-remove-scroll runtime <style> injection under strict CSP (style-src 'self').
  return <PopoverPrimitive.Root modal={modal} {...props} />;
}

export const PopoverTrigger = PopoverPrimitive.Trigger;
export const PopoverAnchor = PopoverPrimitive.Anchor;

export const PopoverContent = React.forwardRef<
  React.ComponentRef<typeof PopoverPrimitive.Content>,
  React.ComponentPropsWithoutRef<typeof PopoverPrimitive.Content> & { portal?: boolean }
>(({ className, align = 'start', sideOffset = 7, collisionPadding = 10, portal = true, ...props }, ref) => {
  const content = (
    <PopoverPrimitive.Content
      ref={ref}
      align={align}
      sideOffset={sideOffset}
      collisionPadding={collisionPadding}
      className={cn(
        'hud-surface z-50 flex flex-col overflow-hidden rounded-[var(--r-lg)]',
        'border border-[var(--line-strong)] bg-[var(--surface-solid)] text-[var(--ink)]',
        'shadow-[0_18px_40px_-10px_var(--shadow),0_2px_6px_var(--shadow-soft)] outline-none',
        className,
      )}
      {...props}
    />
  );
  return portal ? <PopoverPrimitive.Portal>{content}</PopoverPrimitive.Portal> : content;
});
PopoverContent.displayName = 'PopoverContent';
