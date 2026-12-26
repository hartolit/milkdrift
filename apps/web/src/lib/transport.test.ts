import { describe, expect, it, vi } from 'vitest';
import { DaemonClient, DaemonError, streamEvents } from './transport';
import { PROTOCOL } from './protocol.generated';

describe('authenticated observation transport', () => {
  it('joins complete authorized publication ranges and refuses a partial or mismatched response', async () => {
    const client = new DaemonClient('http://127.0.0.1:10001', 'private-value');
    const { signal } = new AbortController();
    const range = (size: number, header: string) => new Response(new Uint8Array(size), { status: 206, headers: { 'Content-Range': header } });
    const fetchMock = vi.spyOn(globalThis, 'fetch')
      .mockResolvedValueOnce(range(1048576, 'bytes 0-1048575/1048577'))
      .mockResolvedValueOnce(range(1, 'bytes 1048576-1048576/1048577'))
      .mockResolvedValueOnce(range(1, 'bytes 0-1/2'))
      .mockResolvedValueOnce(range(2, 'bytes 0-1/3'));
    const publication = await client.downloadPublication('output', 1048577, 2097152, signal);
    expect(publication.size).toBe(1048577);
    expect(fetchMock.mock.calls.map(([, options]) => new Headers(options?.headers).get('Range'))).toEqual(['bytes=0-1048575', 'bytes=1048576-1048576']);
    await expect(client.downloadPublication('output', 2, 20, signal)).rejects.toThrow('incomplete');
    await expect(client.downloadPublication('output', 2, 20, signal)).rejects.toThrow('does not match');
    await expect(client.downloadPublication('output', 21, 20, signal)).rejects.toThrow('limit');
    expect(fetchMock).toHaveBeenCalledTimes(4);
    fetchMock.mockRestore();
  });

  it('keeps credentials in headers and clears them on disconnect', async () => {
    const fetchMock = vi.spyOn(globalThis, 'fetch').mockResolvedValue(new Response(JSON.stringify({ protocol: PROTOCOL, value: { daemon_id: 'a' } })));
    const client = new DaemonClient('http://127.0.0.1:10001', 'private-value');
    await expect(client.request('/v1/session')).resolves.toEqual({ daemon_id: 'a' });
    expect(fetchMock.mock.calls[0][0]).toBe('http://127.0.0.1:10001/v1/session');
    expect(new Headers(fetchMock.mock.calls[0][1]?.headers).get('Authorization')).toBe('Bearer private-value');
    client.disconnect();
    await expect(client.request('/v1/session')).rejects.toThrow('disconnected');
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it('does not borrow another connection credential', async () => {
    const fetchMock = vi.spyOn(globalThis, 'fetch').mockImplementation(async () => new Response(JSON.stringify({ protocol: PROTOCOL, value: {} })));
    const first = new DaemonClient('http://127.0.0.1:10001', 'first');
    const second = new DaemonClient('http://127.0.0.1:10002', 'second');
    await Promise.all([first.request('/v1/session'), second.request('/v1/session')]);
    expect(fetchMock.mock.calls.map(([, init]) => new Headers(init?.headers).get('Authorization'))).toEqual(['Bearer first', 'Bearer second']);
  });

  it('binds ordinary reads and mutations to the learned daemon and forbids credential redirects', async () => {
    const fetchMock = vi.spyOn(globalThis, 'fetch').mockImplementation(async () => new Response(JSON.stringify({ protocol: PROTOCOL, value: {} })));
    const client = new DaemonClient('http://127.0.0.1:10001', 'private-value');
    await client.request('/v1/session');
    client.bindIdentity('learned-daemon');
    await client.request('/v1/workflows');
    await client.request('/v1/daemon/rename', { request_id: 'exact-request', expected_generation: 1, name: 'Studio' });
    await client.request('/v1/daemon/workflow-capacity', { request_id: 'storage-request' });
    await client.request('/v1/daemon/workflow-capacity/requests/storage-request');
    await client.request('/v1/daemon/workflow-retention/preview', { daemon_id: 'learned-daemon', period_seconds: null });
    await client.request('/v1/daemon/workflow-retention', { request_id: 'retention-request' });
    await client.request('/v1/daemon/workflow-retention/requests/retention-request');
    expect(new Headers(fetchMock.mock.calls[0]?.[1]?.headers).has('x-milkdrift-daemon')).toBe(false);
    for (const [, init] of fetchMock.mock.calls.slice(1)) {
      expect(new Headers(init?.headers).get('x-milkdrift-daemon')).toBe('learned-daemon');
      expect(init?.redirect).toBe('error');
      expect(init?.credentials).toBe('omit');
    }
  });

  it('binds SSE cursors and daemon identity in authenticated headers', async () => {
    const fetchMock = vi.spyOn(globalThis, 'fetch').mockResolvedValue(new Response('event: workflow_changed\nid: cursor-b\ndata: {}\n\n'));
    const client = new DaemonClient('http://127.0.0.1:10001', 'private-value');
    client.bindIdentity('daemon-a');
    const callback = vi.fn(async () => {});
    await client.stream('/v1/workflows/stream', callback, new AbortController().signal, 'cursor-a');
    const headers = new Headers(fetchMock.mock.calls[0][1]?.headers);
    expect(headers.get('Last-Event-ID')).toBe('cursor-a');
    expect(headers.get('x-milkdrift-daemon')).toBe('daemon-a');
    expect(headers.get('Accept')).toBe('text/event-stream');
    expect(fetchMock.mock.calls[0][0]).toBe('http://127.0.0.1:10001/v1/workflows/stream');
    expect(callback).toHaveBeenCalledWith({ event: 'workflow_changed', id: 'cursor-b', data: '{}' });
  });

  it('retains forbidden and expired failure classifications', async () => {
    vi.spyOn(globalThis, 'fetch').mockResolvedValue(new Response('{"code":"unauthorized","message":"Scope revoked","request_id":"r1"}', { status: 403 }));
    const client = new DaemonClient('http://127.0.0.1:10001', 'private-value');
    try {
      await client.request('/v1/workflows');
      throw new Error('Expected refusal');
    } catch (error) {
      expect(error).toBeInstanceOf(DaemonError);
      expect((error as DaemonError).authorizationLost).toBe(true);
      expect((error as DaemonError).requestId).toBe('r1');
    }
  });

  it.each([
    ['active.rows', 'active task or wait slots'],
    ['active.edges', 'dependency limit'],
    ['active.checks', 'active check limit'],
    ['active.reservations', 'execution reservation limit'],
    ['active.bytes', 'active byte limit'],
    ['storage.history_bytes', 'history bytes'],
    ['storage.receipt_bytes', 'receipt bytes'],
    ['storage.receipt_entries', 'receipt slots'],
    ['storage.successor', 'one more receipt slot and 8,192 bytes'],
  ])('explains a named %s refusal without reclassifying an unrelated failure', async (dimension, explanation) => {
    const body = { code: 'overload', message: 'Original error', request_id: 'r1', details: { limit: 'workflow.' + dimension } };
    vi.spyOn(globalThis, 'fetch')
      .mockResolvedValueOnce(Response.json(body, { status: 429 }))
      .mockResolvedValueOnce(Response.json({ ...body, code: 'uncertain' }, { status: 409 }))
      .mockResolvedValueOnce(Response.json({ ...body, details: {} }, { status: 429 }));
    const client = new DaemonClient('http://127.0.0.1:10001', 'private-value');
    await expect(client.request('/v1/workflows', {})).rejects.toMatchObject({
      message: expect.stringContaining(explanation), requestId: 'r1', code: 'overload', status: 429, limit: body.details.limit,
    });
    await expect(client.request('/v1/workflows', {})).rejects.toMatchObject({ message: 'Original error', code: 'uncertain' });
    await expect(client.request('/v1/workflows', {})).rejects.toMatchObject({ message: 'Original error', code: 'overload' });
  });

  it('parses fragmented UTF-8 events and does not emit an unfinished event', async () => {
    const encoded = new TextEncoder().encode(': keepalive\r\nid: cursor-a\r\nevent: snapshot\r\ndata: {"title":"æ"}\r\n\r\ndata: partial');
    const stream = new ReadableStream<Uint8Array>({ start(controller) {
      for (const byte of encoded) controller.enqueue(Uint8Array.of(byte));
      controller.close();
    } });
    const events = [];
    for await (const event of streamEvents(stream)) events.push(event);
    expect(events).toEqual([{ event: 'snapshot', id: 'cursor-a', data: '{"title":"æ"}' }]);
  });
});
