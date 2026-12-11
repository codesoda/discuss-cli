import assert from 'node:assert/strict';
import { test } from 'node:test';
import { shortElementLabel } from '../src/review-anchors.ts';

test('element label keeps only the clicked element and its text', () => {
  assert.equal(
    shortElementLabel('body > div.pg-grid (2) > section.pg-card (1) > div.step (4) “2 · After > skip 3”'),
    'div.step (4) “2 · After > skip 3”',
  );
  assert.equal(shortElementLabel('body > main > h1'), 'h1');
  assert.equal(shortElementLabel('', { tag: 'button', textDigest: 'Start trial' }), 'button “Start trial”');
});
