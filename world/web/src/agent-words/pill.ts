/** A working agent's map pill (`editing auth.ts`, `running tests`, `needs you`) and a seated one's (`Done`). No branch, PR or folder. */
import { agentOutcome } from '../agent-outcomes.js';
import type { ExternalAgent } from '../factory-types.js';
import { classifyAgentPosture } from '../layers/pipeline/model.js';
import type { AgentPosture } from '../layers/pipeline/types.js';
import { isWaitingAgent } from '../needs-you.js';
import { agentFileName, minutesSince, shortSpan } from './names.js';

export type PillTone = 'live' | 'attention' | 'warn';
export interface AgentPill { text: string; tone: PillTone }

/** A working pill's whole text stays within this many characters: `editing timeline….ts`. */
export const PILL_MAX = 20;

/** What a shell command does, by its words. Anything else is plain `running bash`. */
const COMMANDS: [RegExp, string][] = [
  [/\b(?:tests?|pytest|vitest|jest|nextest|mocha|e2e)\b/i, 'running tests'],
  [/\b(?:build|compile|tsc|bundle)\b/i, 'building'],
  [/\b(?:clippy|lint|eslint|fmt|check|opcore|typecheck)\b/i, 'running checks'],
  [/\bgit\b/i, 'running git'],
];

export function commandActivity(text: string | null | undefined) {
  const clean = text || '';
  return COMMANDS.find(([re]) => re.test(clean))?.[1] || 'running bash';
}

/** The agent's newest command or tool text: its published action, else its latest recorded step. */
function latestText(a: Pick<ExternalAgent, 'action' | 'recent'>) {
  if (a.action?.trim()) return a.action;
  const last = a.recent?.at(-1);
  return last ? `${last.kind || ''} ${last.text || ''}` : '';
}

/** `editing <name>` within `max` characters, keeping the extension: `timeline-ui.ts` becomes `timeline….ts`. */
function verbFile(verb: string, name: string, max: number) {
  if (!name) return verb;
  const room = max - verb.length - 1;
  if (name.length <= room) return `${verb} ${name}`;
  const dot = name.lastIndexOf('.');
  const ext = dot > 0 && name.length - dot <= 6 ? name.slice(dot) : '';
  const head = Math.max(1, room - ext.length - 1);
  return `${verb} ${name.slice(0, head)}…${ext}`;
}

/** Minutes the agent has been quiet: since its last output, else since it was last active. */
export function quietMinutes(a: Pick<ExternalAgent, 'lastActive'> & { lastOutputAt?: string | null }, refNow: number) {
  return minutesSince(a.lastOutputAt, refNow) ?? minutesSince(a.lastActive, refNow);
}

export interface PillOptions {
  /** Town overview: verbs alone, so several agents in one folder never stack into walls of text. */
  compact?: boolean;
  refNow: number;
  /** Already resolved for this agent (its pose), or classified here. */
  posture?: AgentPosture;
  filePath?: string;
}

/** What a working agent does in plain lower-case words (`editing auth.ts`, `running tests`); the inspector reuses it. */
export function activityWords(a: ExternalAgent, posture: AgentPosture, opts: Pick<PillOptions, 'compact' | 'filePath'> = {}, max = PILL_MAX) {
  switch (posture) {
    case 'editing': return opts.compact ? 'editing' : verbFile('editing', agentFileName(a, opts.filePath), max);
    case 'reading': return opts.compact ? 'reading' : verbFile('reading', agentFileName(a, opts.filePath), max);
    case 'testing':
    case 'running': return commandActivity(latestText(a));
    case 'planning': return 'planning';
    default: return 'thinking';
  }
}

/** A working agent's pill: one or two plain words, the waiting and quiet states in their own tone. */
export function agentPill(a: ExternalAgent, opts: PillOptions, max = PILL_MAX): AgentPill {
  if (isWaitingAgent(a)) return { text: 'needs you', tone: 'attention' };
  const posture = opts.posture || classifyAgentPosture(a);
  if (posture === 'stalled') {
    const mins = quietMinutes(a, opts.refNow);
    return { text: mins == null ? 'quiet' : `quiet ${shortSpan(mins)}`, tone: 'warn' };
  }
  if (a.posture === 'reviewing') return { text: 'reviewing', tone: 'live' };
  return { text: activityWords(a, posture, opts, max), tone: 'live' };
}

/** A seated agent's pill: how its last turn ended, or idle. */
export function benchPillText(a: ExternalAgent) {
  const outcome = agentOutcome(a);
  if (outcome) return outcome.kind === 'failed' ? 'Failed' : 'Done';
  return a.unread ? 'Done' : 'Idle';
}
