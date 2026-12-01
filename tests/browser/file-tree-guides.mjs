// Run with: PLAYWRIGHT_MODULE=/path/to/playwright/index.mjs CHROME_BIN=/path/to/chrome node --test tests/browser/file-tree-guides.mjs
// Checks the production file-tree, diff-marker and doc-image CSS against rendered geometry.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { launchBrowser } from './fixtures/launch-browser.mjs';

const html = readFileSync(new URL('../../discuss.html', import.meta.url), 'utf8');
// Load the whole stylesheet so selector suffixes cannot select the wrong rule,
// and the assertions exercise the production cascade rather than isolated rules.
const styles = [...html.matchAll(/<style\b[^>]*>([\s\S]*?)<\/style>/g)].map(match => match[1]).join('\n');
assert.ok(styles.length > 0, 'production stylesheet is present');

test('folder guides track summaries and diff markers remain visible in the gutter', async () => {
const browser = await launchBrowser();
try {
  const page = await browser.newPage();
  await page.setContent(`<style>:root { --line: #000; --left-gutter: 44px; } body { margin: 0; } ${styles}</style>
    <body class="diff-file multi-file">
    <div class="workspace" id="workspace"><div class="workspace-grid" id="workspace-grid">
    <nav class="file-sidebar" id="file-sidebar"><div class="file-folder-children">
      <details class="file-folder"><summary>First folder</summary></details>
      <details class="file-folder" open>
        <summary id="last-summary">Last folder</summary>
        <div class="file-folder-children"><div class="file-item">Nested file</div></div>
      </details>
    </div></nav>
      <div class="pane-left" id="pane-left"><section id="doc-content">
        <div class="pre-wrap" id="diff-wrapper">
          <pre><code>diff line</code></pre><span class="thread-marker kind-user" id="marker">1</span>
        </div>
      </section></div>
      <div id="divider"></div><div class="pane-right"></div>
    </div></div>
    </body>`);

  const initial = await page.locator('#last-summary').evaluate(summary => ({
    rowHeight: summary.getBoundingClientRect().height,
    guideHeight: parseFloat(getComputedStyle(summary, '::before').height),
  }));
  assert.ok(initial.guideHeight > 0, 'the last-folder guide is rendered');
  assert.ok(Math.abs(initial.guideHeight - initial.rowHeight / 2) < 1, `guide follows half of the summary: ${JSON.stringify(initial)}`);

  const scaled = await page.locator('#last-summary').evaluate(summary => {
    summary.style.fontSize = '24px';
    summary.style.lineHeight = '1.2';
    summary.style.paddingBlock = '12px';
    return {
      rowHeight: summary.getBoundingClientRect().height,
      guideHeight: parseFloat(getComputedStyle(summary, '::before').height),
    };
  });
  assert.ok(scaled.rowHeight > initial.rowHeight, 'font scaling grows the folder summary');
  assert.ok(Math.abs(scaled.guideHeight - scaled.rowHeight / 2) < 1, `guide follows the scaled summary: ${JSON.stringify(scaled)}`);

  const markerVisibleOutsideWrapper = await page.evaluate(() => {
    const wrapper = document.getElementById('diff-wrapper');
    const marker = document.getElementById('marker');
    const box = wrapper.getBoundingClientRect();
    const mark = marker.getBoundingClientRect();
    const x = mark.left + mark.width / 2;
    const y = mark.top + mark.height / 2;
    return {
      overflow: getComputedStyle(wrapper).overflow,
      panePadding: parseFloat(getComputedStyle(document.getElementById('pane-left')).paddingRight),
      extendsOutside: mark.left >= box.right,
      hitTested: document.elementFromPoint(x, y) === marker,
    };
  });
  assert.equal(markerVisibleOutsideWrapper.overflow, 'visible');
  assert.ok(markerVisibleOutsideWrapper.panePadding > 0, 'production pane gutter padding applies');
  assert.ok(markerVisibleOutsideWrapper.extendsOutside, 'gutter marker extends beyond the diff wrapper');
  assert.ok(markerVisibleOutsideWrapper.hitTested, `gutter marker is not clipped: ${JSON.stringify(markerVisibleOutsideWrapper)}`);
  await page.evaluate(() => document.body.classList.add('files-collapsed'));
  const collapsedGuides = await page.locator('.file-folder-children > *').evaluateAll(children =>
    children.every(child => getComputedStyle(child, '::before').display === 'none')
  );
  assert.ok(collapsedGuides, 'collapsed sidebar hides direct-child guides');
  assert.equal(await page.locator('#last-summary').evaluate(summary =>
    getComputedStyle(summary).display), 'none', 'collapsed sidebar hides summaries and their guides');
} finally {
  await browser.close();
}
});

