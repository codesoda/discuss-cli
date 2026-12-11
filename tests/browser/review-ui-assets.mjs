// Run with: cargo build && node --test tests/browser/review-ui-assets.mjs
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { copyFile, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { test } from 'node:test';
import { launchBrowser } from './fixtures/launch-browser.mjs';
import { fakeVoiceRecorder } from './fixtures/fake-voice.mjs';

const source = `# Bundled review assets

\`\`\`rust
fn main() { println!("hello"); }
\`\`\`

\`\`\`py
print("hello")
\`\`\`

\`\`\`diff-typescript
-const answer: number = 41;
+const answer: number = 42;
\`\`\`

\`\`\`bash
if true; then
  printf '%s\\n' 'works offline'
fi
\`\`\`

\`\`\`mermaid
flowchart LR
  A[Read] --> B[Review]
\`\`\`
`;

async function readyUrl(child) {
  let stderr = '';
  child.stderr.setEncoding('utf8');
  child.stderr.on('data', chunk => { stderr += chunk; });
  const lines = createInterface({ input: child.stdout });
  let timer;
  try {
    return await new Promise((resolve, reject) => {
      timer = setTimeout(() => reject(new Error(`Review did not start: ${stderr}`)), 10000);
      child.once('error', reject);
      lines.once('close', () => reject(new Error(`Review process closed before readiness: ${stderr}`)));
      lines.on('line', line => {
        const event = JSON.parse(line);
        if (event.kind === 'session.started') resolve(event.payload.url);
      });
    });
  } finally {
    clearTimeout(timer);
    lines.close();
  }
}

async function withReview(documents, flags, run, { config, saveSource = false } = {}) {
  const temporary = await mkdtemp(path.join(os.tmpdir(), 'discuss-ui-assets-'));
  let browser, child, exited;
  try {
    const name = process.platform === 'win32' ? 'discuss.exe' : 'discuss';
    const binary = path.join(temporary, name);
    await copyFile(process.env.DISCUSS_BIN || path.resolve(import.meta.dirname, '../../target/debug', name), binary);
    if (config) await writeFile(path.join(temporary, 'discuss.config.toml'), config);
    const inputs = await Promise.all(Object.entries(documents).map(async ([filename, text]) => {
      const input = path.join(temporary, filename);
      await writeFile(input, text);
      return input;
    }));
    child = spawn(binary, ['--no-open', '--no-share', ...(saveSource ? [] : ['--no-save']), ...flags, ...inputs], {
      cwd: temporary,
      env: { ...process.env, HOME: temporary, XDG_CONFIG_HOME: temporary, PATH: '' },
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    exited = once(child, 'close');
    exited.catch(() => {});
    const url = new URL(await readyUrl(child));
    assert.equal(url.pathname, '/');
    assert.equal(url.search, '');
    assert.match(await (await fetch(url)).text(), /<div id="root"/);
    browser = await launchBrowser();
    await run(browser, url, temporary);
  } finally {
    try {
      await browser?.close();
    } finally {
      if (child && child.exitCode === null && child.signalCode === null) child.kill();
      await exited?.catch(() => {});
      await rm(temporary, { recursive: true, force: true });
    }
  }
}

test('a copied binary serves bundled highlighting and Mermaid without external requests', async () => {
  await withReview({ 'bundle.md': source }, [], async (browser, url) => {
    const context = await browser.newContext();
    const external = [];
    await context.route('**/*', route => {
      const request = new URL(route.request().url());
      if (request.origin === url.origin) return route.continue();
      external.push(request.href);
      return route.abort();
    });
    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', error => errors.push(error.message));
    const response = await page.goto(url.href);
    assert.equal(response.status(), 200);
    const document = page.locator('#doc-content');
    await document.getByRole('heading', { name: 'Bundled review assets' }).waitFor();
    await document.locator('code.language-rust .token.keyword').first().waitFor();
    await document.locator('code.language-py .token.string').first().waitFor();
    await document.locator('code.language-diff-typescript .token.inserted-sign').waitFor();
    await document.locator('code.language-bash .token.keyword').first().waitFor();
    await document.locator('pre[data-mermaid="rendered"] svg').waitFor();
    assert.equal(await document.locator('pre[data-mermaid] .line-numbers-rows').count(), 0);
    assert.equal(await document.locator('code.language-rust .line-numbers-rows').count(), 1);
    assert.deepEqual(external, []);
    assert.deepEqual(errors, []);
  });
});

test('the packaged Mermaid renderer draws architecture, mindmap, and ELK without a network fallback', async () => {
  const markdown = `# Offline diagrams

\`\`\`mermaid
architecture-beta
  group api(cloud)[API]
  service db(database)[Database] in api
  service gateway(server)[Gateway] in api
  db:L -- R:gateway
\`\`\`

\`\`\`mermaid
mindmap
  root((Review plan))
    Draft feedback
\`\`\`

\`\`\`mermaid
---
config:
  layout: elk
---
flowchart LR
  A[ELK start] --> B[ELK finish]
\`\`\`
`;
  await withReview({ 'offline-diagrams.md': markdown }, [], async (browser, url) => {
    const page = await browser.newPage();
    const offOrigin = [];
    const scripts = [];
    const errors = [];
    const fallbacks = [];
    // Mermaid's default log level hides warnings. Expose them in the test so a
    // valid SVG from Dagre cannot pass as a successful ELK render.
    await page.addInitScript(() => {
      let renderer;
      Object.defineProperty(window, 'mermaid', {
        configurable: true,
        get: () => renderer,
        set(value) {
          const initialize = value.initialize;
          value.initialize = options => {
            window.__mermaidWarningLevelSet = true;
            return initialize({ ...options, logLevel: 'warn' });
          };
          renderer = value;
        },
      });
    });
    page.on('console', message => {
      const text = message.text();
      if (/layout algorithm .* is not registered|falling back to dagre/i.test(text)) fallbacks.push(text);
    });
    page.on('pageerror', error => errors.push(error.message));
    await page.route('**/*', route => {
      const request = route.request();
      const target = new URL(request.url());
      if (target.origin !== url.origin) {
        offOrigin.push(target.href);
        return route.abort();
      }
      if (request.resourceType() === 'script') scripts.push(target.pathname);
      return route.continue();
    });
    await page.goto(url.href);
    const diagrams = page.locator('#doc-content pre[data-mermaid="rendered"] > svg');
    await diagrams.filter({ hasText: 'Database' }).waitFor();
    await diagrams.filter({ hasText: 'Review plan' }).waitFor();
    const elk = diagrams.filter({ hasText: 'ELK finish' });
    await elk.waitFor();
    assert.equal(await page.evaluate(() => window.__mermaidWarningLevelSet), true);
    assert.equal(await elk.getAttribute('data-layout-fallback'), null);
    assert.deepEqual(fallbacks, [], 'Mermaid must use the requested layout rather than fall back');
    assert.equal(await diagrams.count(), 3);
    assert.deepEqual(scripts, ['/assets/mermaid.min.js']);
    assert.deepEqual(offOrigin, []);
    assert.deepEqual(errors, []);
  });
});

test('the packaged Mermaid renderer loads only when a diagram appears and is reused', async () => {
  const initial = '# Plain Markdown\n';
  const diagram = '# Diagrams\n\n```mermaid\nsequenceDiagram\n  Alice->>Bob: Review this\n```\n\n```mermaid\nflowchart LR\n  A[Read] --> B[Review]\n```\n';
  await withReview({ 'plain.md': initial, 'diagrams.md': diagram }, [], async (browser, url) => {
    const page = await browser.newPage();
    const assets = [];
    await page.route('**/*', route => {
      const request = new URL(route.request().url());
      if (request.origin !== url.origin) return route.abort();
      if (request.pathname === '/assets/mermaid.min.js') assets.push(request.pathname);
      return route.continue();
    });
    await page.goto(url.href, { waitUntil: 'load' });
    await page.getByRole('heading', { name: 'Plain Markdown' }).waitFor();
    assert.deepEqual(assets, [], 'plain reviews do not load Mermaid even when another file has diagrams');
    const files = page.getByRole('navigation', { name: 'Files' });
    const diagrams = files.getByRole('button', { name: /diagrams\.md/ });
    const svgs = page.locator('#doc-content pre[data-mermaid="rendered"] svg');
    for (let i = 0; i < 2; i++) {
      await diagrams.click();
      await svgs.filter({ hasText: 'Review this' }).waitFor();
      await svgs.filter({ hasText: 'Read' }).waitFor();
      assert.equal(await svgs.count(), 2);
      assert.deepEqual(assets, ['/assets/mermaid.min.js']);
      await files.getByRole('button', { name: /plain\.md/ }).click();
      await page.getByRole('heading', { name: 'Plain Markdown' }).waitFor();
    }
  });
});

test('desktop document outline and anchored composer retain the original layout in both themes', async () => {
  const body = '# Reading fixture\n\nFirst paragraph.\n\n## Rotate with a draft\n\nA paragraph to comment on.\n';
  await withReview({ 'notes.md': body, 'checklist.md': '# Checklist\n' }, [], async (browser, url) => {
    for (const colorScheme of ['light', 'dark']) {
      const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, colorScheme, reducedMotion: 'reduce' });
      await page.goto(url.href);
      const colors = await page.evaluate(() => {
        const style = selector => getComputedStyle(document.querySelector(selector));
        const pane = style('.review-layout');
        return [
          ['heading', style('#doc-content h1').color, pane.backgroundColor],
          ['body', style('#doc-content p').color, pane.backgroundColor],
          ['sidebar label', style('.review-files-header h2').color, style('.review-files-pane').backgroundColor],
          ['mode icon', style('[aria-label="Mode: Comment"]').color, pane.backgroundColor],
          ['finish', style('#finish-review').color, style('#finish-review').backgroundColor],
        ];
      });
      const luminance = color => color.match(/[\d.]+/g).slice(0, 3).map(Number).map(channel => channel / 255)
        .map(channel => channel <= .04045 ? channel / 12.92 : ((channel + .055) / 1.055) ** 2.4)
        .reduce((sum, channel, i) => sum + channel * [.2126, .7152, .0722][i], 0);
      for (const [label, ink, background] of colors) {
        const [low, high] = [luminance(ink), luminance(background)].sort((a, b) => a - b);
        assert.ok((high + .05) / (low + .05) >= 4.5, `${label} contrast in ${colorScheme}: ${ink} on ${background}`);
      }
      const outline = page.getByRole('navigation', { name: 'Document outline' });
      await outline.getByRole('button', { name: 'Rotate with a draft', exact: true }).waitFor();
      const mode = page.getByRole('button', { name: 'Mode: Comment' });
      await mode.hover();
      const rewriteItem = page.getByRole('menuitem', { name: 'Request rewrite…' });
      await rewriteItem.hover();
      await page.keyboard.press('Escape');
      await rewriteItem.waitFor({ state: 'hidden' });
      await page.waitForFunction(() => document.activeElement?.getAttribute('aria-label') === 'Mode: Comment');
      await mode.press('Enter');
      await rewriteItem.click();
      const rewrite = page.getByRole('dialog', { name: 'Request rewrite' });
      await rewrite.waitFor();
      await rewrite.getByRole('button', { name: 'Cancel' }).click();
      await rewrite.waitFor({ state: 'hidden' });
      await page.getByRole('button', { name: 'Comment on block 4' }).press('Enter');
      const input = page.getByRole('textbox', { name: 'New comment' });
      await input.waitFor();
      const draft = page.locator('.review-compose-form');
      const anchor = page.locator('.review-anchor-draft');
      assert.equal(await page.getByText('Click on an element to comment.', { exact: true }).count(), 0);
      const bubble = anchor.getByRole('button', { name: 'Comment on block 4' });
      assert.equal((await bubble.textContent()).trim(), '');
      assert.equal(await bubble.locator('.review-comment-dots').evaluate(dots => getComputedStyle(dots).display), 'inline');
      assert.equal((await input.boundingBox()).height, 60);
      assert.equal(await page.getByRole('button', { name: 'More options' }).count(), 0);
      assert.equal(await page.getByRole('button', { name: 'Settings', exact: true }).count(), 1);
      const [card, block] = await Promise.all([draft.boundingBox(), anchor.boundingBox()]);
      assert.ok(card.x > block.x + block.width, 'desktop composer stays in the right pane');
      assert.equal(1440 - card.x - card.width, 24, 'legacy pane inset');
      assert.ok(Math.abs(card.y - block.y) <= 3, `desktop composer aligns with the anchor: ${card.y} vs ${block.y}`);
      if (process.env.DISCUSS_VISUAL_DIR) {
        await mkdir(process.env.DISCUSS_VISUAL_DIR, { recursive: true });
        await page.screenshot({ path: path.join(process.env.DISCUSS_VISUAL_DIR, `preview-desktop-composer-${colorScheme}.png`) });
      }
      await input.fill('Draft kept while rotating');
      await page.setViewportSize({ width: 390, height: 844 });
      assert.equal(await input.inputValue(), 'Draft kept while rotating');
      assert.equal(await page.evaluate(() => getComputedStyle(document.querySelector('.review-composer')).position), 'fixed');
      if (process.env.DISCUSS_VISUAL_DIR) {
        await page.screenshot({ path: path.join(process.env.DISCUSS_VISUAL_DIR, `preview-phone-composer-${colorScheme}.png`) });
      }
      await page.close();
    }
  });
});

test('Files slides in from the left and leaves the dimmed document visible', async () => {
  await withReview({ 'one.md': '# First file\n\nReadable document.\n', 'two.md': '# Second file\n' }, [], async (browser, url) => {
    const page = await browser.newPage({ viewport: { width: 320, height: 844 }, hasTouch: true, isMobile: true, reducedMotion: 'reduce' });
    await page.goto(url.href);
    const files = page.getByRole('button', { name: 'Files', exact: true });
    const drawer = page.getByRole('dialog', { name: 'Files', exact: true });
    for (const width of [320, 390, 768]) {
      await page.setViewportSize({ width, height: 844 });
      await files.tap();
      await drawer.waitFor();
      assert.equal(await drawer.locator('.review-tree-path').count(), 0, 'unique names need no path subtitle');
      const rect = await drawer.boundingBox();
      assert.ok(rect.x >= -1 && rect.x <= 16 && width - rect.x - rect.width >= 63, JSON.stringify(rect));
      const backdrop = page.locator('.review-files-portal [data-slot="sheet-backdrop"]');
      assert.equal(await backdrop.evaluate(node => getComputedStyle(node).backgroundColor), 'rgba(0, 0, 0, 0.26)');
      await page.waitForFunction(() => {
        const layer = document.querySelector('.review-files-portal [data-slot="sheet-backdrop"]');
        return layer && Number(getComputedStyle(layer).opacity) >= .95;
      });
      if (width === 390 && process.env.DISCUSS_VISUAL_DIR) {
        await mkdir(process.env.DISCUSS_VISUAL_DIR, { recursive: true });
        await page.screenshot({ path: path.join(process.env.DISCUSS_VISUAL_DIR, 'preview-phone-files.png') });
      }
      if (width === 768) await page.keyboard.press('Escape');
      else await page.touchscreen.tap(width - 20, 260);
      await drawer.waitFor({ state: 'hidden' });
      await page.waitForFunction(() => document.activeElement?.getAttribute('aria-label') === 'Files');
      assert.equal(await files.getAttribute('aria-expanded'), 'false');
      await page.getByRole('heading', { name: /First file/ }).waitFor();
      assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), width);
    }
    await files.tap();
    await drawer.getByRole('button', { name: /two\.md/ }).tap();
    await drawer.waitFor({ state: 'hidden' });
    await page.getByRole('heading', { name: /Second file/ }).waitFor();
    const threads = page.getByRole('button', { name: 'Threads', exact: true });
    await page.setViewportSize({ width: 390, height: 844 });
    await threads.tap();
    const threadDrawer = page.getByRole('dialog', { name: 'Threads', exact: true });
    const threadBounds = await threadDrawer.boundingBox();
    assert.ok(threadBounds.x >= 30 && threadBounds.x + threadBounds.width <= 391, JSON.stringify(threadBounds));
    await page.touchscreen.tap(14, 260);
    await threadDrawer.waitFor({ state: 'hidden' });
    await page.waitForFunction(() => document.activeElement?.getAttribute('aria-label') === 'Threads');
    const settings = page.getByRole('button', { name: 'Settings', exact: true });
    await settings.tap();
    const dialog = page.getByRole('dialog', { name: 'Settings', exact: true });
    await dialog.getByRole('combobox', { name: 'Theme' }).waitFor();
    await dialog.getByRole('button', { name: 'Close settings' }).tap();
    await dialog.waitFor({ state: 'hidden' });
    assert.equal(await page.getByRole('button', { name: 'More options' }).count(), 0);
  });
});

