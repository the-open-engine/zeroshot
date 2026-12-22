import { validMcpCatalog, type McpOption } from './mcp';
import { parseLosslessJson } from './lossless-json';
import type { WorkerOption } from './workers';
import { validMachineCatalog, type MachineOption } from './machines';
import { validRunSizeCatalog, type RunSizeCatalog } from './run-sizes';
import type { Document, Template } from './domain';
export type Summary = { id: string; name: string; isDefault: boolean };
export type ProfileProblem = { name: string; isDefault: boolean; message: string };
export type ProfileList = { profiles: Summary[]; problems?: ProfileProblem[] };
export type Saved = { profile: Document & Summary; revision: string };
export type ApiClient = <T>(
  path: string,
  body?: unknown,
  signal?: AbortSignal,
  headers?: Record<string, string>,
  method?: 'GET' | 'POST' | 'DELETE'
) => Promise<T>;

export class ApiError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
    readonly details?: unknown
  ) {
    super(message);
    this.name = 'ApiError';
  }
}

/** Only this adapter knows the browser API's mount point and HTTP error envelope. */
export function createApiClient(base: URL, fetcher: typeof fetch = fetch): ApiClient {
  return async <T>(
    path: string,
    body?: unknown,
    signal?: AbortSignal,
    headers?: Record<string, string>,
    method: 'GET' | 'POST' | 'DELETE' = body === undefined ? 'GET' : 'POST'
  ): Promise<T> => {
    const response = await fetcher(new URL(path, base), {
      method,
      headers: {
        ...headers,
        ...(body === undefined ? {} : { 'Content-Type': 'application/json' }),
      },
      body: body === undefined ? undefined : JSON.stringify(body),
      signal,
      cache: 'no-store',
    });
    const data = await response
      .text()
      .then(parseLosslessJson)
      .catch(() => null);
    if (!response.ok) {
      const problem = data && typeof data === 'object' ? (data as Record<string, unknown>) : {};
      throw new ApiError(
        response.status,
        typeof problem.code === 'string' ? problem.code : 'request_failed',
        typeof problem.message === 'string'
          ? problem.message
          : `Request failed (${response.status}).`,
        problem.details
      );
    }
    if (data === null)
      throw new ApiError(
        response.status,
        'invalid_response',
        'The server returned an invalid response.'
      );
    return data as T;
  };
}

export type HarnessOption = {
  id: string;
  label: string;
  providers: string[];
  source?: 'core' | 'contributed';
};

export type WorkspaceIdentity = { kind: 'local' | 'target' | 'platform'; id: string };
export type Bootstrap = {
  templates: Template[];
  workers?: WorkerOption[];
  runtimeSchema: any;
  harnesses?: HarnessOption[];
  mcpServers?: McpOption[];
  machines?: MachineOption[];
  runSizes?: RunSizeCatalog;
  version: number;
  workspace: WorkspaceIdentity;
};

function validHarnessOption(value: unknown): value is HarnessOption {
  const entry = value as Partial<HarnessOption> | null;
  return (
    !!entry &&
    typeof entry.id === 'string' &&
    !!entry.id.trim() &&
    typeof entry.label === 'string' &&
    !!entry.label.trim() &&
    Array.isArray(entry.providers) &&
    entry.providers.every((provider) => typeof provider === 'string' && !!provider.trim())
  );
}

function validHarnessCatalog(value: unknown): boolean {
  return value === undefined || (Array.isArray(value) && value.every(validHarnessOption));
}

export function readBootstrap(value: unknown): Bootstrap {
  const result = value as Partial<Bootstrap> | null;
  if (result?.version !== 1)
    throw new ApiError(
      200,
      'incompatible_ui',
      'This UI and server use different interface versions. Reload after updating Zeroshot.'
    );
  if (
    !Array.isArray(result.templates) ||
    !result.runtimeSchema ||
    !validHarnessCatalog(result.harnesses) ||
    !validMcpCatalog(result.mcpServers) ||
    !validMachineCatalog(result.machines) ||
    !validRunSizeCatalog(result.runSizes) ||
    !['local', 'target', 'platform'].includes(result.workspace?.kind ?? '') ||
    typeof result.workspace?.id !== 'string' ||
    !result.workspace.id.trim()
  )
    throw new ApiError(200, 'invalid_bootstrap', 'The server did not identify its workspace.');
  return result as Bootstrap;
}
