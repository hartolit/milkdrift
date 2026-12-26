import type { MethodCommandRequest, MethodDto, MethodSelectionDto, MethodTemplateDto, MethodUsesDto } from './protocol.generated';
import type { DaemonClient } from './transport';

// The saved library and the workflow queue have independent guards and permissions.
export interface LibraryState {
  id: string;
  draft?: { generation: number; template: MethodTemplateDto };
  pending: MethodCommandRequest | null;
}

export interface MethodUseDraft {
  id: string | null;
  version: number;
  selection: MethodSelectionDto;
}

export async function readMethod(client: DaemonClient, id: string, signal: AbortSignal) {
  const method = await client.request<MethodDto>(`/v1/methods/${encodeURIComponent(id)}`, undefined, signal);
  if (method.id !== id) throw new Error('The daemon returned a different method. Refresh the library.');
  return method;
}

export async function readUses(client: DaemonClient, scope: 'method_id' | 'workflow_id', id: string, signal: AbortSignal) {
  return client.request<MethodUsesDto>(`/v1/method-uses?${scope}=${encodeURIComponent(id)}`, undefined, signal);
}

export function nameAvailable(names: Record<string, unknown>, name: string) {
  return !!name.trim() && !Object.hasOwn(names, name);
}

// Keep a readable hint for a fresh client with several missing inputs.
// Only the entire unique key selects a source, even for equal parameter names.
export function newMethodInput(parameter: string) {
  const prefix = `input_${crypto.randomUUID().replaceAll('-', '')}.`;
  return prefix + parameter.slice(0, 128 - prefix.length);
}

export function methodInputLabel(name: string) {
  return name.replace(/^input_[a-f0-9]{32}\./, '');
}

// Aliases and model input slots belong to the template. The daemon allocates
// workflow identities and rewrites references only when the use activates.
export function nextName(prefix: string, names: string[]) {
  let index = 1;
  while (names.includes(prefix + index)) index++;
  return prefix + index;
}