test('Download file follows the selected file and downloads current bytes before Done', async () => {
  const markdown = '# Download fixture\n\nThe disk version.\n';
  const image = await readFile(new URL('../../assets/demo/mockup.png', import.meta.url));
  const changed = '# Download fixture\n\nUpdated in memory.\n';
  await withReview({ 'notes.md': markdown, 'mockup.png': image }, [], async (browser, url) => {
    const page = await browser.newPage({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true, acceptDownloads: true });
    page.setDefaultTimeout(8000);
    const connected = page.waitForResponse(response => new URL(response.url()).pathname === '/api/state');
    await page.goto(url.href);
    await connected;
    const link = page.getByRole('link', { name: 'Download file', exact: true });
    async function checkDownload(filename, data) {
      const [download] = await Promise.all([page.waitForEvent('download'), link.click()]);
      assert.equal(download.suggestedFilename(), filename);
      assert.deepEqual(await readFile(await download.path()), Buffer.from(data));
      assert.equal(new URL(page.url()).pathname, '/');
    }
    await checkDownload('notes.md', markdown);
    const settings = await fetch(new URL('/api/proposals/hold', url), {
      method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ hold: false }),
    });
    assert.equal(settings.status, 200);
    const update = await fetch(new URL('/api/source', url), {
      method: 'POST', headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ fileId: 'f-1', markdown: changed, threadAnchors: [] }),
    });
    assert.equal(update.status, 200);
    await page.locator('#doc-content p').filter({ hasText: 'Updated in memory.' }).waitFor();
    await checkDownload('notes.md', changed);
    await page.getByRole('button', { name: 'Files', exact: true }).click();
    await page.getByRole('navigation', { name: 'Files' }).getByRole('button', { name: /mockup\.png/ }).click();
    await checkDownload('mockup.png', image);
    await page.getByRole('button', { name: 'Done', exact: true }).click();
    await page.getByText('Review complete', { exact: true }).waitFor();
    assert.equal(await link.count(), 0);
  });
});

