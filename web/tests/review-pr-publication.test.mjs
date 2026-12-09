import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import ts from 'typescript';

// Evaluate the actual pure exported helpers without loading JSX, CSS, or a browser.
const source = readFileSync(new URL('../src/review-pr-publication.tsx', import.meta.url), 'utf8');
const parsed = ts.createSourceFile('review-pr-publication.tsx', source, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
function helper(name) {
  const declaration = parsed.statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === name);
  assert.ok(declaration, `${name} must be exported`);
  const output = ts.transpileModule(declaration.getText(parsed).replace(/^export /, ''), { compilerOptions: { target: ts.ScriptTarget.ES2022 } }).outputText;
  return new Function(`${output}; return ${name};`)();
}
const destinationDescription = helper('destinationDescription');
const draftUpdate = helper('draftUpdate');

test('immutable destination labels distinguish inline target, existing reply and omitted item', () => {
  assert.deepEqual(destinationDescription({ kind: 'newInlineComment', path: 'src/<unsafe>.rs', line: 19, side: 'right' }, false),
    { label: 'New review comment', context: 'src/<unsafe>.rs · RIGHT line 19' });
  assert.deepEqual(destinationDescription({ kind: 'existingReviewThread', rootCommentId: 123 }, true),
    { label: 'Demo target: existing review thread', context: 'Synthetic root comment #123' });
  assert.deepEqual(destinationDescription({ kind: 'none', reason: 'anchor is orphaned' }, false),
    { label: 'Will not publish', context: 'anchor is orphaned' });
});

test('draft update transmits every item and only editable fields, never destinations', () => {
  const draft = { draftId: 'd1', revision: 4, action: 'requestChanges', summary: '<script>text</script>',
    items: [{ id: 'reply:t1', include: true, text: 'Keep', destination: { kind: 'existingReviewThread', rootCommentId: 9 } },
      { id: 'local:t2', include: false, text: 'Omitted', destination: { kind: 'none', reason: 'orphaned' } }] };
  assert.deepEqual(draftUpdate(draft), { draftId: 'd1', revision: 4, action: 'requestChanges', summary: '<script>text</script>',
    items: [{ itemId: 'reply:t1', include: true, text: 'Keep' }, { itemId: 'local:t2', include: false, text: 'Omitted' }] });
  assert.equal(draft.items[0].destination.rootCommentId, 9);
});

test('confirm and publish remain separate and exact preview is rendered as escaped React text', () => {
  assert.match(source, /reviewJson<Confirmation>\('\/api\/pr\/confirm', 'POST'/);
  assert.match(source, /reviewJson\('\/api\/pr\/publish', 'POST', \{ draftId: confirmation\.draftId, revision: confirmation\.revision, digest: confirmation\.digest \}/);
  assert.match(source, /<pre[^>]*>\{confirmation\.previewGfm\}<\/pre>/);
  assert.doesNotMatch(source, /dangerouslySetInnerHTML/);
});

test('publish acknowledgment cannot unlock the dialog, and unknown outcomes block retry', () => {
  const publish = parsed.statements.find(node => ts.isFunctionDeclaration(node) && node.name?.text === 'useReviewPrPublication');
  assert.ok(publish);
  const code = publish.getText(parsed);
  const request = code.indexOf("await reviewJson('/api/pr/publish'");
  const catchBlock = code.indexOf('} catch (cause)', request);
  assert.ok(request > 0 && catchBlock > request);
  assert.doesNotMatch(code.slice(request, catchBlock), /setBusy\(false\)|setPhase\('editing'\)|setPhase\('failed'\)/);
  assert.match(code, /confirmation && !unknown && <Button[\s\S]*?Retry exact publication<\/Button>/);
  assert.match(code, /phase === 'publishing' && <p>/);
});
