/** Pure HTML health badge formatter for canvas map overlay labels. */
import type { AgentHealth } from './agent-health';
import { esc } from './format';

export function badgeHtml(subject: AgentHealth) {
  return (subject.health || [])
    .map((h) => `<span class="agent-health ${esc(h.severity)}">${esc(h.label)}</span>`)
    .join('');
}