test('thread summary jumps across files and reveals the selected thread', async () => {
  await withReview({ 'one.md': '# First file\n\nFirst anchor.\n', 'two.md': '# Second file\n\nSecond anchor.\n' }, [], async (browser, url) => {
    const add = async (fileId, snippet) => {
      const response = await fetch(new URL('/api/threads', url), {
        method: 'POST', headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ fileId, anchorStart: 2, anchorEnd: 2, snippet, text: snippet }),
      });
      assert.equal(response.status, 200);
      return (await response.json()).id;
    };
    await add('f-1', 'Earlier thread');
    for (let n = 0; n < 20; n++) await add('f-2', `Filler thread ${n}`);
    const target = await add('f-2', 'Far thread on the second file');
    const page = await browser.newPage({ viewport: { width: 1440, height: 620 } });
    await page.goto(url.href);
    await page.getByRole('button', { name: /0 of 22 resolved/ }).click();
    await page.getByRole('menuitem', { name: /Far thread on the second file/ }).click();
    await page.getByRole('heading', { name: /Second file/ }).waitFor();
    const heading = page.getByRole('button', { name: /#2 Far thread on the second file/ });
    await heading.waitFor();
    assert.equal(await heading.getAttribute('aria-expanded'), 'true');
    await page.waitForFunction(() => {
      const button = document.activeElement;
      if (!button?.textContent.includes('Far thread on the second file')) return false;
      const { top, bottom } = button.getBoundingClientRect();
      return top >= 0 && bottom <= innerHeight;
    });
    await page.getByRole('button', { name: 'Previous thread' }).click();
    await page.getByRole('button', { name: /#2 Filler thread 19/ }).waitFor();
    assert.equal(await page.getByRole('button', { name: /#2 Filler thread 19/ }).getAttribute('aria-expanded'), 'true');
    await page.setViewportSize({ width: 390, height: 844 });
    await page.getByRole('combobox', { name: 'Jump to thread' }).selectOption(target);
    await heading.waitFor();
    assert.equal(await heading.getAttribute('aria-expanded'), 'true');
  });
});

test('agent status hydrates, shows thread activity and clears it when a take arrives', async () => {
  await withReview({ 'notes.md': '# Activity fixture\n\nA block to review.\n' }, [], async (browser, url) => {
    const post = async (route, body) => {
      const response = await fetch(new URL(route, url), {
        method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body),
      });
      assert.equal(response.status, 200);
      return response.json();
    };
    const { id } = await post('/api/threads', { fileId: 'f-1', anchorStart: 2, anchorEnd: 2, snippet: 'A block to review.', text: 'Review question' });
    await post('/api/agent/status', { label: 'Checking the review fixture', threadId: id });
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, reducedMotion: 'reduce' });
    await page.goto(url.href);
    const header = page.getByRole('status', { name: 'Agent status' });
    await header.getByText('Checking the review fixture', { exact: true }).waitFor();
    await page.getByRole('region', { name: 'Review threads' }).getByRole('button', { name: /#2 A block to review/ }).click();
    const panel = page.getByRole('region', { name: 'Review threads' });
    await post(`/api/threads/${id}/activity`, { status: 'thinking' });
    const indicator = panel.getByRole('status', { name: 'Agent thinking…' });
    await indicator.waitFor();
    assert.equal(await indicator.locator('.review-activity-dots span').first().evaluate(dot => getComputedStyle(dot).animationName), 'none');
    await post(`/api/threads/${id}/takes`, { text: 'The fixture is ready.' });
    await panel.getByText('The fixture is ready.', { exact: true }).waitFor();
    await indicator.waitFor({ state: 'hidden' });
    await header.waitFor({ state: 'hidden' });
  });
});

test('the desktop version badge shows release notes and copies without running an update', async () => {
  await withReview({ 'notes.md': '# Release fixture\n' }, [], async (browser, url) => {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    const writes = [];
    page.on('request', request => { if (request.method() !== 'GET') writes.push(new URL(request.url()).pathname); });
    await page.addInitScript(() => {
      Object.defineProperty(navigator, 'clipboard', { value: { writeText: async text => { window.__copied = text; } } });
    });
    await page.route('**/api/version', route => route.fulfill({ json: { current: '1.0', latest: '2.0', updateAvailable: true,
      releases: [{ version: '2.0', notes: 'Example notes <strong>remain text</strong>' }] } }));
    await page.goto(url.href);
    await page.getByText('v1.0 — update available (v2.0)', { exact: true }).click();
    await page.getByRole('heading', { name: 'What’s new since v1.0' }).waitFor();
    await page.getByText('Example notes <strong>remain text</strong>', { exact: true }).waitFor();
    await page.getByRole('button', { name: /Copy.*discuss update/ }).click();
    await page.getByRole('button', { name: 'Copied ✓' }).waitFor();
    assert.equal(await page.evaluate(() => window.__copied), 'discuss update -y');
    assert.deepEqual(writes, []);
  });
});

test('a voice note uploads to the local review and keeps its transcript and playback reference', async () => {
  const transcript = 'Spoken feedback from the test transcription command';
  const command = [process.execPath, '-e', `process.stdout.write(${JSON.stringify(transcript)})`];
  await withReview({ 'notes.md': '# Voice note fixture\n\nA block to review.\n' }, [], async (browser, url) => {
    const page = await browser.newPage();
    await page.addInitScript(fakeVoiceRecorder);
    await page.goto(url.href);
    await page.locator('#doc-content p').hover();
    await page.keyboard.down('v');
    await page.getByText('Recording… release to save; Escape to cancel').waitFor();
    await page.waitForTimeout(410);
    await page.keyboard.up('v');
    await page.getByText(transcript, { exact: true }).waitFor();
    const state = await (await fetch(new URL('/api/state', url))).json();
    const [thread] = state.threads;
    assert.equal(thread.text, transcript);
    assert.deepEqual([thread.anchorStart, thread.anchorEnd], [2, 2]);
    const src = await page.locator('audio[aria-label="Voice note"]').getAttribute('src');
    assert.equal(src, `/api/audio/${thread.audioId}`);
    const audio = await fetch(new URL(src, url));
    assert.equal(audio.headers.get('content-type'), 'audio/webm');
    assert.equal(await audio.text(), 'voice');
  }, { config: `transcription_command = ${JSON.stringify(command)}\n` });
});

test('Markdown review at phone and desktop widths: files, anchored comment, take and verdict', async () => {
  const wide = 'const long_value = '.padEnd(260, 'a');
  const table = `| ${'ExampleColumn | '.repeat(10)}\n| ${'--- | '.repeat(10)}\n| ${'LongUndividedValue | '.repeat(10)}`;
  const notes = `# First file\n\nRollout checks and notes.\n\n\`\`\`javascript\n${wide}\n\`\`\`\n\n${table}\n`;
  await withReview({ 'notes.md': notes, 'checklist.md': '# Release checklist\n\nCheck the installed binary.\n' },
    ['--verdict-options', 'accept:Accept:positive|revise:Request changes:negative!'], async (browser, url) => {
      for (const width of [320, 390, 768, 1440]) {
        const context = await browser.newContext({ viewport: { width, height: 800 }, hasTouch: width < 768, isMobile: width < 768 });
        try {
          const page = await context.newPage();
          await page.goto(url.href);
          await page.getByRole('heading', { name: 'First file' }).waitFor();
          await page.getByRole('button', { name: width < 1024 ? 'Done' : 'Finish review…', exact: true }).waitFor();
          assert.deepEqual(await page.evaluate(() => {
            const isLocalOverflow = selector => {
              const content = document.querySelector(selector);
              return content.scrollWidth > content.clientWidth;
            };
            return [innerWidth, document.documentElement.scrollWidth, isLocalOverflow('#doc-content pre'), isLocalOverflow('#doc-content .table-scroll')];
          }), [width, width, true, true]);
          if (width === 1440) {
            await page.getByRole('button', { name: 'Comment on line 1 in block 3' }).press('Enter');
            const input = page.getByRole('textbox', { name: 'New comment' });
            await input.waitFor();
            assert.equal(await input.evaluate(element => document.activeElement === element), true);
            await input.press('Escape');
          }
        } finally { await context.close(); }
      }
      const phone = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
      const second = await browser.newContext({ viewport: { width: 1440, height: 900 } });
      const page = await phone.newPage();
      const peer = await second.newPage();
      page.setDefaultTimeout(6000);
      peer.setDefaultTimeout(6000);
      await Promise.all([page.goto(url.href), peer.goto(url.href)]);
      const files = page.getByRole('button', { name: 'Files', exact: true });
      await files.click();
      await page.getByRole('button', { name: 'Close Files' }).waitFor();
      await page.keyboard.press('Escape');
      await page.getByRole('button', { name: 'Close Files' }).waitFor({ state: 'hidden' });
      assert.equal(await files.evaluate(button => document.activeElement === button), true);
      await files.click();
      await page.getByRole('button', { name: 'checklist.md' }).last().click();
      await page.getByRole('heading', { name: 'Release checklist' }).waitFor();
      await page.getByRole('button', { name: 'Comment on block 2' }).tap();
      const composer = page.getByRole('textbox', { name: 'New comment' });
      await composer.fill('\n  ');
      assert.equal(await composer.inputValue(), '\n  ');
      await composer.fill('Does the installed build work offline?');
      const draftText = await composer.inputValue();
      await files.click();
      await page.getByRole('button', { name: 'Close Files' }).click();
      await page.waitForFunction(() => document.activeElement?.id === 'review-compose-text');
      await page.setViewportSize({ width: 844, height: 390 });
      assert.equal(await composer.inputValue(), draftText);
      const post = page.getByRole('button', { name: 'Post comment' });
      assert.equal(await post.evaluate(button => button.getBoundingClientRect().bottom <= visualViewport.height + visualViewport.offsetTop), true);
      await page.setViewportSize({ width: 390, height: 844 });
      await page.route(new URL('/api/threads', url).href, route => route.fulfill({ status: 409,
        contentType: 'application/json', body: '{"error":{"message":"Please retry the comment."}}' }), { times: 1 });
      await post.click();
      const error = page.getByRole('alert').filter({ hasText: 'Please retry the comment.' });
      await error.waitFor();
      assert.equal(await composer.inputValue(), draftText);
      await error.getByRole('button', { name: 'Retry' }).click();
      await page.getByText(draftText, { exact: true }).waitFor();
      const state = await (await fetch(new URL('/api/state', url))).json();
      const thread = state.threads.find(item => item.text === draftText);
      assert.ok(thread);
      assert.equal(thread.fileId, state.files.find(file => file.path.endsWith('checklist.md')).id);
      assert.equal(thread.anchorStart, 2);
      await peer.getByRole('button', { name: /checklist\.md/ }).click();
      await peer.getByRole('button', { name: /#2 Check the installed binary/ }).click();
      await peer.getByText(draftText, { exact: true }).waitFor();
      const take = await fetch(new URL(`/api/threads/${thread.id}/takes`, url), {
        method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ text: 'Yes, it works offline.' }),
      });
      assert.equal(take.status, 200);
      await Promise.all([page, peer].map(tab => tab.getByText('Yes, it works offline.', { exact: true }).waitFor()));
      await page.getByRole('button', { name: 'Close Threads' }).click();
      await page.getByRole('button', { name: 'Done', exact: true }).click();
      await page.getByRole('button', { name: 'Request changes' }).click();
      await page.getByRole('alert').filter({ hasText: 'Feedback is required' }).waitFor();
      await page.getByRole('textbox', { name: /Feedback/ }).fill('Record the offline test command.');
      const submission = page.waitForResponse(response => new URL(response.url()).pathname === '/api/done');
      await page.getByRole('button', { name: 'Request changes' }).click();
      assert.equal((await submission).status(), 200);
      // Only the relay sends the terminal close code to peer browsers.
      await page.getByText('Review complete', { exact: true }).waitFor();
    });
});

test('diff review separates the explicit file action from a line comment', async () => {
  const diff = `diff --git a/src/count.rs b/src/count.rs\n--- a/src/count.rs\n+++ b/src/count.rs\n@@ -1 +1,2 @@\n-fn old() {}\n+fn new() {}\n+// ${'wide'.repeat(75)}\n`;
  await withReview({ 'count.diff': diff }, [], async (browser, url) => {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    page.setDefaultTimeout(8000);
    await page.goto(url.href);
    const heading = page.getByRole('heading', { name: /src\/count\.rs/ });
    const newComment = page.getByRole('textbox', { name: 'New comment' });
    await heading.locator('code').click();
    assert.equal(await newComment.count(), 0);
    await heading.getByRole('button', { name: /Start a thread on src\/count\.rs itself/ }).click();
    await newComment.fill('Whole-file comment');
    await page.getByRole('button', { name: 'Post comment' }).click();
    await page.getByText('Whole-file comment', { exact: true }).waitFor();
    await page.setViewportSize({ width: 390, height: 844 });
    await page.getByRole('button', { name: 'Close Threads' }).click();
    await page.waitForFunction(() => document.activeElement?.getAttribute('aria-label') === 'Threads');
    const pre = page.locator('#doc-content .review-diff-hunk pre').first();
    assert.equal(await pre.evaluate(element => element.scrollWidth > element.clientWidth), true);
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 390);
    await pre.getByRole('button', { name: /Comment on line 2 in block/ }).press('Enter');
    await newComment.fill('Specific line');
    await page.getByRole('button', { name: 'Post comment' }).click();
    await page.getByText('Specific line', { exact: true }).waitFor();
    const state = await (await fetch(new URL('/api/state', url))).json();
    const whole = state.threads.find(thread => thread.text === 'Whole-file comment');
    const line = state.threads.find(thread => thread.text === 'Specific line');
    assert.equal(whole.anchorStart, 1);
    assert.equal(whole.lineRange, undefined);
    assert.ok(line.anchorStart > whole.anchorStart);
    assert.deepEqual(line.lineRange, { start: 2, end: 2 });
    await page.getByRole('button', { name: 'Close Threads' }).click();
    await page.setViewportSize({ width: 1440, height: 900 });
    const marker = page.locator(`[data-anchor-thread="${line.id}"]`);
    await marker.scrollIntoViewIfNeeded();
    assert.ok(await marker.evaluate(node => {
      const rect = node.getBoundingClientRect();
      const x = rect.left + rect.width / 2, y = rect.top + rect.height / 2;
      return node.contains(document.elementFromPoint(x, y));
    }), 'the actual diff marker is not clipped by the horizontal scroll area');
  });
});

test('image point and keyboard region keep basis-point coordinates across viewport changes', async () => {
  const png = await readFile(new URL('../../assets/demo/mockup.png', import.meta.url));
  await withReview({ 'mockup.png': png }, [], async (browser, url) => {
    const context = await browser.newContext({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
    const page = await context.newPage();
    await page.goto(url.href);
    const image = page.getByRole('img', { name: /Click to comment on a point/ });
    await image.evaluate(img => img.decode());
    assert.match(await image.getAttribute('src'), /\/api\/files\/f-1\/raw\?v=/);
    assert.ok(await image.evaluate(node => {
      const pixels = node.getBoundingClientRect();
      const layer = node.parentElement.querySelector('.pin-layer').getBoundingClientRect();
      return ['top', 'left', 'width', 'height'].every(key => Math.abs(layer[key] - pixels[key]) < 0.5);
    }), 'annotation coordinates cover exactly the rendered image');
    await page.getByRole('button', { name: 'Choose a point on the image' }).tap();
    const size = await image.boundingBox();
    await image.tap({ position: { x: size.width / 4, y: size.height / 4 } });
    const composer = page.getByRole('textbox', { name: 'New comment' });
    await composer.fill('Point on the preview');
    await page.getByRole('button', { name: 'Post comment' }).click();
    await page.getByText('Point on the preview', { exact: true }).waitFor();
    const readThreads = async () => (await (await fetch(new URL('/api/state', url))).json()).threads;
    const pin = (await readThreads()).find(thread => thread.text === 'Point on the preview');
    assert.equal(pin.anchorStart, 1);
    assert.ok(Math.abs(pin.imageAnchor.xPct - 2500) < 45);
    assert.ok(Math.abs(pin.imageAnchor.yPct - 2500) < 70);
    await page.getByRole('button', { name: 'Close Threads' }).click();
    const trigger = await page.getByRole('button', { name: 'Threads', exact: true }).elementHandle();
    await page.waitForFunction(button => button === document.activeElement, trigger);
    await page.setViewportSize({ width: 1440, height: 900 });
    await image.press('r');
    await page.getByText('Arrow keys move the start point.', { exact: false }).waitFor();
    await image.press('Enter');
    await image.press('ArrowRight');
    await image.press('ArrowDown');
    await image.press('Enter');
    await composer.fill('Region on the preview');
    await page.getByRole('button', { name: 'Post comment' }).click();
    await page.getByText('Region on the preview', { exact: true }).waitFor();
    const threads = await readThreads();
    assert.deepEqual(threads.find(thread => thread.id === pin.id).imageAnchor, pin.imageAnchor);
    const region = threads.find(thread => thread.text === 'Region on the preview');
    assert.equal(region.anchorStart, 2);
    assert.deepEqual(region.imageAnchor, { xPct: 5000, yPct: 5000, xEndPct: 5100, yEndPct: 5100 });
    await context.close();
  });
});

test('prototype keeps its sandbox, preserves a draft on reload and resolves element anchors', async () => {
  const first = '<!doctype html><button id="save">Save prototype</button>';
  await withReview({ 'prototype.html': first }, [], async (browser, url, temporary) => {
    const page = await browser.newPage({ viewport: { width: 390, height: 844 } });
    page.setDefaultTimeout(8000);
    await page.goto(url.href);
    const frame = page.frameLocator('iframe.prototype-frame');
    assert.equal(await page.locator('iframe.prototype-frame').getAttribute('sandbox'), 'allow-scripts allow-same-origin');
    const [download] = await Promise.all([page.waitForEvent('download'), page.getByRole('link', { name: 'Download file' }).click()]);
    assert.equal(download.suggestedFilename(), 'prototype.html');
    assert.equal(await readFile(await download.path(), 'utf8'), first);
    await page.getByRole('button', { name: 'Inspect', exact: true }).click();
    await frame.getByRole('button', { name: 'Save prototype' }).click();
    const input = page.getByRole('textbox', { name: 'New comment' });
    await input.fill('Check the reloaded element.');
    const change = async html => fetch(new URL('/api/source', url), {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ fileId: 'f-1', html }),
    });
    assert.equal((await change('<!doctype html><h1>Updated prototype</h1><button id="save">Save prototype</button>')).status, 200);
    await frame.getByRole('heading', { name: 'Updated prototype' }).waitFor();
    assert.equal(await input.inputValue(), 'Check the reloaded element.');
    await page.getByRole('button', { name: 'Post comment' }).click();
    await page.getByText('Check the reloaded element.', { exact: true }).waitFor();
    const getThread = async () => (await (await fetch(new URL('/api/state', url))).json()).threads[0];
    const thread = await getThread();
    assert.deepEqual([thread.anchorStart, thread.anchorEnd], [0, 0]);
    assert.equal(thread.elementAnchor.selector, '#save');
    await page.getByRole('button', { name: 'Close Threads' }).click();
    const resolving = page.waitForResponse(response => new URL(response.url()).pathname === '/api/anchors/resolve'
      && response.request().postDataJSON()?.detachedThreadIds?.includes(thread.id));
    assert.equal((await change('<!doctype html><h1>No button here</h1>')).status, 200);
    await frame.getByRole('heading', { name: 'No button here' }).waitFor();
    assert.equal((await resolving).status(), 200);
    assert.equal((await getThread()).orphaned, true);
    const reattaching = page.waitForResponse(response => new URL(response.url()).pathname === '/api/anchors/resolve'
      && response.request().postDataJSON()?.sourceVersion === 3
      && response.request().postDataJSON()?.detachedThreadIds?.length === 0);
    assert.equal((await change(first)).status, 200);
    await frame.getByRole('button', { name: 'Save prototype' }).waitFor();
    assert.equal((await reattaching).status(), 200);
    assert.notEqual((await getThread()).orphaned, true);

    const added = path.join(temporary, 'added.html');
    await writeFile(added, '<!doctype html><h1>Added prototype</h1>');
    const file = await fetch(new URL('/api/files', url), { method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ path: added }) });
    assert.equal(file.status, 201);
    await page.getByRole('button', { name: 'Files', exact: true }).click();
    await page.getByRole('button', { name: /added\.html/ }).click();
    await page.frameLocator('iframe[title$="added.html"]').getByRole('heading', { name: 'Added prototype' }).waitFor();
  });
});

test('an in-flight prototype comment cannot close or clear the next draft on the same element', async () => {
  await withReview({ 'prototype.html': '<!doctype html><h1>Review</h1><button id="save">Save prototype</button>' }, [], async (browser, url) => {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    page.setDefaultTimeout(8000);
    await page.goto(url.href);
    const target = page.frameLocator('iframe.prototype-frame').getByRole('button', { name: 'Save prototype' });
    const textarea = page.getByRole('textbox', { name: 'New comment' });
    const post = page.getByRole('button', { name: 'Post comment' });
    let released, intercepted;
    const gate = new Promise(resolve => { released = resolve; });
    const hit = new Promise(resolve => { intercepted = resolve; });
    await page.route('**/api/threads', async route => {
      intercepted();
      await gate;
      await route.continue();
    }, { times: 1 });
    await target.click();
    await textarea.fill('First comment');
    await post.click();
    await hit;
    const saved = page.waitForResponse(response => response.url().endsWith('/api/threads') && response.ok());
    try {
      await target.click();
      await page.waitForFunction(() => document.activeElement?.id === 'review-compose-text' && document.activeElement.value === '');
      await textarea.pressSequentially('First comment');
      assert.equal(await textarea.inputValue(), 'First comment', 'matching pending text belongs to the new editor');
    } finally { released(); }
    assert.equal((await saved).status(), 200);
    await page.waitForFunction(() => !document.querySelector('.review-compose-form button[type="submit"]')?.disabled);
    assert.equal(await textarea.inputValue(), 'First comment');
    const snapshot = await (await fetch(new URL('/api/state', url))).json();
    assert.deepEqual(snapshot.threads.map(thread => thread.text), ['First comment']);
    await page.waitForFunction(async () => {
      const latest = await (await fetch('/api/state')).json();
      return Object.values(latest.drafts.newThread).some(draft => draft.text === 'First comment');
    });
    await textarea.pressSequentially(' with more detail');
    await post.click();
    await page.getByText('First comment with more detail', { exact: true }).waitFor();
  });
});

test('live preview keeps the proxy sandbox and posts an anchor scoped to its route', async () => {
  const upstream = createServer((request, response) => {
    const page = request.url.startsWith('/details')
      ? '<button id="inspect-target">Review this action</button><a href="/start">Back to start</a>'
      : '<h1>Start page</h1><a href="/details?tab=live">Open details</a>';
    response.writeHead(200, { 'content-type': 'text/html; charset=utf-8' }).end(`<!doctype html>${page}`);
  });
  upstream.listen(0, '127.0.0.1');
  await once(upstream, 'listening');
  try {
    await withReview({}, [`http://127.0.0.1:${upstream.address().port}/start`], async (browser, url) => {
      const page = await browser.newPage({ viewport: { width: 390, height: 844 } });
      page.setDefaultTimeout(8000);
      const reconciled = page.waitForResponse(response => new URL(response.url()).pathname === '/api/state');
      await page.goto(url.href);
      const frame = page.frameLocator('iframe.prototype-frame');
      assert.equal(await page.locator('iframe.prototype-frame').getAttribute('sandbox'),
        'allow-scripts allow-same-origin allow-forms allow-modals allow-popups allow-popups-to-escape-sandbox allow-downloads');
      await reconciled;
      assert.equal(await page.getByRole('link', { name: 'Download file', exact: true }).count(), 0);
      await page.getByRole('button', { name: 'Interact', exact: true }).click();
      await frame.getByRole('link', { name: 'Open details' }).click();
      await page.getByText('/details?tab=live', { exact: true }).waitFor();
      await page.getByRole('button', { name: 'Inspect', exact: true }).click();
      await frame.getByRole('button', { name: 'Review this action' }).click();
      await page.getByRole('textbox', { name: 'New comment' }).fill('This action needs a label.');
      await page.getByRole('button', { name: 'Post comment' }).click();
      await page.getByText('This action needs a label.', { exact: true }).waitFor();
      const state = await (await fetch(new URL('/api/state', url))).json();
      assert.equal(state.threads[0].elementAnchor.route, '/details?tab=live');
      assert.equal(state.threads[0].elementAnchor.selector, '#inspect-target');
      await page.getByRole('button', { name: 'Close Threads' }).click();
      await page.getByRole('button', { name: 'Interact', exact: true }).click();
      await frame.getByRole('link', { name: 'Back to start' }).click();
      await frame.getByRole('heading', { name: 'Start page' }).waitFor();
      assert.equal((await (await fetch(new URL('/api/state', url))).json()).threads[0].orphaned, undefined);
    });
  } finally {
    await new Promise((resolve, reject) => upstream.close(error => error ? reject(error) : resolve()));
  }
});

test('phone block editing has touch actions and retains a draft if the block disappears', async () => {
  await withReview({ 'notes.md': '# Notes\n\nEditable block.\n' }, [], async (browser, url) => {
    const page = await browser.newPage({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true });
    const send = (route, method, body) => fetch(new URL(route, url), {
      method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
    });
    await page.goto(url.href);
    await page.getByRole('button', { name: 'Mode: Comment' }).tap();
    await page.getByRole('menuitem', { name: 'Edit', exact: true }).tap();
    const edit = page.getByRole('button', { name: 'Edit block 2' });
    const editor = page.getByRole('textbox', { name: 'Edit block markdown' });
    await page.route('**/api/blocks/2?*', route => route.abort('failed'), { times: 1 });
    await edit.tap();
    await page.getByRole('button', { name: 'Retry loading block' }).tap();
    assert.match(await editor.inputValue(), /Editable block/);
    await editor.fill('Discard this text.');
    await page.getByRole('button', { name: 'Cancel edit' }).tap();
    await editor.waitFor({ state: 'hidden' });
    await edit.tap();
    assert.match(await editor.inputValue(), /Editable block/);
    await editor.fill('Saved using touch.');
    await page.getByRole('button', { name: 'Save block' }).tap();
    await page.locator('#doc-content p').getByText('Saved using touch.').waitFor();
    await edit.tap();
    await editor.fill('Keep this unsaved draft.');
    assert.equal((await send('/api/proposals/hold', 'PUT', { hold: false })).status, 200);
    assert.equal((await send('/api/source', 'POST', { fileId: 'f-1', markdown: '# Notes\n', threadAnchors: [] })).status, 200);
    const fallback = page.getByRole('textbox', { name: 'Unsaved block markdown' });
    await fallback.waitFor();
    assert.equal(await fallback.inputValue(), 'Keep this unsaved draft.');
    await page.getByText('The block you were editing is gone.', { exact: false }).waitFor();
  });
});

test('local preview saves an inline block and applies a held proposal', async () => {
  await withReview({ 'changes.md': '# Review\n\nOriginal block.\n' }, [], async (browser, url) => {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    page.setDefaultTimeout(8000);
    await page.goto(url.href);
    await page.getByRole('button', { name: 'Mode: Comment' }).click();
    await page.getByRole('menuitem', { name: 'Edit', exact: true }).click();
    await page.getByRole('button', { name: 'Edit block 2' }).focus();
    await page.keyboard.press('Enter');
    const editor = page.getByRole('textbox', { name: 'Edit block markdown' });
    await editor.waitFor();
    assert.match(await editor.inputValue(), /Original block/);
    await editor.fill('Edited block.');
    const save = page.waitForResponse(response => new URL(response.url()).pathname === '/api/blocks/2'
      && response.request().method() === 'PATCH');
    await editor.press('Control+Enter');
    assert.equal((await save).status(), 200);
    const doc = page.locator('#doc-content');
    await editor.waitFor({ state: 'hidden' });
    await doc.locator('p').filter({ hasText: 'Edited block.' }).waitFor();
    await page.getByRole('button', { name: 'Mode: Edit' }).click();
    await page.getByRole('menuitem', { name: 'Comment', exact: true }).click();

    await page.getByRole('button', { name: 'Settings', exact: true }).click();
    const hold = page.getByRole('button', { name: /Review changes before applying/ });
    for (const expected of ['false', 'true']) {
      const setting = page.waitForResponse(response => new URL(response.url()).pathname === '/api/proposals/hold');
      await hold.click();
      assert.equal((await setting).status(), 200);
      assert.equal(await hold.getAttribute('aria-pressed'), expected);
    }
    await page.getByRole('button', { name: 'Close settings' }).click();
    const suggestion = await fetch(new URL('/api/source', url), {
      method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({
        fileId: 'f-1', markdown: '# Review\n\n**Proposed** block.\n', threadAnchors: [],
      }),
    });
    assert.equal(suggestion.status, 202, `push was not held for review: ${await suggestion.text()}`);
    const proposal = page.getByRole('region', { name: 'Suggested document change' });
    await proposal.waitFor();
    await doc.locator('p').filter({ hasText: 'Edited block.' }).waitFor();
    await proposal.getByRole('button', { name: '1 change' }).click();
    const card = doc.locator('.review-proposal-old + .review-proposal-card');
    await card.locator('strong').getByText('Proposed', { exact: true }).waitFor();
    assert.equal(await card.locator('[data-anchor-idx]').count(), 0);
    const skip = card.getByRole('button', { name: 'Skip', exact: true });
    await skip.click();
    assert.equal(await skip.getAttribute('aria-pressed'), 'true');
    assert.equal(await skip.evaluate(button => button === document.activeElement), true);
    assert.equal(await proposal.getByRole('button', { name: /Update document/ }).isDisabled(), true);
    await card.getByRole('button', { name: 'Use', exact: true }).click();
    await proposal.getByRole('button', { name: 'Update document', exact: true }).click();
    await doc.locator('p[data-anchor-idx]').filter({ hasText: 'Proposed block.' }).waitFor();
    await proposal.waitFor({ state: 'hidden' });
  });
});

test('proposal refetch ignores an overtaken listing and file switch resets hunk choices', async () => {
  await withReview({ 'changes.md': '# Review\n\nOriginal block.\n', 'other.md': '# Other\n' }, [], async (browser, url) => {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    page.setDefaultTimeout(8000);
    const pathname = response => new URL(response.url()).pathname;
    const ready = page.waitForResponse(response => pathname(response) === '/api/state' && response.ok());
    await page.goto(url.href);
    await ready;
    const propose = async text => {
      const response = await fetch(new URL('/api/source', url), { method: 'POST', headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ fileId: 'f-1', markdown: `# Review\n\n${text}\n`, threadAnchors: [] }) });
      assert.equal(response.status, 202);
    };
    await propose('Old suggestion.');
    const proposal = page.getByRole('region', { name: 'Suggested document change' });
    await proposal.waitFor();
    let release, captured;
    const gate = new Promise(resolve => { release = resolve; });
    const held = new Promise(resolve => { captured = resolve; });
    await page.route('**/api/proposals', async route => {
      const response = await route.fetch();
      captured();
      await gate;
      await route.fulfill({ response });
    }, { times: 1 });
    await propose('Overtaken suggestion.');
    await held;
    try {
      const latest = page.waitForResponse(response => pathname(response) === '/api/proposals' && response.ok());
      await propose('Latest suggestion.');
      await latest;
      await proposal.getByRole('button', { name: '1 change' }).click();
      await page.locator('.review-proposal-card').getByText('Latest suggestion.').waitFor();
    } finally { release(); }
    await page.locator('.review-proposal-card').getByRole('button', { name: 'Skip', exact: true }).click();
    assert.equal(await proposal.getByRole('button', { name: /Update document/ }).isDisabled(), true);
    const files = page.getByRole('navigation', { name: 'Files' });
    await files.getByRole('button', { name: /other\.md/ }).click();
    await proposal.waitFor({ state: 'hidden' });
    await files.getByRole('button', { name: /changes\.md/ }).click();
    await proposal.getByRole('button', { name: '1 change' }).click();
    await page.locator('.review-proposal-card').getByText('Latest suggestion.').waitFor();
    assert.equal(await page.locator('.review-proposal-card').getByRole('button', { name: 'Use', exact: true }).getAttribute('aria-pressed'), 'true');
  });
});

