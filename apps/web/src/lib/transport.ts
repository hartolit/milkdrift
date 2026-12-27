import { endpointUrl } from './connections';
import { decodeResponse } from './protocol.generated';

function limitMessage(limit: unknown): string | undefined {
  switch (limit) {
    case 'workflow.active.rows': return 'This change needs more active task or wait slots than the daemon has available. Submit fewer tasks or wait for work to settle.';
    case 'workflow.active.edges': return 'This change would exceed the daemon’s dependency limit. Reduce the number of links or wait for work to settle.';
    case 'workflow.active.checks': return 'This change would exceed the daemon’s active check limit. Resolve outstanding checks or narrow the change.';
    case 'workflow.active.reservations': return 'This change would exceed the daemon’s execution reservation limit. Wait for tasks and executor cleanup to finish.';
    case 'workflow.active.bytes': return 'This change would exceed the daemon’s active byte limit. Submit a smaller change or wait for work to settle.';
    case 'workflow.storage.history_bytes': return 'This change needs more history bytes than are available. Reduce the change or ask a storage manager to increase history space.';
    case 'workflow.storage.receipt_bytes': return 'The daemon has too few receipt bytes for this change. Ask a storage manager to increase receipt space.';
    case 'workflow.storage.receipt_entries': return 'The daemon has too few receipt slots for this change. Ask a storage manager to increase the receipt count.';
    case 'workflow.storage.successor': return 'Leave room for the next increase. Cover retained work and this receipt, then reserve one more receipt slot and 8,192 bytes.';
  }
}

export class DaemonError extends Error {
  constructor(
    public readonly code: string,
    message: string,
    public readonly status: number,
    public readonly requestId?: string,
    public readonly limit?: string,
  ) {
    super(message);
    this.name = 'DaemonError';
  }

  get authorizationLost(): boolean {
    return this.status === 401 || this.status === 403;
  }

  // A changed grant can fail the cursor binding check before the daemon
  // can report an older incarnation. Only retry a request that had a cursor.
  rejectsCursor(cursor: string | null | undefined): boolean {
    return !!cursor && (this.status === 410 || this.code === 'expired_cursor'
      || this.status === 400 && this.code === 'invalid_input');
  }
}

export interface StreamEvent {
  event: string;
  id?: string;
  data: string;
}

/** Network chunks need not end at a UTF-8, line or event boundary. */
export async function* streamEvents(body: ReadableStream<Uint8Array>): AsyncGenerator<StreamEvent> {
  const reader = body.getReader();
  const decoder = new TextDecoder();
  let buffer = '';
  let data: string[] = [];
  let event = 'message';
  let id: string | undefined;
  let eventBytes = 0;
  try {
    while (true) {
      const { value, done } = await reader.read();
      buffer += done ? decoder.decode() : decoder.decode(value, { stream: true });
      if (buffer.length + eventBytes > 2 * 1024 * 1024) {
        throw new Error('The daemon stream exceeded the client observation bound. Reconnect to refresh.');
      }
      let newline: number;
      while ((newline = buffer.indexOf('\n')) >= 0) {
        const line = buffer.slice(0, newline).replace(/\r$/, '');
        buffer = buffer.slice(newline + 1);
        if (!line) {
          if (data.length) yield { event, id, data: data.join('\n') };
          data = [];
          event = 'message';
          id = undefined;
          eventBytes = 0;
        } else if (!line.startsWith(':')) {
          const colon = line.indexOf(':');
          const field = colon < 0 ? line : line.slice(0, colon);
          const content = colon < 0 ? '' : line.slice(colon + 1).replace(/^ /, '');
          if (field === 'data') { data.push(content); eventBytes += content.length; }
          else if (field === 'event') event = content;
          else if (field === 'id' && !content.includes('\0')) id = content;
        }
      }
      if (done) break;
    }
  } finally {
    await reader.cancel().catch(() => undefined);
    reader.releaseLock();
  }
}

export class DaemonClient {
  readonly endpoint: string;
  #token: string;
  #daemonId: string | undefined;
  #lifetime = new AbortController();

