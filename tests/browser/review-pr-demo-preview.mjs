// Run with: cargo build && node --test tests/browser/review-pr-demo-preview.mjs
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, rm } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { test } from 'node:test';
import { launchBrowser } from './fixtures/launch-browser.mjs';

const root = path.resolve(import.meta.dirname, '../..');
const binary = process.env.DISCUSS_BIN || path.join(root, 'target/debug/discuss');
const comment = 'Preview route-scoped rollback question';

function loopback(url) {
  const parsed = new URL(url);
  assert.equal(parsed.protocol, 'http:', url);
  assert.equal(parsed.hostname, '127.0.0.1', url);
  assert.ok(parsed.port, url);
  return parsed;
}

async function started(child, errors) {
  const lines = createInterface({ input: child.stdout });
  let timer;
  try {
    return await new Promise((resolve, reject) => {
      timer = setTimeout(() => reject(new Error(`Demo did not start: ${errors()}`)), 15000);
      child.once('error', reject);
      lines.once('close', () => reject(new Error(`Demo exited before readiness: ${errors()}`)));
      lines.on('line', line => {
        let event;
        try { event = JSON.parse(line); } catch { return; }
        if (event.kind === 'session.started') resolve(event.payload);
      });
    });
  } finally {
    clearTimeout(timer);
    lines.close();
  }
}

function scenarioUrl(url) {
  const parsed = loopback(url);
  assert.equal(parsed.pathname, '/');
  assert.equal(parsed.search, '');
  assert.equal(parsed.hash, '');
  return parsed.href;
}

async function state(origin) {
  const response = await fetch(`${origin}/api/state`);
  assert.equal(response.status, 200);
  return response.json();
}

async function scenario(page, url, id) {
  const response = await page.goto(scenarioUrl(url));
  assert.equal(response.status(), 200);
  assert.equal(page.url(), scenarioUrl(url));
  const select = page.getByRole('combobox', { name: 'Demo scenario' });
  await select.waitFor();
  assert.equal(await select.locator('option').count(), 3);
  assert.equal(await select.locator('option:checked').getAttribute('data-demo-scenario'), id);
  assert.deepEqual(await select.locator('option').allTextContents(), ['Feature tour', 'Example PR', 'Local app']);
  for (const option of await select.locator('option').evaluateAll(options => options.map(node => node.value))) {
    assert.equal(option, scenarioUrl(option));
  }
  return select;
}

async function selectScenario(page, targetUrl, id) {
  const select = page.getByRole('combobox', { name: 'Demo scenario' });
  await select.selectOption({ value: scenarioUrl(targetUrl) });
  await page.waitForURL(scenarioUrl(targetUrl));
  assert.equal(await page.getByRole('combobox', { name: 'Demo scenario' })
    .locator('option:checked').getAttribute('data-demo-scenario'), id);
}

async function chooseFile(page, filePath, phone) {
  if (phone) await page.getByRole('button', { name: 'Files', exact: true }).click();
  const files = page.getByRole('navigation', { name: 'Files' });
  const parts = filePath.split('/');
  for (let i = 1; i < parts.length; i++) {
    const folder = files.getByRole('button', { name: `Expand ${parts.slice(0, i).join('/')}` });
    if (await folder.count()) await folder.click();
  }
  const file = files.locator(`button.review-tree-row[title=${JSON.stringify(filePath)}]`);
  await file.click();
  await page.waitForFunction(name => document.querySelector('.review-current-file')?.title === name, filePath);
}