test('thread copy and quote preserve raw selection, caret and server draft; Resolve uses the note', async () => {
  await withReview({ 'quotes.md': '# Review\n\nA paragraph.\n' }, [], async (browser, url) => {
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 }, permissions: ['clipboard-read', 'clipboard-write'] });
    const page = await context.newPage();
    page.setDefaultTimeout(8000);
    await page.goto(url.href);
    await page.getByRole('button', { name: 'Comment on block 2' }).click();
    const original = 'Reviewer first\nReviewer second';
    await page.getByRole('textbox', { name: 'New comment' }).fill(original);
    await page.getByRole('button', { name: 'Post comment' }).click();
    const card = page.locator('.review-thread[data-open]');
    const textarea = card.getByRole('textbox', { name: 'Add note' });
    await textarea.fill('Existing draft');
    const selection = page.getByRole('group', { name: 'Selected message text' });
    const select = async locator => {
      await locator.evaluate(element => {
        const range = document.createRange();
        range.selectNodeContents(element);
        getSelection().removeAllRanges();
        getSelection().addRange(range);
      });
      await selection.waitFor();
    };
    const root = card.getByText(/Reviewer first/);
    await select(root);
    await selection.getByRole('button', { name: 'Copy', exact: true }).click();
    assert.equal(await page.evaluate(() => navigator.clipboard.readText()), original);
    await selection.waitFor({ state: 'hidden' });
    await select(root);
    await page.keyboard.press('Escape');
    await selection.waitFor({ state: 'hidden' });
    assert.equal(await card.count(), 1, 'dismissing the selection actions keeps the thread open');
    await select(root);
    await selection.getByRole('button', { name: 'Add to chat' }).click();
    const quoted = 'Existing draft\n\n> Reviewer first\n> Reviewer second\n\n';
    await page.waitForFunction(expected => {
      const node = document.querySelector('[data-followup-input]');
      return node?.value === expected && node.selectionStart === expected.length && document.activeElement === node;
    }, quoted);
    await page.waitForFunction(async expected => {
      const snapshot = await (await fetch('/api/state')).json();
      return snapshot.drafts.followup[snapshot.threads[0].id]?.text === expected;
    }, quoted);
    await textarea.fill('Reviewed and accepted.');
    await card.getByRole('button', { name: 'Resolve', exact: true }).click();
    await card.getByText('Resolved by user: Reviewed and accepted.').waitFor();
    await page.waitForFunction(async () => {
      const snapshot = await (await fetch('/api/state')).json();
      const id = snapshot.threads[0].id;
      return snapshot.resolutions[id]?.decision === 'Reviewed and accepted.' && !snapshot.drafts.followup[id];
    });
    await card.getByRole('button', { name: 'Reopen' }).click();
    await textarea.waitFor();
    assert.equal(await textarea.inputValue(), '');
  });
});

