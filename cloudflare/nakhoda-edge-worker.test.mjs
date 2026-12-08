import { readFile } from 'node:fs/promises';
import assert from 'node:assert/strict';
import { test } from 'node:test';

test('safe reads fail over; writes are sent once', async (t) => {
  const src = await readFile(new URL('./nakhoda-edge-worker.js', import.meta.url), 'utf8');
  const { default: worker } = await import('data:text/javascript;base64,' + Buffer.from(src).toString('base64'));
  const calls = [];
  t.mock.method(globalThis, 'fetch', async (input) => {
    const host = new URL(input instanceof Request ? input.url : input).hostname;
    calls.push(host);
    if (host === 'control.example.test') return Response.json({ nodes: [
      { id: 'west', tunnel_host: 'west.example.test', load_score: 0.1 },
      { id: 'east', tunnel_host: 'east.example.test', load_score: 0.8 },
    ] });
    if (host === 'west.example.test') return new Response('temporarily unavailable', { status: 503 });
    if (host === 'east.example.test') return new Response('ok');
    throw new Error('Unexpected host in fixture');
  });
  const env = {
    CONTROL_ORIGIN: 'https://control.example.test',
    WORKER_ROUTE_SECRET: 'worker-fixture', CF_EDGE_SECRET: 'edge-fixture',
    POP_HOST_ALLOWLIST: 'west.example.test,east.example.test',
  };
  const url = 'https://edge.example.test/app';
  const read = await worker.fetch(new Request(url), env);
  assert.equal(read.status, 200);
  assert.deepEqual(calls, ['control.example.test', 'west.example.test', 'east.example.test']);
  calls.length = 0;
  const write = await worker.fetch(new Request(url, {
    method: 'POST', headers: { 'idempotency-key': 'fixture-request' },
  }), env);
  assert.equal(write.status, 503);
  assert.deepEqual(calls, ['west.example.test']);
});