const svgImage = (width, height) => `data:image/svg+xml,${encodeURIComponent(
  `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}"><rect width="100%" height="100%" fill="#38a"/></svg>`
)}`;

test('markdown images fit the doc column without changing image review geometry', async () => {
const browser = await launchBrowser();
try {
  const page = await browser.newPage();
  const wide = svgImage(2400, 600);
  const small = svgImage(100, 50);
  await page.setContent(`<style>:root { --left-gutter: 44px; } body { margin: 0; } ${styles}</style>
    <body>
    <div class="workspace" id="workspace"><div class="workspace-grid" id="workspace-grid">
      <div class="pane-left" id="pane-left"><section id="doc-content">
        <p><img data-case="top" data-wide src="${wide}" alt="wide"></p>
        <p>Inline <img data-case="small" src="${small}" alt="small"> text.</p>
        <ul><li><ul><li><img data-case="nested-list" data-wide src="${wide}" alt="wide"></li></ul></li></ul>
        <blockquote><p><img data-case="blockquote" data-wide src="${wide}" alt="wide"></p></blockquote>
        <p><a href="#x"><img data-case="link" data-wide src="${wide}" alt="wide"></a></p>
        <div class="table-wrap"><div class="table-scroll"><table>
          <thead><tr><th>Chart</th></tr></thead>
          <tbody><tr><td><img data-case="table" data-wide src="${wide}" alt="wide"></td></tr></tbody>
        </table></div></div>
      </section></div>
      <div id="divider"></div><div class="pane-right"></div>
    </div></div>
    </body>`);
  await page.waitForFunction(() => [...document.images].every(image => image.complete && image.naturalWidth > 0));

  const measure = () => page.evaluate(() => {
    const doc = document.getElementById('doc-content');
    const docBox = doc.getBoundingClientRect();
    return {
      docWidth: doc.clientWidth,
      docRight: docBox.right,
      docOverflow: doc.scrollWidth - doc.clientWidth,
      images: [...doc.querySelectorAll('img')].map(image => {
        const box = image.getBoundingClientRect();
        const container = image.closest('td, li, blockquote, p').getBoundingClientRect();
        return {
          name: image.dataset.case,
          wide: image.hasAttribute('data-wide'),
          width: box.width,
          height: box.height,
          right: box.right,
          containerRight: container.right,
          naturalWidth: image.naturalWidth,
          naturalHeight: image.naturalHeight,
        };
      }),
    };
  });

  for (const viewport of [{ width: 1280, height: 900 }, { width: 700, height: 900 }]) {
    await page.setViewportSize(viewport);
    const result = await measure();
    const label = `${viewport.width}px: ${JSON.stringify(result)}`;
    assert.ok(result.docOverflow <= 0, `doc column has no horizontal overflow at ${label}`);
    for (const image of result.images) {
      assert.ok(image.width <= result.docWidth + 0.5, `${image.name} fits the column width at ${label}`);
      assert.ok(image.right <= result.docRight + 0.5, `${image.name} stays inside the column at ${label}`);
      assert.ok(image.right <= image.containerRight + 0.5, `${image.name} stays inside its container at ${label}`);
      const expectedHeight = image.width * image.naturalHeight / image.naturalWidth;
      assert.ok(Math.abs(image.height - expectedHeight) <= 1, `${image.name} keeps its aspect ratio at ${label}`);
      if (image.wide) {
        assert.ok(image.width < image.naturalWidth, `${image.name} shrinks at ${label}`);
      } else {
        assert.equal(image.width, image.naturalWidth, `${image.name} keeps its natural width at ${label}`);
      }
    }
  }

  // Image review keeps its own sizing, and the pin layer still covers exactly the image.
  await page.evaluate(src => {
    document.getElementById('doc-content').innerHTML =
      `<div class="image-review"><img src="${src}" alt="review"><div class="pin-layer"></div></div>` +
      `<p><img id="markdown-image" src="${src}" alt="markdown"></p>`;
  }, wide);
  await page.waitForFunction(() => [...document.images].every(image => image.complete && image.naturalWidth > 0));
  const ownership = await page.evaluate(() => {
    // The rules that set max-width on doc images; only the .image-review rule may match the review image.
    const rules = [...document.styleSheets].flatMap(sheet => [...sheet.cssRules])
      .filter(rule => rule.selectorText && rule.selectorText.includes('#doc-content') &&
        rule.selectorText.includes('img') && rule.style.maxWidth);
    const owners = image => rules.filter(rule => image.matches(rule.selectorText)).map(rule => rule.selectorText);
    return {
      review: owners(document.querySelector('.image-review img')),
      markdown: owners(document.getElementById('markdown-image')),
    };
  });
  assert.deepEqual(ownership.review, ['#doc-content .image-review img'], `only the image review rule sizes review images: ${JSON.stringify(ownership)}`);
  assert.equal(ownership.markdown.length, 1, `exactly one rule sizes markdown images: ${JSON.stringify(ownership)}`);
  const review = await page.evaluate(() => {
    const doc = document.getElementById('doc-content');
    const image = doc.querySelector('.image-review img').getBoundingClientRect();
    const layer = doc.querySelector('.pin-layer').getBoundingClientRect();
    return { docWidth: doc.clientWidth, image: image.toJSON(), layer: layer.toJSON() };
  });
  assert.ok(review.image.width <= review.docWidth + 0.5, `review image fits: ${JSON.stringify(review)}`);
  for (const key of ['left', 'top', 'width', 'height']) {
    assert.ok(Math.abs(review.image[key] - review.layer[key]) < 0.5, `pin layer ${key} matches image: ${JSON.stringify(review)}`);
  }
} finally {
  await browser.close();
}
});
