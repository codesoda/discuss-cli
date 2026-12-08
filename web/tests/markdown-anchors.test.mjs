import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { test } from 'node:test';
import ts from 'typescript';
import { launchBrowser } from '../../tests/browser/fixtures/launch-browser.mjs';

const fixture = `<section id="doc-content">
  <h1 data-anchor-idx="1">Review <button data-discuss-decoration>1 comment</button></h1>
  <p data-anchor-idx="2">First <em>paragraph</em></p>
  <div class="table-wrap" data-anchor-idx="3"><table>
    <thead><tr data-anchor-idx="4"><th>Column</th></tr></thead>
    <tbody><tr data-anchor-idx="5"><td>Row value</td></tr></tbody>
  </table></div>
  <div class="pre-wrap" data-anchor-idx="6"><pre><code><span>one</span>\n<span>two</span>\n<span>three</span></code></pre></div>
</section><p id="outside">Outside the review text</p>`;

// Run the same TypeScript helpers used by the app, against real native Ranges.
// This test is independent of the React shell and its layout/selectors.
test('maps native Markdown selections and tokenized code to server anchors', async () => {
  const source = await readFile(new URL('../src/markdown-anchors.ts', import.meta.url), 'utf8');
  const { outputText } = ts.transpileModule(source, {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext },
  });
  const server = createServer((request, response) => {
    if (request.url === '/anchors.js') {
      response.writeHead(200, { 'content-type': 'text/javascript; charset=utf-8' }).end(outputText);
    } else {
      response.writeHead(200, { 'content-type': 'text/html; charset=utf-8' }).end(fixture);
    }
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  let browser;
  try {
    browser = await launchBrowser();
    const page = await browser.newPage();
    await page.goto(`http://127.0.0.1:${server.address().port}`);
    const selections = await page.evaluate(async () => {
      const { anchorBreadcrumb, anchorElement, anchorSnippet, selectedAnchorRange } = await import('/anchors.js');
      const root = document.querySelector('#doc-content');
      const paragraph = root.querySelector('em').firstChild;
      const header = root.querySelector('th').firstChild;
      const code = root.querySelector('code');
      const [one, two] = code.querySelectorAll('span');
      const read = (start, startOffset, end, endOffset) => {
        const selection = getSelection();
        selection.setBaseAndExtent(start, startOffset, end, endOffset);
        const result = selectedAnchorRange(root, selection);
        if (!result) return null;
        const { rect, ...anchors } = result;
        return { ...anchors, text: selection.toString(), hasGeometry: rect.width > 0 && rect.height > 0 };
      };
      return {
        reverse: read(header, 6, paragraph, 0),
        boundary: read(one.firstChild, 1, two.firstChild, 0),
        partial: read(one.firstChild, 1, two.firstChild, 1),
        outside: read(paragraph, 1, document.querySelector('#outside').firstChild, 5),
        collapsed: read(paragraph, 0, paragraph, 0),
        snippet: anchorSnippet(root, 1, 2),
        headerBreadcrumb: anchorBreadcrumb(root, anchorElement(root, 4)),
        rowBreadcrumb: anchorBreadcrumb(root, anchorElement(root, 5)),
      };
    });
    assert.deepEqual(selections.reverse, {
      startIdx: 2, endIdx: 4, lineRange: null, text: 'paragraph\n\nColumn', hasGeometry: true,
    });
    assert.deepEqual(selections.boundary, {
      startIdx: 6, endIdx: 6, lineRange: { start: 1, end: 1 }, text: 'ne\n', hasGeometry: true,
    });
    assert.deepEqual(selections.partial, {
      startIdx: 6, endIdx: 6, lineRange: { start: 1, end: 2 }, text: 'ne\nt', hasGeometry: true,
    });
    assert.equal(selections.outside, null);
    assert.equal(selections.collapsed, null);
    assert.equal(selections.snippet, 'Review / First paragraph');
    assert.equal(selections.headerBreadcrumb, 'Review › Table header');
    assert.equal(selections.rowBreadcrumb, 'Review › Table row 1');
  } finally {
    try {
      await browser?.close();
    } finally {
      await new Promise((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
    }
  }
});