test('phone selection actions remain accessible inside the Threads drawer', async () => {
  await withReview({ 'quotes.md': '# Review\n\nA paragraph.\n' }, [], async (browser, url) => {
    const page = await browser.newPage({ viewport: { width: 390, height: 844 }, hasTouch: true, isMobile: true, reducedMotion: 'reduce' });
    page.setDefaultTimeout(8000);
    await page.goto(url.href);
    await page.getByRole('button', { name: 'Comment on block 2' }).tap();
    await page.getByRole('textbox', { name: 'New comment' }).fill('Quote this message');
    await page.getByRole('button', { name: 'Post comment' }).tap();
    const dialog = page.getByRole('dialog', { name: 'Threads' });
    await dialog.getByText('Quote this message', { exact: true }).evaluate(node => {
      const range = document.createRange();
      range.selectNodeContents(node);
      getSelection().removeAllRanges();
      getSelection().addRange(range);
    });
    const actions = dialog.getByRole('group', { name: 'Selected message text' });
    await actions.getByRole('button', { name: 'Copy', exact: true }).waitFor();
    assert.equal(await actions.evaluate(node => !!node.closest('[aria-hidden="true"], [inert], [data-base-ui-inert]')), false);
    await actions.getByRole('button', { name: 'Add to chat' }).tap();
    assert.equal(await dialog.getByRole('textbox', { name: 'Add note' }).inputValue(), '> Quote this message\n\n');
  });
});

