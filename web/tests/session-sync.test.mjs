import assert from 'node:assert/strict';
import { afterEach, test } from 'node:test';
import { createSessionSync, REVIEW_EVENT_KINDS } from '../src/session-sync.ts';

const original = { WebSocket: globalThis.WebSocket, location: globalThis.location,
  setTimeout: globalThis.setTimeout, clearTimeout: globalThis.clearTimeout };
let sockets, timers, clock;
class StubSocket {
  constructor(url) { this.url = url; sockets.push(this); }
  open() { this.onopen?.(); }
  send(kind, payload = {}) { this.onmessage?.({ data: JSON.stringify({ kind, payload }) }); }
  disconnect(code = 1006) { this.onclose?.({ code }); }
  close() { this.closed = true; }
}
function setup() {
  sockets = []; timers = new Map(); clock = 0;
  globalThis.WebSocket = StubSocket;
  globalThis.location = { protocol: 'https:', host: 'localhost:1234' };
  let id = 0;
  globalThis.setTimeout = (fn, delay) => { timers.set(++id, { at: clock + delay, fn }); return id; };
  globalThis.clearTimeout = key => { timers.delete(key); };
}
function advance(ms) {
  const until = clock + ms;
  while (true) {
    const due = [...timers].filter(([, timer]) => timer.at <= until).sort((a, b) => a[1].at - b[1].at)[0];
    if (!due) break;
    clock = due[1].at;
    timers.delete(due[0]);
    due[1].fn();
  }
  clock = until;
}
const tick = async () => { for (let i = 0; i < 8; i++) await Promise.resolve(); };
function deferred() {
  let resolve, reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
function harness(fetchSnapshot, initialRevision = 0) {
  const observed = [];
  const sync = createSessionSync({ initialRevision, fetchSnapshot,
    adoptSnapshot: snapshot => observed.push(['snapshot', snapshot.reviewRevision]),
    applyEvent: (kind, payload) => observed.push([kind, payload.reviewRevision]),
    onSessionEnded: () => observed.push(['ended']),
    onConnected: () => observed.push(['connected']),
  });
  sync.start();
  return { sync, observed };
}
afterEach(() => {
  Object.assign(globalThis, original);
});

test('explicit review kinds and seed/subscription gap reconcile', async () => {
  setup();
  assert.deepEqual([...REVIEW_EVENT_KINDS], ['thread.created', 'thread.deleted', 'thread.resolved',
    'thread.unresolved', 'reply.added', 'take.added', 'draft.updated', 'draft.cleared']);
  let reads = 0;
  const { sync, observed } = harness(async () => { reads++; return { reviewRevision: 3 }; }, 1);
  sync.start();
  assert.equal(sockets[0].url, 'wss://localhost:1234/api/ws');
  sockets[0].open();
  sockets[0].send('stream.sync', { reviewRevision: 3 });
  await tick();
  assert.equal(reads, 1);
  assert.deepEqual(observed, [['connected'], ['snapshot', 3]]);
  sync.stop();
});

test('buffers review events during fetch, drops duplicates and pre-snapshot events, dispatches non-review immediately', async () => {
  setup();
  const pending = deferred();
  const { sync, observed } = harness(() => pending.promise, 2);
  sockets[0].send('thread.created', { reviewRevision: 2 });
  sockets[0].send('stream.sync', { reviewRevision: 5 });
  await tick();
  sockets[0].send('thread.created', { reviewRevision: 3 });
  sockets[0].send('source.updated', {});
  sockets[0].send('draft.updated', { reviewRevision: 6 });
  pending.resolve({ reviewRevision: 5 });
  await tick();
  sockets[0].send('draft.updated', { reviewRevision: 6 });
  assert.deepEqual(observed, [['source.updated', undefined], ['snapshot', 5], ['draft.updated', 6]]);
  sync.stop();
});

test('mutation invalidates an in-flight read and defers the next read until release', async () => {
  setup();
  const old = deferred();
  let reads = 0;
  const { sync, observed } = harness(() => ++reads === 1 ? old.promise : Promise.resolve({ reviewRevision: 4 }));
  sockets[0].send('stream.sync', { reviewRevision: 4 });
  await tick();
  const release = sync.beginMutation();
  old.resolve({ reviewRevision: 4 });
  await tick();
  assert.equal(reads, 1);
  assert.deepEqual(observed, []);
  release(); release();
  advance(1000);
  await tick();
  assert.equal(reads, 2);
  assert.deepEqual(observed, [['snapshot', 4]]);
  sync.stop();
});

test('disconnect doubles reconnect delay, open resets it, terminal close stops', () => {
  setup();
  const { sync, observed } = harness(async () => ({ reviewRevision: 0 }));
  sockets[0].disconnect();
  advance(999); assert.equal(sockets.length, 1);
  advance(1); assert.equal(sockets.length, 2);
  sockets[1].disconnect();
  advance(1999); assert.equal(sockets.length, 2);
  advance(1); assert.equal(sockets.length, 3);
  sockets[2].open();
  sockets[2].disconnect();
  advance(1000); assert.equal(sockets.length, 4);
  sockets[3].disconnect(4410);
  advance(60000);
  assert.equal(sockets.length, 4);
  assert.deepEqual(observed, [['connected'], ['ended']]);
  sync.stop();
});

test('stop cancels scheduled work and ignores stale fetch and socket messages', async () => {
  setup();
  const pending = deferred();
  const { sync, observed } = harness(() => pending.promise);
  const socket = sockets[0];
  socket.send('stream.sync', { reviewRevision: 2 });
  await tick();
  const message = socket.onmessage;
  sync.stop(); sync.stop();
  pending.resolve({ reviewRevision: 2 });
  message({ data: JSON.stringify({ kind: 'source.updated', payload: {} }) });
  await tick();
  advance(60000);
  assert.deepEqual(observed, []);
  assert.equal(sockets.length, 1);
  assert.equal(socket.closed, true);
});

test('stopping before a queued reconciliation prevents the request', async () => {
  setup();
  let reads = 0;
  const { sync } = harness(async () => { reads++; return { reviewRevision: 1 }; });
  sockets[0].send('stream.sync', { reviewRevision: 1 });
  sync.stop();
  await tick();
  assert.equal(reads, 0);
});

test('failed and stale reads retry on a bounded timer instead of spinning', async () => {
  setup();
  let reads = 0;
  const { sync, observed } = harness(() => {
    reads++;
    if (reads === 1) return Promise.reject(new Error('offline'));
    return Promise.resolve({ reviewRevision: reads === 2 ? 1 : 3 });
  });
  sockets[0].send('stream.sync', { reviewRevision: 3 });
  await tick();
  assert.equal(reads, 1);
  advance(999); await tick(); assert.equal(reads, 1);
  advance(1); await tick(); assert.equal(reads, 2);
  assert.deepEqual(observed, [['snapshot', 1]]);
  advance(999); await tick(); assert.equal(reads, 2);
  advance(1); await tick(); assert.equal(reads, 3);
  assert.deepEqual(observed, [['snapshot', 1], ['snapshot', 3]]);
  advance(60000); await tick(); assert.equal(reads, 3);
  sync.stop();
});

test('new sync invalidates old snapshot and queued newer events survive reconciliation', async () => {
  setup();
  const first = deferred();
  let reads = 0;
  const { sync, observed } = harness(() => ++reads === 1 ? first.promise : Promise.resolve({ reviewRevision: 5 }));
  sockets[0].send('stream.sync', { reviewRevision: 3 });
  await tick();
  sockets[0].send('stream.sync', { reviewRevision: 5 });
  sockets[0].send('reply.added', { reviewRevision: 6 });
  first.resolve({ reviewRevision: 3 });
  await tick();
  advance(1000); await tick();
  assert.deepEqual(observed, [['reply.added', 6]]);
  assert.equal(reads, 2);
  sync.stop();
});
