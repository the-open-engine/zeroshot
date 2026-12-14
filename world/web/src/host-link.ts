import type { HostLink } from './types.js';

function hasText(value: unknown): value is string {
  return typeof value === 'string' && value.trim().length > 0;
}

/** A host may add a same-origin navigation link without changing the map shell. */
export function hostLinkUrl(link: HostLink | undefined, base: string): URL | undefined {
  if (!link || !hasText(link.label) || !hasText(link.href)) return;
  try {
    const url = new URL(link.href, base);
    if (url.origin === new URL(base).origin && /^https?:$/.test(url.protocol) && !url.username && !url.password) return url;
  } catch { /* An invalid optional link leaves the rest of the map usable. */ }
}
