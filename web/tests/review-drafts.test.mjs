import assert from 'node:assert/strict';
import { afterEach, test } from 'node:test';
import { ReviewApiError } from '../src/review-api.ts';
import { createDraftQueue } from '../src/review-drafts.ts';

const first = { scope: 'newThread', fileId: 'f-1', anchorStart: 4, anchorEnd: 5 };
const second = { ...first, fileId: 'f-2' };
const reply = { scope: 'followup', threadId: 'u-1' };
const fetchBefore = globalThis.fetch;
afterEach(() => { globalThis.fetch = fetchBefore; });

function intercept() {
  const requests = [];
  globalThis.fetch = (path, init) => new Promise((resolve, reject) => {
    requests.push({ path, method: init.method, body: JSON.parse(init.body), accept: init.headers.Accept,
      reply: (body = '{}', status = 200) => resolve(new Response(body, { status })), reject });
  });
  return requests;
}
const flush = () => new Promise(resolve => setImmediate(resolve));

function requestShape({ path, method, body }) { return [path, method, body]; }

test('serializes save and clear for the same anchor but not for a different file', async () => {
  const requests = intercept();
  let reconciles = 0;
  const queue = createDraftQueue(() => reconciles++);
  const save = queue.write(first, ' Unsent draft ');
  const clear = queue.write(first, ' ');
  const other = queue.write(second, 'Independent');
  await flush();
  assert.deepEqual(requests.map(requestShape), [
    ['/api/drafts/new-thread', 'POST', { fileId: 'f-1', anchorStart: 4, anchorEnd: 5, text: ' Unsent draft ' }],
    ['/api/drafts/new-thread', 'POST', { fileId: 'f-2', anchorStart: 4, anchorEnd: 5, text: 'Independent' }],
  ]);
  assert.equal(requests[0].accept, 'application/json');
  assert.equal(queue.ignoreEvent(first, ' Unsent draft '), true);
  requests[0].reply(); requests[1].reply();
  await Promise.all([save, other]); await flush();
  assert.equal(queue.isDirty(first), true);
  assert.deepEqual(requestShape(requests[2]), ['/api/drafts/new-thread', 'DELETE', { fileId: 'f-1', anchorStart: 4, anchorEnd: 5 }]);
  assert.equal(queue.ignoreEvent(first, null), true);
  requests[2].reply(); await clear;
  assert.equal(queue.isDirty(first), false);
  assert.equal(queue.ignoreEvent(first, 'Different tab'), false);
  assert.equal(reconciles, 0);
});

test('preserves a failed draft and requests reconciliation after successful retry', async () => {
  const requests = intercept();
  let reconciles = 0;
  const queue = createDraftQueue(() => reconciles++);
  const save = queue.write(reply, 'Follow-up');
  const error = assert.rejects(save, err => err instanceof ReviewApiError && err.status === 404 &&
    err.code === 'unknown_thread' && err.message === 'The thread is unavailable');
  await flush();
  assert.deepEqual(requestShape(requests[0]), ['/api/drafts/followup', 'POST', { threadId: 'u-1', text: 'Follow-up' }]);
  requests[0].reply('{"error":{"code":"unknown_thread","message":"The thread is unavailable"}}', 404);
  await error;
  assert.equal(queue.isDirty(reply), true);
  assert.equal(queue.ignoreEvent(reply, null), true);
  const retry = queue.write(reply, 'Follow-up');
  await flush();
  assert.equal(queue.ignoreEvent(reply, 'Follow-up'), true);
  requests[1].reply(); await retry;
  assert.equal(queue.isDirty(reply), false);
  assert.equal(reconciles, 1);
});

test('a non-echo suppressed during a successful request asks for a fresh snapshot', async () => {
  const requests = intercept();
  let reconciles = 0;
  const queue = createDraftQueue(() => reconciles++);
  const save = queue.write(reply, 'One tab');
  await flush();
  assert.equal(queue.ignoreEvent(reply, 'Another tab'), true);
  assert.equal(queue.ignoreEvent(reply, 'One tab'), true);
  requests[0].reply(); await save;
  assert.equal(reconciles, 1);
});

test('a completed review lets an in-flight write settle without sending the backlog', async () => {
  const requests = intercept();
  let reconciles = 0;
  const queue = createDraftQueue(() => reconciles++);
  const save = queue.write(reply, 'Unsent');
  const clear = queue.write(reply, '');
  await flush();
  queue.ignoreEvent(reply, null);
  queue.stop();
  requests[0].reply();
  await Promise.all([save, clear, queue.write(reply, 'No more writes')]);
  assert.equal(requests.length, 1);
  assert.equal(queue.isDirty(reply), false);
  assert.equal(reconciles, 0);
});
