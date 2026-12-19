import assert from 'node:assert/strict';
import { afterEach, test } from 'node:test';
import { createReviewModel } from '../src/review-model.ts';

const original = { fetch: globalThis.fetch, WebSocket: globalThis.WebSocket, location: globalThis.location };
let sockets, requests;
class Socket {
  constructor() { sockets.push(this); }
  send(kind, payload = {}) { this.onmessage?.({ data: JSON.stringify({ kind, payload }) }); }
  close(code = 1000) { this.onclose?.({ code }); }
}
const tick = async () => { for (let i = 0; i < 12; i++) await Promise.resolve(); };
function deferred() {
  let resolve, reject;
  const promise = new Promise((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
function setup() {
  sockets = []; requests = [];
  globalThis.WebSocket = Socket;
  globalThis.location = { protocol: 'http:', host: 'localhost:1234' };
  globalThis.fetch = (path, options) => {
    const wait = deferred();
    requests.push({ path, options, ...wait });
    return wait.promise;
  };
}
function complete(request, body, status = 200) {
  request.resolve({ ok: status < 400, status, text: async () => JSON.stringify(body) });
}
const seed = () => ({ threads: [{ id: 'u-1', fileId: 'f-1', kind: 'user', anchorStart: 1,
  anchorEnd: 1, snippet: 'x', breadcrumb: '', text: 'question', createdAt: 'now' }],
  replies: {}, takes: {}, resolutions: {}, drafts: { newThread: {}, followup: {} },
  files: [{ id: 'f-1', path: 'doc.md', kind: 'markdown' }], reviewRevision: 0,
  sourceVersion: 0, sharedSession: true, voiceNotesEnabled: false });
function thread(id, revision) { return { ...seed().threads[0], id, reviewRevision: revision }; }
afterEach(() => Object.assign(globalThis, original));

test('stable store subscription and optimistic create/reply; own early echoes dedupe, failed rollback retains unrelated remote reply', async () => {
  setup(); const announcements = [];
  const model = createReviewModel(seed(), { onNewActivity: (kind, item) => announcements.push(`${kind}:${item.id}`) });
  const get = model.getSnapshot, subscribe = model.subscribe;
  let changes = 0; const unsubscribe = subscribe(() => changes++);
  model.start();
  const request = { fileId: 'f-1', anchorStart: 2, anchorEnd: 3, snippet: 'new', text: 'hello', sourceVersion: 0 };
  const created = model.createThread(request);
  assert.equal(get().threads.length, 2);
  sockets[0].send('thread.created', { ...thread('u-2', 1), anchorStart: 2, anchorEnd: 3, text: 'hello' });
  assert.deepEqual(get().threads.map(t => t.id), ['u-1', 'u-2']);
  complete(requests[0], { id: 'u-2', createdAt: 'now' });
  await created;
  assert.deepEqual(get().threads.map(t => t.id), ['u-1', 'u-2']);
  assert.deepEqual(announcements, []);
  const reply = model.reply('u-1', 'unsent');
  sockets[0].send('reply.added', { id: 'r-remote', threadId: 'u-1', text: 'other', createdAt: 'now', reviewRevision: 2 });
  assert.equal(get().replies['u-1'].length, 2);
  complete(requests[1], { error: { message: 'failed', code: 'offline' } }, 500);
  await assert.rejects(reply, /failed/);
  assert.deepEqual(get().replies['u-1'].map(r => r.id), ['r-remote']);
  assert.deepEqual(announcements, ['reply.added:r-remote']);
  assert.ok(changes > 3);
  unsubscribe(); model.stop();
});

test('a socket reply replaces its optimistic copy and a late response cannot resurrect a deleted thread', async () => {
  setup();
  const model = createReviewModel(seed());
  model.start();
  const reply = model.reply('u-1', 'Answer');
  const posted = { id: 'r-1', threadId: 'u-1', text: 'Answer', createdAt: 'now' };
  sockets[0].send('reply.added', { ...posted, reviewRevision: 1 });
  assert.deepEqual(model.getSnapshot().replies['u-1'].map(item => item.id), ['r-1']);
  complete(requests[0], posted);
  await reply;

  const request = { fileId: 'f-1', anchorStart: 2, anchorEnd: 2, snippet: 'new', text: 'Comment', sourceVersion: 0 };
  const adding = model.createThread(request);
  sockets[0].send('thread.created', { ...thread('u-2', 2), anchorStart: 2, anchorEnd: 2, text: 'Comment' });
  sockets[0].send('thread.deleted', { threadId: 'u-2', reviewRevision: 3 });
  complete(requests[1], { id: 'u-2', createdAt: 'now' });
  await adding;
  assert.deepEqual(model.getSnapshot().threads.map(item => item.id), ['u-1']);
  model.stop();
});

test('a late create response cannot revive its deleted ID when another viewer posted the same text', async () => {
  setup();
  const model = createReviewModel(seed());
  model.start();
  const adding = model.createThread({ fileId: 'f-1', anchorStart: 1, anchorEnd: 1,
    snippet: 'x', text: 'Same comment', sourceVersion: 0 });
  sockets[0].send('thread.created', { ...thread('u-2', 1), text: 'Same comment' });
  sockets[0].send('thread.created', { ...thread('u-3', 2), text: 'Same comment' });
  sockets[0].send('thread.deleted', { threadId: 'u-3', reviewRevision: 3 });
  complete(requests[0], { id: 'u-3', createdAt: 'now' });
  await adding;
  assert.deepEqual(model.getSnapshot().threads.map(item => item.id), ['u-1', 'u-2']);
  model.stop();
});

test('source update, take, activity and session close preserve data and notify observers once', async () => {
  setup(); const observed = [];
  const model = createReviewModel(seed(), { onSourceUpdated: source => observed.push(source.renderedHtml),
    onNewActivity: (kind, item) => observed.push(`${kind}:${item.id}`),
    onActivity: activity => observed.push(activity.status), onSessionEnded: () => observed.push('ended') });
  model.start();
  sockets[0].send('source.updated', { fileId: 'f-1', markdown: 'changed', renderedHtml: '<p>changed</p>',
    sourceVersion: 2, threadAnchors: [{ threadId: 'u-1', anchorStart: 4, anchorEnd: 5, orphaned: false }], orphanedThreadIds: [] });
  sockets[0].send('take.added', { id: 't-1', threadId: 'u-1', text: 'agent take', createdAt: 'now', reviewRevision: 1 });
  sockets[0].send('take.added', { id: 't-1', threadId: 'u-1', text: 'agent take', createdAt: 'now', reviewRevision: 1 });
  sockets[0].send('thread.activity', { threadId: 'u-1', status: 'thinking', expiresAt: 'later' });
  sockets[0].close(4410);
  assert.deepEqual(observed, ['<p>changed</p>', 'take.added:t-1', 'thinking', 'ended']);
  assert.equal(model.getSnapshot().threads[0].anchorStart, 4);
  assert.equal(model.getSnapshot().takes['u-1'].length, 1);
  assert.equal(model.getSnapshot().reviewComplete, true);
});

test('out-of-order source events apply independently to each file without lowering the session version', () => {
  setup();
  const initial = seed();
  initial.files.push({ id: 'f-2', path: 'second.md', kind: 'markdown' });
  const rendered = [];
  const model = createReviewModel(initial, { onSourceUpdated: source => rendered.push(source.renderedHtml) });
  model.start();
  function update(fileId, sourceVersion, renderedHtml) {
    sockets[0].send('source.updated', { fileId, sourceVersion, renderedHtml, markdown: 'Source', threadAnchors: [], orphanedThreadIds: [] });
  }
  update('f-2', 3, 'Second file, latest');
  update('f-1', 2, 'First file, latest');
  update('f-2', 1, 'Second file, stale');
  assert.deepEqual(rendered, ['Second file, latest', 'First file, latest']);
  assert.equal(model.getSnapshot().sourceVersion, 3);
  model.stop();
});

test('image creation uses coordinates and adopts the server-assigned pin number', async () => {
  setup();
  const initial = seed();
  initial.files.push({ id: 'f-2', path: 'image.png', kind: 'image' });
  const model = createReviewModel(initial);
  model.start();
  const imageAnchor = { xPct: 1700, yPct: 2300, xEndPct: 5500, yEndPct: 7300 };
  const request = { fileId: 'f-2', imageAnchor, snippet: '', text: 'Region', sourceVersion: 0 };
  const adding = model.createThread(request);
  assert.deepEqual(JSON.parse(requests[0].options.body), request);
  assert.equal(model.getSnapshot().threads.at(-1).anchorStart, 1);
  complete(requests[0], { id: 'u-9', anchorStart: 9, createdAt: 'now', imageAnchor });
  const created = await adding;
  assert.deepEqual([created.anchorStart, created.anchorEnd], [9, 9]);
  assert.deepEqual(created.imageAnchor, imageAnchor);
  assert.equal(created.breadcrumb, 'region 9 from 17%,23% to 55%,73%');
  model.stop();
});

test('prototype events preserve route-scoped detachment and newly added files across a stale snapshot', async () => {
  setup();
  const initial = seed();
  initial.sourceVersion = 8;
  initial.fileSourceVersions = { 'f-2': 4 };
  initial.files.push({ id: 'f-2', path: 'prototype.html', kind: 'html' });
  const existing = initial.threads[0];
  const element = { selector: '#save', outerHtml: '<button id="save">Save</button>', tag: 'button' };
  initial.threads.push({ ...existing, id: 'u-2', fileId: 'f-2', elementAnchor: { ...element, route: '/one' } });
  initial.threads.push({ ...existing, id: 'u-3', fileId: 'f-2', elementAnchor: { ...element, route: '/two' } });
  const updates = [];
  const model = createReviewModel(initial, { onSourceUpdated: event => updates.push(event.sourceVersion) });
  model.start();
  sockets[0].send('stream.sync', { reviewRevision: initial.reviewRevision });
  await tick();
  const stale = requests.find(request => request.path === '/api/state');
  const file = { id: 'f-3', path: 'added.html', kind: 'html' };
  sockets[0].send('file.added', { file });
  sockets[0].send('file.added', { file });
  assert.deepEqual(model.getSnapshot().files.map(item => item.id), ['f-1', 'f-2', 'f-3']);
  const source = { fileId: 'f-2', kind: 'html', sourceVersion: 6, renderedHtml: '<iframe></iframe>', threadAnchors: [], orphanedThreadIds: [] };
  sockets[0].send('source.updated', source);
  sockets[0].send('source.updated', { ...source, sourceVersion: 5 });
  assert.deepEqual(updates, [6]);
  assert.equal(model.getSnapshot().fileSourceVersions['f-2'], 6);
  assert.equal(model.getSnapshot().sourceVersion, 8);
  sockets[0].send('anchors.resolved', { fileId: 'f-2', route: '/one', detachedThreadIds: ['u-2'] });
  sockets[0].send('anchors.resolved', { fileId: 'f-2', route: '/two', detachedThreadIds: [] });
  complete(stale, initial);
  await tick();
  assert.deepEqual(model.getSnapshot().files.map(item => item.id), ['f-1', 'f-2', 'f-3']);
  assert.equal(model.getSnapshot().threads.find(thread => thread.id === 'u-2').orphaned, true);
  assert.equal(model.getSnapshot().threads.find(thread => thread.id === 'u-3').orphaned, false);
  model.stop();
});

test('shared PR import invalidates an in-flight loading snapshot and reconnect recovers missed viewed changes', async t => {
  setup();
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const loading = { ...seed(), files: [], threads: [], prSession: { phase: 'loading', files: [], viewedFiles: [] } };
  const model = createReviewModel(loading);
  model.start();
  sockets[0].send('stream.sync', { reviewRevision: 0 });
  await tick();
  sockets[0].send('pr.imported');
  complete(requests[0], loading);
  await tick();
  t.mock.timers.tick(1000);
  await tick();
  const imported = { ...seed(), prSession: { phase: 'reviewing', viewedFiles: [] } };
  complete(requests[1], imported);
  await tick();
  assert.equal(model.getSnapshot().prSession.phase, 'reviewing');
  assert.equal(model.getSnapshot().threads.length, 1);
  sockets[0].close(1006);
  t.mock.timers.tick(1000);
  sockets[1].send('stream.sync', {});
  await tick();
  complete(requests[2], { ...imported, prSession: { ...imported.prSession, viewedFiles: [{ fileId: 'f-1' }] } });
  await tick();
  assert.equal(model.getSnapshot().prSession.viewedFiles[0].fileId, 'f-1');
  model.stop();
});

test('unrevisioned viewed changes reconcile both ways and standard Done ends the PR without a final read', async () => {
  setup();
  const initial = { ...seed(), prSession: { phase: 'reviewing', viewedFiles: [] } };
  const model = createReviewModel(initial);
  model.start();
  sockets[0].send('pr.file.viewed', { fileId: 'f-1' });
  await tick();
  assert.equal(requests[0].path, '/api/state');
  complete(requests[0], { ...initial, prSession: { ...initial.prSession, viewedFiles: [{ fileId: 'f-1' }] } });
  await tick();
  assert.equal(model.getSnapshot().prSession.viewedFiles[0].fileId, 'f-1');
  sockets[0].send('pr.file.unviewed', { fileId: 'f-1' });
  await tick();
  complete(requests[1], initial);
  await tick();
  assert.deepEqual(model.getSnapshot().prSession.viewedFiles, []);
  sockets[0].send('session.done');
  await tick();
  assert.equal(requests.length, 2);
  assert.equal(model.getSnapshot().reviewComplete, true);
  model.stop();
});

test('dirty drafts survive stale snapshots and delayed echoes; failed latest write retains unsent text for retry', async () => {
  setup(); const model = createReviewModel(seed()); model.start();
  const target = { scope: 'newThread', fileId: 'f-1', anchorStart: 2, anchorEnd: 3 };
  const first = model.writeDraft(target, 'older');
  const second = model.writeDraft(target, '');
  await tick();
  assert.equal(model.getSnapshot().drafts.newThread['f-1|2-3'], undefined);
  sockets[0].send('stream.sync', { reviewRevision: 3 });
  await tick();
  complete(requests.find(r => r.path === '/api/state'), { ...seed(), reviewRevision: 3,
    drafts: { newThread: { 'f-1|2-3': { text: 'older', updatedAt: 'now' } }, followup: {} } });
  await tick();
  assert.equal(model.getSnapshot().drafts.newThread['f-1|2-3'], undefined);
  complete(requests.find(r => r.path === '/api/drafts/new-thread'), { text: 'older' });
  await first; await tick();
  const clear = requests.filter(r => r.path === '/api/drafts/new-thread')[1];
  sockets[0].send('draft.updated', { scope: 'newThread', fileId: 'f-1', anchorStart: 2, anchorEnd: 3,
    text: 'older', reviewRevision: 4 });
  complete(clear, { error: { message: 'offline' } }, 500);
  await assert.rejects(second, /offline/);
  assert.equal(model.getSnapshot().drafts.newThread['f-1|2-3'], undefined);
  const retry = model.writeDraft(target, 'new text');
  await tick(); complete(requests.filter(r => r.path === '/api/drafts/new-thread')[2], { text: 'new text' });
  await retry;
  assert.equal(model.getSnapshot().drafts.newThread['f-1|2-3'].text, 'new text');
  model.stop();
});

test('acknowledged typing keeps the local draft without re-reading the entire review', async () => {
  setup();
  const model = createReviewModel(seed());
  model.start();
  const target = { scope: 'followup', threadId: 'u-1' };
  const write = model.writeDraft(target, 'Typing');
  await tick();
  sockets[0].send('draft.updated', { ...target, reviewRevision: 1, text: 'Typing', updatedAt: 'now' });
  complete(requests[0], { text: 'Typing' });
  await write;
  assert.equal(model.getSnapshot().drafts.followup['u-1'].text, 'Typing');
  assert.deepEqual(requests.map(request => request.path), ['/api/drafts/followup']);
  sockets[0].send('draft.cleared', { ...target, reviewRevision: 2 });
  assert.equal(model.getSnapshot().drafts.followup['u-1'], undefined);
  model.stop();
});

test('a late resolve response cannot supersede a newer socket reopen', async () => {
  setup();
  const model = createReviewModel(seed());
  model.start();
  const resolving = model.setResolved('u-1', 'Local');
  const resolution = { decision: 'Local', resolvedAt: 'earlier', resolvedBy: 'user' };
  sockets[0].send('thread.resolved', { threadId: 'u-1', resolution, reviewRevision: 1 });
  sockets[0].send('thread.unresolved', { threadId: 'u-1', reviewRevision: 2 });
  assert.equal(model.getSnapshot().resolutions['u-1'], undefined);
  complete(requests[0], resolution);
  await resolving;
  assert.equal(model.getSnapshot().resolutions['u-1'], undefined);
  assert.ok(requests.some(request => request.path === '/api/state'));
  model.stop();
});

test('a late reopen response cannot clear a newer socket resolution', async () => {
  setup();
  const initial = seed();
  initial.resolutions['u-1'] = { decision: 'Old', resolvedAt: 'earlier', resolvedBy: 'user' };
  const model = createReviewModel(initial);
  model.start();
  const reopening = model.reopen('u-1');
  assert.equal(model.getSnapshot().resolutions['u-1'], undefined);
  sockets[0].send('thread.unresolved', { threadId: 'u-1', reviewRevision: 1 });
  const newest = { decision: 'Remote', resolvedAt: 'latest', resolvedBy: 'agent' };
  sockets[0].send('thread.resolved', { threadId: 'u-1', resolution: newest, reviewRevision: 2 });
  complete(requests[0], { ok: true });
  await reopening;
  assert.deepEqual(model.getSnapshot().resolutions['u-1'], newest);
  model.stop();
});

test('resolution failure only rolls back itself; Done sends no body or verdict shape and ends only on success', async () => {
  setup(); const model = createReviewModel(seed()); model.start();
  const resolving = model.setResolved('u-1', 'okay');
  assert.equal(model.getSnapshot().resolutions['u-1'].decision, 'okay');
  sockets[0].send('reply.added', { id: 'r-1', threadId: 'u-1', text: 'reply', createdAt: 'now', reviewRevision: 1 });
  complete(requests[0], { error: { message: 'not found' } }, 404);
  await assert.rejects(resolving);
  assert.equal(model.getSnapshot().resolutions['u-1'], undefined);
  assert.equal(model.getSnapshot().replies['u-1'].length, 1);
  const failed = model.finish({ optionId: 'yes', feedback: 'good' });
  const firstDone = requests.find(r => r.path === '/api/done');
  assert.deepEqual(JSON.parse(firstDone.options.body), { verdict: { optionId: 'yes', feedback: 'good' } });
  complete(firstDone, { error: { message: 'retry' } }, 500);
  await assert.rejects(failed);
  assert.equal(model.getSnapshot().reviewComplete, undefined);
  const done = model.finish();
  const lastDone = requests.filter(r => r.path === '/api/done')[1];
  assert.equal(lastDone.options.body, undefined);
  complete(lastDone, { ok: true }); await done;
  assert.equal(model.getSnapshot().reviewComplete, true);
});
