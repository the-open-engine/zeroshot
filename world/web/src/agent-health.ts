import type { ExternalAgent } from './generated/snapshot';
export type { HealthSignal } from './generated/snapshot';
/** Operational metadata is classified by core; presentation never inspects transcripts. */
export type AgentHealth = Pick<ExternalAgent, 'health'>;
