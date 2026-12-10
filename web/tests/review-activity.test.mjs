import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { test } from 'node:test';
import ts from 'typescript';

const source = await readFile(new URL('../src/review-activity.tsx', import.meta.url), 'utf8');
const pure = source.slice(source.indexOf('const REPLY_WAIT_MS'), source.indexOf('/** Mount once per session.'));
const script = ts.transpileModule(pure, { compilerOptions: {
  target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext,
} }).outputText;
const { deriveReviewActivity } = await import(`data:text/javascript,${encodeURIComponent(script)}`);
const at = Date.parse('2026-01-01T12:00:00Z');
const time = offset => new Date(at + offset).toISOString();
const user = { id: 'u1', kind: 'user', createdAt: time(0) };
const agent = { id: 'a1', kind: 'agent', createdAt: time(0) };
const state = (replies = [], takes = [], resolutions = {}, threads = [user, agent]) => ({
  threads, replies: { u1: replies }, takes: { u1: takes }, resolutions,
});
const project = (snapshot, statuses = [], activity = {}, now = at + 1000, complete = false, local = true) =>
  deriveReviewActivity(snapshot, statuses, activity, now, complete, local);

test('unanswered user comments become stale, but a take stops waiting and a later reply restarts it', () => {
  const initial = project(state());
  assert.equal(initial.threads.u1.label, 'Waiting for agent…');
  assert.deepEqual(initial.header, ['Waiting for agent…']);
  assert.equal(initial.threads.a1, undefined);
  assert.equal(project(state(), [], {}, at + 300001).threads.u1.label, 'No reply yet');
  const take = { id: 't1', threadId: 'u1', createdAt: time(2000) };
  assert.equal(project(state([], [take]), [], {}, at + 3000).threads.u1, undefined);
  const reply = { id: 'r1', threadId: 'u1', createdAt: time(4000) };
  assert.equal(project(state([reply], [take]), [], {}, at + 5000).threads.u1.label, 'Waiting for agent…');
});

test('server activity lease overrides pending, expires exactly, and clears on take, resolution, deletion and finish', () => {
  const activity = { u1: { status: 'thinking', expiresAt: at + 120000 } };
  assert.equal(project(state(), [], activity).threads.u1.label, 'Agent thinking…');
  assert.equal(project(state(), [], activity).header[0], 'Agent thinking…');
  assert.equal(project(state(), [], activity, at + 120000).threads.u1.label, 'Waiting for agent…');
  const take = { id: 't1', threadId: 'u1', createdAt: time(2000) };
  assert.equal(project(state([], [take]), [], activity, at + 3000).threads.u1, undefined);
  assert.equal(project(state([], [], { u1: { decision: 'resolved' } }), [], activity).threads.u1, undefined);
  assert.equal(project(state([], [], {}, [agent]), [], activity).threads.u1, undefined);
  assert.deepEqual(project(state(), [], activity, at + 3000, true).header, []);
});

test('local status labels override pending, expire after ten minutes, and never appear in shared mode', () => {
  const statuses = [{ id: 'job', label: 'Searching files', threadId: 'u1', startedAt: time(0) }];
  assert.equal(project(state(), statuses).threads.u1.label, 'Searching files');
  assert.deepEqual(project(state(), statuses).header, ['Searching files']);
  assert.equal(project(state(), statuses, {}, at + 600000).threads.u1.label, 'No reply yet');
  assert.deepEqual(project(state(), statuses, {}, at + 1000, false, false).header, ['Waiting for agent…']);
  const take = { id: 't1', threadId: 'u1', createdAt: time(2000) };
  assert.deepEqual(project(state([], [take]), statuses, {}, at + 3000).header, []);
});