test('offline demo covers tour, local app, and explicit PR simulation at desktop and phone widths', { timeout: 90000 }, async () => {
  const home = await mkdtemp(path.join(os.tmpdir(), 'discuss-pr-demo-preview-'));
  let child, browser, exited;
  let stderr = '';
  try {
    child = spawn(binary, ['--no-open', '--no-share', 'demo'], {
      cwd: root,
      env: { ...process.env, HOME: home, XDG_CONFIG_HOME: home, PATH: '' },
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    child.stderr.setEncoding('utf8');
    child.stderr.on('data', chunk => { stderr += chunk; });
    exited = once(child, 'close');
    exited.catch(() => {});
    const payload = await started(child, () => stderr);
    assert.equal(payload.mode, 'demo');
    assert.deepEqual(payload.scenarios.map(item => item.id), ['tour', 'pr', 'local-app']);
    const tour = loopback(payload.apiBaseUrl);
    const pr = loopback(payload.examplePrUrl);
    const local = loopback(payload.localAppReviewUrl);
    const upstream = loopback(payload.localAppUpstreamUrl);
    const proxy = loopback(payload.localAppProxyUrl);
    const allowed = new Set([tour.origin, pr.origin, local.origin, upstream.origin, proxy.origin]);
    for (const link of payload.scenarios) assert.ok(allowed.has(loopback(link.url).origin));

    browser = await launchBrowser();
    for (const width of [1440, 390]) {
      const phone = width === 390;
      const context = await browser.newContext({ viewport: { width, height: 800 }, isMobile: phone, hasTouch: phone });
      const blocked = [];
      const errors = [];
      const requests = [];
      await context.route('**/*', route => {
        const url = route.request().url();
        if (allowed.has(new URL(url).origin)) return route.continue();
        blocked.push(url);
        return route.abort();
      });
      const page = await context.newPage();
      page.setDefaultTimeout(8000);
      page.on('pageerror', error => errors.push(error.message));
      page.on('request', request => requests.push(request.url()));
      try {
        await scenario(page, tour.href, 'tour');
        assert.ok(await page.getByRole('main', { name: 'Document' }).isVisible());
        for (const size of phone ? [320, 768, 390] : [1440]) {
          await page.setViewportSize({ width: size, height: 800 });
          await page.waitForFunction(expected => innerWidth === expected, size);
          assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), size);
          assert.ok(await page.getByRole('combobox', { name: 'Demo scenario' }).isVisible());
        }
        const tourState = await state(tour.origin);
        assert.ok(tourState.files.some(file => file.kind === 'markdown'));
        assert.ok(tourState.files.some(file => file.kind === 'diff'));
        assert.ok(tourState.files.some(file => file.kind === 'image'));
        assert.ok(tourState.files.some(file => file.kind === 'html'));
        for (const file of tourState.files) {
          if (tourState.files.length > 1) await chooseFile(page, file.path, phone);
          assert.ok(await page.getByRole('main', { name: 'Document' }).isVisible());
        }

        await selectScenario(page, local.href, 'local-app');
        const frame = page.frameLocator('iframe.prototype-frame');
        await frame.locator('#api-status').getByText('local API connected').waitFor();
        // Pause inspect to use the app's own SPA navigation, then resume it.
        await page.getByRole('button', { name: 'Interact' }).click();
        await frame.locator('a[data-route="/payments"]').click();
        await page.getByText('/payments', { exact: true }).first().waitFor();
        await page.getByRole('button', { name: 'Inspect' }).click();
        await frame.locator('#deploy-card').click();
        await page.getByRole('textbox', { name: 'New comment' }).fill(comment);
        await page.getByRole('button', { name: 'Post comment' }).click();
        await page.waitForFunction(async text => {
          const data = await (await fetch('/api/state')).json();
          return data.threads.some(thread => thread.text === text && thread.elementAnchor?.route === '/payments'
            && thread.elementAnchor.selector.includes('deploy-card')
            && data.takes?.[thread.id]?.[0]?.text.startsWith('Demo agent — '));
        }, comment);
        const localState = await state(local.origin);
        assert.ok(localState.threads.some(thread => thread.text === comment && thread.elementAnchor?.route === '/payments'));
        if (phone) await page.getByRole('button', { name: 'Close Threads' }).click();

        await selectScenario(page, pr.href, 'pr');
        await page.getByText('Synthetic example', { exact: false }).first().waitFor();
        await page.waitForFunction(async () => (await (await fetch('/api/state')).json()).prSession?.phase === 'reviewing');
        const prState = await state(pr.origin);
        assert.equal(prState.prSession.demo, true);
        assert.equal(prState.files.length, 5); // PR overview and four changed files.
        assert.equal(prState.prSession.files.length, 4);
        assert.ok(prState.threads.some(thread => thread.id === 'gh-review-thread-900003'));
        const firstDiff = prState.prSession.files.find(file => file.path === 'docs/operations/retry-runbook.md');
        await chooseFile(page, firstDiff.path, phone);
        if (!phone) {
          const fileTree = page.getByRole('navigation', { name: 'Files' });
          const nested = fileTree.locator('ul ul > li:last-child > button').filter({ hasText: 'retry-runbook.md' });
          const guide = row => ({ height: row.getBoundingClientRect().height, guide: parseFloat(getComputedStyle(row, '::before').height) });
          const initial = await nested.evaluate(guide);
          assert.ok(initial.guide > 0 && Math.abs(initial.height / 2 - initial.guide) < 1);
          await nested.evaluate(row => { row.style.minHeight = '52px'; });
          const larger = await nested.evaluate(guide);
          assert.ok(larger.height > initial.height && Math.abs(larger.height / 2 - larger.guide) < 1);
          await nested.evaluate(row => { row.style.removeProperty('min-height'); });
        }
        const viewed = page.getByRole('checkbox', { name: /viewed/i });
        if (phone) {
          // The prior browser's viewed mark is stored on the server.
          assert.equal(await viewed.isChecked(), true);
          await viewed.click();
          await page.waitForFunction(() => !document.querySelector('.review-pr-viewed input')?.checked);
          assert.equal(await page.locator('.review-current-file').getAttribute('title'), firstDiff.path);
        }
        await viewed.click();
        await page.waitForFunction(() => document.querySelector('.review-current-file')?.title === 'src/payments/retry.ts');
        await page.waitForFunction(async fileId => (await (await fetch('/api/state')).json())
          .prSession?.viewedFiles?.some(file => file.fileId === fileId), firstDiff.fileId);
        const next = await state(pr.origin);
        assert.equal(next.prSession.viewedFiles.find(file => file.fileId === firstDiff.fileId).headSha, next.prSession.pr.headSha);

        if (phone) {
          const publish = [];
          page.on('request', request => {
            if (request.url() === `${pr.origin}/api/pr/publish`) publish.push(request);
          });
          await page.getByRole('button', { name: /^(Finish review|Done)/ }).click();
          await page.getByRole('textbox', { name: /summary/i }).waitFor();
          await page.getByRole('textbox', { name: /summary/i }).fill('Demo review. **Browser-verified edit.**\n\n![Do not fetch](https://example.invalid/private-preview.png)');
          const existing = page.locator('.review-pr-item').filter({ hasText: 'Synthetic root comment #900003' });
          const include = existing.getByRole('checkbox');
          assert.equal(await include.isChecked(), false);
          await include.check();
          await page.getByRole('button', { name: 'Preview', exact: true }).click();
          const preview = page.getByTestId('pr-preview-gfm');
          await preview.waitFor();
          assert.match(await preview.textContent(), /Action: COMMENT/);
          assert.match(await preview.textContent(), /Browser-verified edit/);
          assert.match(await preview.textContent(), /Reply to review thread 900003/);
          assert.match(await page.getByRole('dialog').textContent(), /Simulate demo PR review/);
          assert.match(await page.getByRole('dialog').textContent(), /No GitHub command or publication request can run/);
          const rendered = page.getByRole('region', { name: 'Secondary rendered preview' });
          await rendered.locator('strong').getByText('Browser-verified edit.', { exact: true }).waitFor();
          assert.equal(await rendered.locator('img').count(), 0);
          assert.equal(publish.length, 0, 'no publish call before the final OK');
          const before = await state(pr.origin);
          assert.equal(before.prSession.publicationResult ?? null, null);
          assert.equal(before.prSession.phase, 'confirming');
          await page.reload();
          await page.getByRole('button', { name: /^(Finish review|Done)/ }).click();
          await page.getByText('The exact preview is not available after this page reload.', { exact: false }).waitFor();
          assert.equal(await page.getByRole('button', { name: /OK.*Simulate locally/i }).count(), 0);
          await page.getByRole('button', { name: 'Go back', exact: true }).click();
          assert.match(await page.getByRole('textbox', { name: /summary/i }).inputValue(), /Browser-verified edit/);
          assert.equal(await include.isChecked(), true);
          const confirming = page.waitForResponse(response => new URL(response.url()).pathname === '/api/pr/confirm');
          await page.getByRole('button', { name: 'Preview', exact: true }).click();
          const { draftId, revision, digest } = await (await confirming).json();
          assert.equal(publish.length, 0, 'opening a second preview still sends nothing');
          await page.route(`${pr.origin}/api/pr/publish`, route => route.abort('failed'), { times: 1 });
          const ok = page.getByRole('button', { name: /OK.*Simulate locally/i });
          await ok.click();
          const check = page.getByRole('button', { name: 'Check publication status' });
          await check.waitFor();
          assert.equal(await ok.count(), 0, 'transport failure must not offer an immediate retry');
          assert.equal((await state(pr.origin)).prSession.phase, 'confirming');
          await check.click();
          await ok.waitFor();
          assert.equal(publish.length, 1, 'checking the status never submits');
          await ok.click();
          await page.getByText(/Demo publication simulated locally/i).waitFor();
          await page.getByText(/Nothing was sent to GitHub/i).waitFor();
          assert.equal(publish.length, 2, 'one dropped attempt and one explicit retry');
          assert.deepEqual(publish.map(request => request.postDataJSON()), [{ draftId, revision, digest }, { draftId, revision, digest }]);
          const after = await state(pr.origin).catch(() => null); // server may shut down after completion
          if (after) assert.equal(after.prSession.demo, true);
        }
        assert.deepEqual(blocked, [], 'all browser requests stay on the five loopback listeners');
        assert.ok(requests.every(url => allowed.has(new URL(url).origin)));
        assert.deepEqual(errors, []);
      } finally {
        await context.close();
      }
    }
    let exitTimer;
    try {
      const timeout = new Promise((_, reject) => { exitTimer = setTimeout(() => reject(new Error('Demo did not exit after OK')), 8000); });
      assert.equal(await Promise.race([exited.then(([code]) => code), timeout]), 0, stderr);
    } finally { clearTimeout(exitTimer); }
  } finally {
    await browser?.close();
    if (child && child.exitCode === null && child.signalCode === null) child.kill('SIGTERM');
    await exited?.catch(() => {});
    await rm(home, { recursive: true, force: true });
  }
});