  constructor(endpoint: string, token: string) {
    this.endpoint = endpointUrl(endpoint);
    this.#token = token.trim();
    if (!this.#token) throw new Error('Enter your scoped bearer credential to connect.');
  }

  disconnect(): void {
    this.#lifetime.abort();
    this.#token = '';
  }

  bindIdentity(daemonId: string): void {
    this.#daemonId = daemonId;
  }

  async #fetch(path: string, init: RequestInit = {}): Promise<Response> {
    if (!this.#token) throw new Error('This connection is disconnected. Authenticate again.');
    const headers = new Headers(init.headers);
    headers.set('Authorization', `Bearer ${this.#token}`);
    if (this.#daemonId) headers.set('x-milkdrift-daemon', this.#daemonId);
    if (!headers.has('Accept')) headers.set('Accept', 'application/json');
    if (init.body) headers.set('Content-Type', 'application/json');
    let response: Response;
    try {
      response = await fetch(`${this.endpoint}${path}`, {
        ...init,
        headers,
        credentials: 'omit',
        cache: 'no-store',
        redirect: 'error',
        signal: init.signal
          ? AbortSignal.any([this.#lifetime.signal, init.signal])
          : this.#lifetime.signal,
      });
    } catch (error) {
      if (error instanceof Error && error.name === 'AbortError') throw error;
      if (error instanceof Error && error.name === 'TimeoutError') throw new Error('The daemon did not reply within 30 seconds. If you submitted a change, look up its receipt or replay the exact request; it may already have been accepted.', { cause: error });
      throw new Error('The daemon could not be reached. Check its address, HTTPS certificate and allowed browser origin. A submitted request may still have been accepted.', { cause: error });
    }
    if (!response.ok) {
      const error = await response.json().catch(() => null) as {
        code?: string; message?: string; request_id?: string; details?: { limit?: string };
      } | null;
      const limit = response.status === 429 && error?.code === 'overload'
        ? error.details?.limit : undefined;
      throw new DaemonError(
        error?.code ?? 'transport_error',
        limitMessage(limit) ?? error?.message ?? `The daemon refused this request (HTTP ${response.status}).`,
        response.status,
        error?.request_id,
        limit,
      );
    }
    return response;
  }

  async request<T>(path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
    const response = await this.#fetch(path, {
      method: body === undefined ? 'GET' : 'POST',
      body: body === undefined ? undefined : JSON.stringify(body),
      signal: signal ? AbortSignal.any([signal, AbortSignal.timeout(30_000)]) : AbortSignal.timeout(30_000),
    });
    return decodeResponse<T>(await response.json());
  }

  async download(path: string, signal: AbortSignal): Promise<Blob> {
    return (await this.#fetch(path, { signal: AbortSignal.any([signal, AbortSignal.timeout(30_000)]) })).blob();
  }

  // Artifact GET returns a bounded range, even without a Range header.
  // Only release a download when all the named publication's bytes arrived.
  async downloadPublication(id: string, bytes: number, limit: number, signal: AbortSignal): Promise<Blob> {
    if (!Number.isSafeInteger(limit) || !Number.isSafeInteger(bytes) || bytes < 0 || bytes > limit) throw new Error('This publication exceeds the task output limit.');
    const data = new Uint8Array(bytes);
    const deadline = AbortSignal.any([signal, AbortSignal.timeout(30_000)]);
    let offset = 0;
    do {
      const end = Math.max(0, Math.min(bytes, offset + 1_048_576) - 1);
      const response = await this.#fetch(`/v1/artifacts/${encodeURIComponent(id)}/content`, {
        headers: { Range: `bytes=${offset}-${end}` }, signal: deadline,
      });
      if (response.status !== 206 || response.headers.get('Content-Range') !== `bytes ${offset}-${end}/${bytes}`) {
        await response.body?.cancel();
        throw new Error('This range does not match the reviewed publication. Refresh its evidence.');
      }
      const reader = response.body?.getReader();
      const next = bytes ? end + 1 : 0;
      if (reader) {
        try {
          while (true) {
            const { value, done } = await reader.read();
            if (done) break;
            if (value.length > next - offset) throw new Error('The response exceeded the requested publication range.');
            data.set(value, offset);
            offset += value.length;
          }
        } finally {
          await reader.cancel().catch(() => undefined);
          reader.releaseLock();
        }
      }
      if (offset !== next) throw new Error('The publication download was incomplete.');
    } while (offset < bytes);
    return new Blob([data], { type: 'application/octet-stream' });
  }

  async stream(path: string, onEvent: (event: StreamEvent) => void, signal: AbortSignal, cursor?: string): Promise<void> {
    const headers = new Headers({ Accept: 'text/event-stream' });
    if (cursor) headers.set('Last-Event-ID', cursor);
    const response = await this.#fetch(path, { signal, headers });
    if (!response.body) throw new Error('The daemon did not provide an observation stream.');
    for await (const event of streamEvents(response.body)) onEvent(event);
  }
}
