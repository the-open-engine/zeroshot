/** Turn outcomes are recorded by core, never inferred from health or replay movement. */
import type { AgentOutcome, ExternalAgent } from './factory-types';

export function agentOutcome(agent: ExternalAgent): AgentOutcome | undefined {
  if (!agent.managed || agent.state === 'working' || agent.state === 'stopped') return;
  const outcome = agent.outcomes?.at(-1);
  return outcome?.kind === 'finished' || outcome?.kind === 'failed' ? outcome : undefined;
}
