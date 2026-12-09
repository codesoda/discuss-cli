import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { test } from 'node:test';
import ts from 'typescript';
import { launchBrowser } from '../../tests/browser/fixtures/launch-browser.mjs';

// src/diff.rs emits one h3, optional metadata paragraph, and a separate
// stamped pre-wrap for each hunk; src/render.rs stamps these indices.
const fixture = `<div class="review-document"><section id="doc-content">
<h3 data-anchor-idx="1"><code>path/example.rs</code></h3>
<p data-anchor-idx="2">+2 −1 · new file</p>
<div class="pre-wrap" data-anchor-idx="3"><pre><code class="language-diff-rust">@@ -1 +1,2 @@\n-old\n+new\n+more</code></pre></div>
<div class="pre-wrap" data-anchor-idx="4"><pre><code class="language-diff-rust">@@ -8 +9 @@\n context</code></pre></div>
<h3 data-anchor-idx="5"><code>second.rs</code></h3>
<p data-anchor-idx="6">binary file changed</p>
</section></div>`;

test('heading helper recognizes only decorated file headings', async () => {
  const source = await readFile(new URL('../src/review-diff.ts', import.meta.url), 'utf8');
  const { outputText } = ts.transpileModule(source, {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext },
  });
  const { isDiffFileHeading } = await import(`data:text/javascript,${encodeURIComponent(outputText)}`);
  assert.equal(isDiffFileHeading({ matches: selector => selector === 'h3[data-anchor-idx].review-diff-file-heading' }), true);
  assert.equal(isDiffFileHeading({ matches: () => false }), false);
});

test('diff decoration preserves server anchors and separate hunks', async () => {
  const source = await readFile(new URL('../src/review-diff.ts', import.meta.url), 'utf8');
  const css = await readFile(new URL('../src/review-diff.css', import.meta.url), 'utf8');
  const { outputText } = ts.transpileModule(source, {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext },
  });
  const server = createServer((request, response) => {
    if (request.url === '/diff.js') response.writeHead(200, { 'content-type': 'text/javascript' }).end(outputText);
    else if (request.url === '/diff.css') response.writeHead(200, { 'content-type': 'text/css' }).end(css);
    else response.writeHead(200, { 'content-type': 'text/html; charset=utf-8' }).end(`<link rel="stylesheet" href="/diff.css">${fixture}`);
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  let browser;
  try {
    browser = await launchBrowser();
    const page = await browser.newPage();
    await page.goto(`http://127.0.0.1:${server.address().port}`);
    const result = await page.evaluate(async () => {
      const { prepareReviewDiff, isDiffFileHeading } = await import('/diff.js');
      const root = document.querySelector('#doc-content');
      const originalAnchors = [...root.querySelectorAll('[data-anchor-idx]')].map(node => [node.tagName, node.dataset.anchorIdx]);
      prepareReviewDiff(root);
      prepareReviewDiff(root);
      const headings = [...root.querySelectorAll('h3')];
      const hunks = [...root.querySelectorAll('.review-diff-hunk')];
      return {
        originalAnchors,
        currentAnchors: [...root.querySelectorAll('[data-anchor-idx]')].map(node => [node.tagName, node.dataset.anchorIdx]),
        headings: headings.map(heading => ({ file: isDiffFileHeading(heading), stats: heading.querySelector('.review-diff-stats')?.textContent,
          count: heading.querySelectorAll('.review-diff-stats').length })),
        ordinary: isDiffFileHeading(root.querySelector('p')),
        hunkIndices: hunks.map(hunk => hunk.dataset.anchorIdx),
        metadata: [...root.querySelectorAll('p')].map(p => p.textContent),
        metadataHidden: getComputedStyle(root.querySelector('.review-diff-metadata')).display === 'none',
        overflow: getComputedStyle(hunks[0]).overflowX,
        preOverflow: getComputedStyle(hunks[0].querySelector('pre')).overflowX,
      };
    });
    assert.deepEqual(result.currentAnchors, result.originalAnchors);
    assert.deepEqual(result.headings, [
      { file: true, stats: '+2−1new file', count: 1 },
      { file: true, stats: 'binary file changed', count: 1 },
    ]);
    assert.equal(result.ordinary, false);
    assert.deepEqual(result.hunkIndices, ['3', '4']);
    assert.deepEqual(result.metadata, ['+2 −1 · new file', 'binary file changed']);
    assert.equal(result.metadataHidden, true);
    assert.equal(result.overflow, 'visible');
    assert.equal(result.preOverflow, 'auto');
  } finally {
    try { await browser?.close(); }
    finally { await new Promise((resolve, reject) => server.close(error => error ? reject(error) : resolve())); }
  }
});
