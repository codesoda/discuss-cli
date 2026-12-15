// Keep the CI entry point while enforcing the discussion-only PR contract.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createReviewModel } from '../src/review-model.ts';

for (const demo of [true, false]) {
  test(`${demo ? 'offline demo' : 'shared'} PR finishes with one ordinary Done and no GitHub preparation`, async t => {
    const request = t.mock.method(globalThis, 'fetch', async () => new Response('{}'));
    const model = createReviewModel({
      files: [], threads: [], replies: {}, takes: {}, resolutions: {}, drafts: { newThread: {}, followup: {} },
      reviewRevision: 0, sourceVersion: 0, sharedSession: !demo,
      prSession: { phase: 'reviewing', demo, files: [], viewedFiles: [] },
    });
    await model.finish();
    assert.equal(request.mock.callCount(), 1);
    const [path, options] = request.mock.calls[0].arguments;
    assert.equal(path, '/api/done');
    assert.equal(options.method, 'POST');
    assert.equal(options.body, undefined);
    assert.equal(model.getSnapshot().reviewComplete, true);
  });
}
