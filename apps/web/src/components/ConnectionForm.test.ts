import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { afterEach, expect, it, vi } from 'vitest';
import ConnectionForm from './ConnectionForm.svelte';

afterEach(cleanup);

function tokenFile(content: string | Uint8Array) {
  const bytes = typeof content === 'string' ? new TextEncoder().encode(content) : content;
  return { name: 'operator.token', size: bytes.length, arrayBuffer: vi.fn(async () => bytes.buffer) };
}
async function selectedFile(file: ReturnType<typeof tokenFile>) {
  const onconnect = vi.fn(async () => {});
  const view = render(ConnectionForm, { onconnect, oncancel: vi.fn() });
  await fireEvent.input(screen.getByLabelText('Daemon URL'), { target: { value: 'https://studio.example' } });
  await fireEvent.input(screen.getByLabelText('Bearer credential'), { target: { value: 'discard-this-paste' } });
  const input = screen.getByLabelText('Local token file') as HTMLInputElement;
  await fireEvent.change(input, { target: { files: [file] } });
  expect(file.arrayBuffer).not.toHaveBeenCalled();
  expect((screen.getByLabelText('Bearer credential') as HTMLInputElement).value).toBe('');
  const submit = () => fireEvent.submit(screen.getByRole('button', { name: 'Connect' }).closest('form')!);
  return { view, onconnect, submit, input };
}

it('clears the credential field when connecting and exposes a failed connection accessibly', async () => {
  const onconnect = vi.fn(async () => { throw new Error('This address now connects to a different daemon.'); });
  render(ConnectionForm, { onconnect, oncancel: vi.fn() });
  expect(screen.queryByLabelText('Connection name')).toBeNull();
  expect(screen.queryByLabelText('Installation identity')).toBeNull();
  await fireEvent.input(screen.getByLabelText('Daemon URL'), { target: { value: 'https://studio.example' } });
  await fireEvent.input(screen.getByLabelText('Bearer credential'), { target: { value: 'private-token' } });
  await fireEvent.submit(screen.getByRole('button', { name: 'Connect' }).closest('form')!);
  expect(onconnect).toHaveBeenCalledWith({ endpoint: 'https://studio.example', token: 'private-token' });
  expect((screen.getByLabelText('Bearer credential') as HTMLInputElement).value).toBe('');
  expect(screen.getByRole('alert').textContent).toContain('This address now connects to a different daemon.');
});

it.each(['', '\n', '\r\n'])('reads only the selected token on submit and clears the file with line ending %j', async (ending) => {
  const file = tokenFile('private-token' + ending);
  const { submit, onconnect, input } = await selectedFile(file);
  await submit();
  await waitFor(() => expect(onconnect).toHaveBeenCalledWith({ endpoint: 'https://studio.example', token: 'private-token' }));
  expect(file.arrayBuffer).toHaveBeenCalledTimes(1);
  expect(input.value).toBe('');
  expect(screen.queryByText('Remove token file')).toBeNull();
  expect(document.body.textContent).not.toContain('private-token');
});

it('rejects oversized credential files before reading', async () => {
  const file = tokenFile('x'.repeat(4098));
  const { submit, onconnect } = await selectedFile(file);
  await submit();
  expect((await screen.findByRole('alert')).textContent).toContain('4,097 bytes');
  expect(file.arrayBuffer).not.toHaveBeenCalled();
  expect(onconnect).not.toHaveBeenCalled();
});

it.each(['private-token\nsecond', '', new Uint8Array([0xff])])('rejects invalid files without submitting or echoing private data', async (content) => {
  const { submit, onconnect } = await selectedFile(tokenFile(content));
  await submit();
  await screen.findByRole('alert');
  expect(onconnect).not.toHaveBeenCalled();
  expect(document.body.textContent).not.toContain('private-token');
  expect(screen.queryByText('Remove token file')).toBeNull();
});

it('discards the file read when the connection form closes before submission', async () => {
  const file = tokenFile('private-token');
  let release!: () => void;
  file.arrayBuffer.mockReturnValueOnce(new Promise((resolve) => release = () => resolve(new TextEncoder().encode('private-token').buffer)));
  const { view, submit, onconnect } = await selectedFile(file);
  await submit();
  await view.unmount();
  release();
  await file.arrayBuffer.mock.results[0].value;
  expect(onconnect).not.toHaveBeenCalled();
});
