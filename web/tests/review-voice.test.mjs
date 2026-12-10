import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createServer } from 'vite';
import { launchBrowser } from '../../tests/browser/fixtures/launch-browser.mjs';
import { fakeVoiceRecorder } from '../../tests/browser/fixtures/fake-voice.mjs';

test('voice hold saves only after release; cancel, short clip and file switch do not create threads', async () => {
  const server = await createServer({ root: new URL('..', import.meta.url).pathname,
    server: { host: '127.0.0.1', port: 0 } });
  let browser;
  try {
    await server.listen();
    const base = server.resolvedUrls.local[0];
    browser = await launchBrowser();
    const page = await browser.newPage();
    page.on('pageerror', error => console.error('Voice fixture:', error));
    await page.addInitScript(fakeVoiceRecorder);
    await page.addInitScript(() => {
      window.__uploads = [];
      const realFetch = window.fetch.bind(window);
      window.fetch = async (url, options) => {
        if (url !== '/api/audio') return realFetch(url, options);
        window.__uploads.push(options);
        const index = window.__uploads.length;
        return { ok: true, json: async () => ({ audioId: `v-${index}.webm`, transcript: index === 1 ? 'Spoken feedback' : null }) };
      };
    });
    await page.route('**/voice-test', async route => route.fulfill({ contentType: 'text/html',
      body: await server.transformIndexHtml('/voice-test',
        '<html><head></head><body><div id="root"></div><script type="module" src="/tests/review-voice-fixture.tsx"></script></body></html>') }));
    await page.goto(`${base}voice-test`);
    const block = page.locator('[data-anchor]');
    const status = page.locator('output');
    const recording = status.getByText('Recording… release to save; Escape to cancel');
    await block.hover();
    for (const count of [1, 2]) {
      await page.keyboard.down('v');
      await recording.waitFor();
      await page.waitForTimeout(410); // MIN_MS measures time after the microphone starts.
      assert.equal(await page.evaluate(() => window.__uploads.length), count - 1);
      await page.keyboard.up('v');
      await status.getByText('Voice note saved').waitFor();
    }
    assert.deepEqual(await page.evaluate(() => window.__notes), ['permission', '1:v-1.webm:Spoken feedback', 'permission', '1:v-2.webm:🎤 Voice note (1s)']);
    assert.equal(await page.evaluate(() => window.__tracks.length), 2);
    await block.hover();
    await page.keyboard.down('v');
    await page.keyboard.press('Escape');
    await page.keyboard.up('v');
    assert.equal(await page.evaluate(() => window.__uploads.length), 2);
    await block.hover();
    await page.keyboard.down('v');
    await recording.waitFor();
    await page.keyboard.up('v');
    await status.getByText('Voice note too short').waitFor();
    assert.equal(await page.evaluate(() => window.__uploads.length), 2);
    await block.hover();
    await page.keyboard.down('v');
    await recording.waitFor(); // The short attempt must release the recorder for reuse.
    const stopped = await page.evaluate(() => window.__tracks.length);
    await page.evaluate(() => window.changeFile('b'));
    await page.waitForFunction(previous => window.__tracks.length === previous + 1, stopped);
    await page.keyboard.up('v');
    assert.equal(await page.evaluate(() => window.__uploads.length), 2);
  } finally {
    try { await browser?.close(); } finally { await server.close(); }
  }
});
