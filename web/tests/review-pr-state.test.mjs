import assert from 'node:assert/strict';
import { test } from 'node:test';
import { nextUnviewed, viewedForHead } from '../src/review-pr-state.ts';

const session = {
  phase: 'reviewing', url: 'https://example.invalid/pull/1',
  pr: { headSha: 'head-a' },
  files: [
    { key: 'a', fileId: 'a', path: 'z/a.rs' },
    { key: 'b', fileId: 'b', path: 'a/b.rs' },
    { key: 'c', fileId: 'c', path: 'a/c.rs' },
  ],
  viewedFiles: [{ fileId: 'b', viewedAt: '2026-01-01T00:00:00Z', headSha: 'head-a' }],
};

test('viewed records are scoped to the imported file and immutable head', () => {
  assert.equal(viewedForHead(session, 'b')?.viewedAt, '2026-01-01T00:00:00Z');
  assert.equal(viewedForHead(session, 'missing'), undefined);
  assert.equal(viewedForHead({ ...session, pr: { headSha: 'head-b' } }, 'b'), undefined);
  assert.equal(viewedForHead({ ...session, pr: undefined }, 'b'), undefined);
});

test('next file follows rendered order, not import order, and never wraps backwards', () => {
  const order = ['c', 'b', 'a'];
  assert.equal(nextUnviewed(order, 'c', session), 'a');
  assert.equal(nextUnviewed(order, 'a', session), null);
  assert.equal(nextUnviewed(order, 'missing', session), null);
  assert.equal(nextUnviewed(order, null, session), 'c');
});

test('next file ignores unknown IDs and stale viewed records', () => {
  assert.equal(nextUnviewed(['other', 'b', 'a'], 'other', session), 'a');
  assert.equal(nextUnviewed(['b'], null, { ...session, pr: { headSha: 'head-b' } }), 'b');
  assert.equal(nextUnviewed(['b'], null, { ...session, pr: undefined }), null);
});
