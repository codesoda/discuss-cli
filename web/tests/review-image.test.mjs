import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import { test } from 'node:test';
import ts from 'typescript';
import { launchBrowser } from '../../tests/browser/fixtures/launch-browser.mjs';

const source = (await readFile(new URL('../src/review-image.ts', import.meta.url), 'utf8'))
  .replace("import './review-image.css';", '');
const script = ts.transpileModule(source, { compilerOptions: {
  target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext,
} }).outputText;
const css = await readFile(new URL('../src/review-image.css', import.meta.url), 'utf8');

// The pure basis-point contract does not require a browser installation.
test('image geometry clamps and normalizes reversed region coordinates', async () => {
  const { imagePoint, imageRectangle } = await import(`data:text/javascript,${encodeURIComponent(script)}`);
  assert.deepEqual(imagePoint(-5, 250, { left: 100, top: 50, width: 200, height: 100 }), { xPct: 0, yPct: 10000 });
  assert.deepEqual(imagePoint(350, 140, { left: 100, top: 50, width: 200, height: 100 }), { xPct: 10000, yPct: 9000 });
  assert.deepEqual(imageRectangle({ xPct: 8000, yPct: 9000 }, { xPct: 2000, yPct: 3000 }),
    { xPct: 2000, yPct: 3000, xEndPct: 8000, yEndPct: 9000 });
});

test('stable pins, desktop and keyboard regions, and touch intent', {
  skip: !process.env.PLAYWRIGHT_MODULE || !process.env.CHROME_BIN ? 'Set PLAYWRIGHT_MODULE and CHROME_BIN for browser behavior' : false,
}, async () => {
  const server = createServer((request, response) => {
    if (request.url === '/image.js') response.writeHead(200, { 'content-type': 'text/javascript' }).end(script);
    else response.writeHead(200, { 'content-type': 'text/html' }).end(`<!doctype html><style>${css}</style>
      <main id="root"><div class="image-review" data-file-id="f-1"><img alt="source" src="/api/files/f-1/raw?v=abc">
      <div class="pin-layer"></div></div></main>`);
  });
  await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
  let browser;
  try {
    browser = await launchBrowser();
    const page = await browser.newPage({ viewport: { width: 900, height: 700 } });
    await page.goto(`http://127.0.0.1:${server.address().port}`);
    const result = await page.evaluate(async () => {
      const { imagePoint, imageRectangle, installImageReview } = await import('/image.js');
      const root = document.getElementById('root');
      const image = root.querySelector('img');
      const anchors = [];
      const opened = [];
      const handle = installImageReview(root, { onComment: anchor => anchors.push(anchor), onOpenThread: id => opened.push(id) });
      const originalImage = image;
      const src = image.getAttribute('src');
      const geometry = {
        left: imagePoint(-5, 250, { left: 100, top: 50, width: 200, height: 100 }),
        right: imagePoint(350, 140, { left: 100, top: 50, width: 200, height: 100 }),
        reverse: imageRectangle({ xPct: 8000, yPct: 9000 }, { xPct: 2000, yPct: 3000 }),
      };
      const thread = { id: 'thread-1', anchorStart: 1, imageAnchor: { xPct: 2000, yPct: 3000, xEndPct: 8000, yEndPct: 9000 } };
      handle.update([thread], undefined, undefined, false);
      const marker = root.querySelector('.image-pin-marker');
      marker.focus();
      handle.update([{ ...thread, anchorStart: 2 }], thread.id, undefined, false);
      const stable = marker === root.querySelector('.image-pin-marker') && document.activeElement === marker;
      marker.click();
      const jump = handle.jumpToThread('thread-1') && document.activeElement === marker;
      handle.update([], undefined, undefined, false);
      const removed = !root.querySelector('.image-pin-marker, .image-region');
      const rect = { left: 100, top: 100, width: 200, height: 100 };
      image.getBoundingClientRect = () => rect;
      const pointer = (kind, x, y, id = 11, type = 'mouse') => image.dispatchEvent(new PointerEvent(kind, {
        bubbles: true, pointerId: id, pointerType: type, isPrimary: true, button: 0, clientX: x, clientY: y,
      }));
      pointer('pointerdown', 120, 120, 12, 'touch');
      pointer('pointerup', 120, 120, 12, 'touch');
      const passiveTouch = anchors.length === 0;
      image.setPointerCapture = () => {};
      image.hasPointerCapture = () => false;
      root.querySelector('.review-image-actions button').click();
      pointer('pointerdown', 120, 120, 13, 'touch');
      pointer('pointerup', 120, 120, 13, 'touch');
      const touchPoint = anchors.at(-1);
      pointer('pointerdown', 120, 120);
      pointer('pointermove', 250, 180);
      pointer('pointerup', 250, 180);
      const mouseRegion = anchors.at(-1);
      image.focus();
      image.dispatchEvent(new KeyboardEvent('keydown', { key: 'r', bubbles: true }));
      image.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      image.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }));
      image.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', bubbles: true }));
      image.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      const keyboardRegion = anchors.at(-1);
      handle.update([], undefined, { xPct: 1000, yPct: 2000, xEndPct: 4000, yEndPct: 5000 }, false);
      const draft = !!root.querySelector('.image-region.preview');
      handle.update([], undefined, undefined, true);
      const complete = root.querySelector('.review-image-actions').hidden;
      handle.dispose();
      return { geometry, stable, opened, jump, removed, passiveTouch, touchPoint, mouseRegion,
        keyboardRegion, draft, complete, restored: image === originalImage && image.getAttribute('src') === src
          && !image.hasAttribute('tabindex') && !root.querySelector('.review-image-actions, .review-image-hint') };
    });
    assert.deepEqual(result.geometry, { left: { xPct: 0, yPct: 10000 }, right: { xPct: 10000, yPct: 9000 },
      reverse: { xPct: 2000, yPct: 3000, xEndPct: 8000, yEndPct: 9000 } });
    assert.equal(result.stable, true);
    assert.deepEqual(result.opened, ['thread-1']);
    assert.equal(result.jump, true);
    assert.equal(result.removed, true);
    assert.equal(result.passiveTouch, true);
    assert.deepEqual(result.touchPoint, { xPct: 1000, yPct: 2000 });
    assert.deepEqual(result.mouseRegion, { xPct: 1000, yPct: 2000, xEndPct: 7500, yEndPct: 8000 });
    assert.deepEqual(result.keyboardRegion, { xPct: 5000, yPct: 5000, xEndPct: 5100, yEndPct: 5100 });
    assert.equal(result.draft, true);
    assert.equal(result.complete, true);
    assert.equal(result.restored, true);
  } finally {
    try { await browser?.close(); } finally {
      await new Promise((resolve, reject) => server.close(error => error ? reject(error) : resolve()));
    }
  }
});