test('block edits report that the file was not written after an external change', async () => {
  await withReview({ 'external.md': '# Review\n\nOriginal content.\n' }, [], async (browser, url, directory) => {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    page.setDefaultTimeout(8000);
    await page.goto(url.href);
    await page.getByRole('button', { name: 'Mode: Comment' }).click();
    await page.getByRole('menuitem', { name: 'Edit', exact: true }).click();
    await page.getByRole('button', { name: 'Edit block 2' }).click();
    const editor = page.getByRole('textbox', { name: 'Edit block markdown' });
    await editor.fill('Editor change.');
    const filename = path.join(directory, 'external.md');
    const external = '# Outside\n\nA different change.\n';
    await writeFile(filename, external);
    await editor.press('Control+Enter');
    await page.getByRole('alert').getByText('File changed outside Discuss — edit not written').waitFor();
    assert.equal(await readFile(filename, 'utf8'), external);
    await page.locator('#doc-content').getByText('Editor change.').waitFor();
    await page.getByRole('button', { name: 'Dismiss', exact: true }).click();
    await page.getByText('File changed outside Discuss — edit not written').waitFor({ state: 'detached' });
  }, { saveSource: true });
});

test('desktop Files resizes with keyboard, reset, and pointer release', async () => {
  await withReview({ 'one.md': '# One\n', 'two.md': '# Two\n' }, [], async (browser, url) => {
    const page = await browser.newPage({ viewport: { width: 1100, height: 900 } });
    await page.goto(url.href);
    const resize = page.getByRole('separator', { name: 'Resize files pane' });
    const width = async () => Number(await resize.getAttribute('aria-valuenow'));
    await resize.press('ArrowRight');
    assert.equal(await width(), 246);
    await resize.press('Shift+ArrowLeft');
    assert.equal(await width(), 206);
    await resize.press('Home');
    assert.equal(await width(), 160);
    await resize.press('End');
    assert.equal(await width(), Number(await resize.getAttribute('aria-valuemax')));
    assert.ok(await width() < 480, 'the document keeps room at a narrower desktop width');
    await resize.dblclick();
    assert.equal(await width(), 236);
    const box = await resize.boundingBox();
    const x = box.x + box.width / 2;
    const y = box.y + 40;
    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(x + 30, y);
    assert.equal(await width(), 266);
    await page.mouse.up();
    await page.mouse.move(x, y);
    assert.equal(await width(), 266, 'released pointer no longer resizes the pane');
  });
});

test('settings hydrate server preferences and keep a failed change for the current page', async () => {
  await withReview({ 'prefs.md': '# Test\n\n## Section\n\nA paragraph.\n' }, [], async (browser, url) => {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, colorScheme: 'light' });
    page.setDefaultTimeout(8000);
    await page.goto(url.href);
    const settings = page.getByRole('button', { name: 'Settings', exact: true });
    const theme = page.getByRole('combobox', { name: 'Theme' });
    const folding = page.getByRole('checkbox', { name: 'Allow headings to fold sections' });
    const document = page.locator('#doc-content');
    await settings.press('Enter');
    assert.equal(await theme.inputValue(), 'system');
    assert.equal(await folding.isChecked(), true);
    const saved = page.waitForResponse(response => response.url().endsWith('/api/prefs') && response.ok());
    await theme.selectOption('dark');
    await saved;
    await page.waitForFunction(() => window.document.documentElement.dataset.theme === 'dark');
    await page.keyboard.press('Escape');
    await page.getByRole('dialog', { name: 'Settings' }).waitFor({ state: 'hidden' });
    assert.equal(await settings.evaluate(node => node === node.ownerDocument.activeElement), true);
    await page.reload();
    await page.waitForFunction(() => window.document.documentElement.dataset.theme === 'dark');
    await settings.press('Enter');
    assert.equal(await theme.inputValue(), 'dark');
    await page.route('**/api/prefs', route => route.abort('failed'), { times: 1 });
    await folding.uncheck();
    await page.keyboard.press('Escape');
    await document.getByRole('heading', { name: 'Section' }).waitFor();
    assert.equal(await document.locator('details.review-fold-section').count(), 0);
    await page.reload();
    await document.locator('details.review-fold-section').first().waitFor();
    await settings.press('Enter');
    assert.equal(await folding.isChecked(), true, 'the failed write did not replace the stored preference');
  });
});

test('wide Markdown images stay inside their text, list, quote and table at desktop and phone sizes', async () => {
  const body = '# Pictures\n\n![Top](/chart.svg)\n\n- ![List](/chart.svg)\n\n> ![Quote](/chart.svg)\n\n| Column |\n| --- |\n| ![Table](/chart.svg) |\n';
  await withReview({ 'pictures.md': body }, [], async (browser, url) => {
    const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
    await page.route('**/chart.svg', route => route.fulfill({ contentType: 'image/svg+xml',
      body: '<svg xmlns="http://www.w3.org/2000/svg" width="2400" height="600" />' }));
    await page.goto(url.href);
    const images = page.locator('#doc-content img');
    for (const width of [1440, 390]) {
      await page.setViewportSize({ width, height: 900 });
      await page.waitForFunction(() => [...document.querySelectorAll('#doc-content img')].filter(img => img.naturalWidth).length === 4);
      assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), width);
      for (const image of await images.all()) {
        const geometry = await image.evaluate(node => {
          const box = node.getBoundingClientRect();
          const parent = node.closest('td, li, blockquote, p').getBoundingClientRect();
          return { width: box.width, right: box.right, parentRight: parent.right,
            ratio: box.width / box.height, natural: node.naturalWidth };
        });
        assert.ok(geometry.right <= geometry.parentRight + 1, JSON.stringify(geometry));
        assert.ok(geometry.width > 0 && geometry.width < geometry.natural && Math.abs(geometry.ratio - 4) < .05, JSON.stringify(geometry));
      }
    }
  });
});
