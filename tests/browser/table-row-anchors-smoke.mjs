// Dependency-free Chrome DevTools Protocol smoke test for Markdown table rows.
// Usage: DISCUSS_URL=http://127.0.0.1:7792 CDP_URL=http://127.0.0.1:9227 node tests/browser/table-row-anchors-smoke.mjs

const discussUrl = process.env.DISCUSS_URL || 'http://127.0.0.1:7792';
const cdpUrl = process.env.CDP_URL || 'http://127.0.0.1:9227';

const targets = await (await fetch(`${cdpUrl}/json`)).json();
const target = targets.find(item => item.type === 'page');
if (!target) throw new Error('Chrome exposes no page target');

const socket = new WebSocket(target.webSocketDebuggerUrl);
let nextId = 0;
const pending = new Map();
const runtimeErrors = [];
socket.onmessage = event => {
  const message = JSON.parse(event.data);
  if (message.id && pending.has(message.id)) {
    const handlers = pending.get(message.id);
    pending.delete(message.id);
    if (message.error) handlers.reject(new Error(JSON.stringify(message.error)));
    else handlers.resolve(message.result);
  }
  if (message.method === 'Runtime.exceptionThrown') {
    runtimeErrors.push(message.params.exceptionDetails.exception?.description || message.params.exceptionDetails.text);
  }
};
await new Promise((resolve, reject) => {
  socket.onopen = resolve;
  socket.onerror = reject;
});

function send(method, params = {}) {
  const id = ++nextId;
  socket.send(JSON.stringify({ id, method, params }));
  return new Promise((resolve, reject) => pending.set(id, { resolve, reject }));
}

async function evaluate(expression) {
  const response = await send('Runtime.evaluate', {
    expression,
    awaitPromise: true,
    returnByValue: true,
  });
  if (response.exceptionDetails) {
    throw new Error(response.exceptionDetails.exception?.description || response.exceptionDetails.text);
  }
  return response.result.value;
}

async function waitFor(expression, description, attempts = 60) {
  for (let attempt = 0; attempt < attempts; attempt++) {
    const value = await evaluate(expression);
    if (value) return value;
    await new Promise(resolve => setTimeout(resolve, 100));
  }
  throw new Error(`Timed out waiting for ${description}`);
}

async function click(point) {
  await send('Input.dispatchMouseEvent', {
    type: 'mousePressed', x: point.x, y: point.y, button: 'left', clickCount: 1,
  });
  await send('Input.dispatchMouseEvent', {
    type: 'mouseReleased', x: point.x, y: point.y, button: 'left', clickCount: 1,
  });
}

async function center(selector) {
  return evaluate(`(() => {
    const rect = document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect();
    return { x: rect.x + rect.width / 2, y: rect.y + rect.height / 2 };
  })()`);
}

await send('Runtime.enable');
await send('Page.enable');
await send('Emulation.setDeviceMetricsOverride', {
  width: 1280, height: 700, deviceScaleFactor: 1, mobile: false,
});
await send('Page.navigate', { url: discussUrl });
await waitFor(`document.querySelectorAll('.review-document table').length === 2 && document.querySelector('.review-document table')?.querySelectorAll('tr[data-anchor-idx]').length === 3`, 'two tables with stamped rows in the first');

await waitFor(`document.querySelector('.review-document table')`, 'table scroll presentation');
const presentation = await evaluate(`(async () => {
  const settle = () => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  const wrap = document.querySelector('.review-document .table-wrap');
  const scroll = wrap?.querySelector(':scope > .table-scroll');
  if (!scroll) return false;
  const table = scroll.querySelector('table');
  const before = Array.from(wrap.querySelectorAll('[data-anchor-idx]'), el => el.dataset.anchorIdx);
  await settle();
  if (JSON.stringify(before) !== JSON.stringify(Array.from(wrap.querySelectorAll('[data-anchor-idx]'), el => el.dataset.anchorIdx))) return false;
  if (wrap.querySelectorAll('.table-scroll').length !== 1 || !wrap.hasAttribute('data-anchor-idx')) return false;
  table.style.minWidth = '2000px';
  await settle();
  const overflowing = scroll.scrollWidth > scroll.clientWidth && wrap.classList.contains('can-scroll-right');
  scroll.scrollLeft = scroll.scrollWidth;
  await settle();
  const endHasNoFade = !wrap.classList.contains('can-scroll-right');
  table.style.minWidth = '';
  scroll.scrollLeft = 0;
  await settle();
  return overflowing && endHasNoFade && getComputedStyle(table).borderCollapse === 'collapse';
})()`);
// Retain the legacy overflow/fade contract as a final assertion, so the
// anchor path still runs and reports any other cutover regressions.

const blocks = await (await fetch(`${discussUrl}/api/files/f-1/blocks`)).json();
const tableBlocks = blocks.blocks.filter(block => block.index >= 2 && block.index <= 5);
if (
  tableBlocks.length !== 4
  || tableBlocks[0].breadcrumb !== 'Plan'
  || tableBlocks[1].snippet !== 'Item Estimate Notes'
  || tableBlocks[1].breadcrumb !== 'Plan › Table header'
  || tableBlocks[2].snippet !== 'Alpha 1 day short'
  || tableBlocks[2].breadcrumb !== 'Plan › Table row 1'
  || !tableBlocks[3].snippet.startsWith('Beta 20 days wide value')
  || tableBlocks[3].breadcrumb !== 'Plan › Table row 2'
) {
  throw new Error(`Unexpected table block metadata: ${JSON.stringify(tableBlocks)}`);
}

const anchors = await evaluate(`Array.from(document.querySelector('.review-document table').querySelectorAll('tr[data-anchor-idx]')).map(el => ({
  tag: el.tagName,
  index: Number(el.dataset.anchorIdx),
  text: el.textContent.trim().replace(/\\s+/g, ' '),
}))`);
if (JSON.stringify(anchors.map(anchor => [anchor.tag, anchor.index])) !== JSON.stringify([
  ['TR', 3], ['TR', 4], ['TR', 5],
])) {
  throw new Error(`Rows were not stamped in DOM order: ${JSON.stringify(anchors)}`);
}

await evaluate(`document.querySelector('.review-document tbody tr:nth-child(2) td:nth-child(2)').click()`);
const editorRef = await waitFor(`document.querySelector('.review-compose-anchor')?.textContent`, 'row editor');
if (!editorRef.startsWith('#5 · Beta 20 days wide value')) {
  throw new Error(`Click did not target the precise row: ${editorRef}`);
}
const focusState = await evaluate(`({
  row: document.querySelector('.review-document tbody tr:nth-child(2)').classList.contains('review-anchor-draft'),
  table: document.querySelector('.review-document .table-wrap').classList.contains('review-anchor-draft'),
})`);
// The current draft highlight must select the row without painting its whole-table anchor.

await evaluate(`(() => {
  const textarea = document.querySelector('#review-compose-text');
  Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set.call(textarea, 'Row estimate is too high');
  textarea.dispatchEvent(new Event('input', { bubbles: true }));
  return true;
})()`);
await click(await center('.review-composer button[type="submit"]'));
await waitFor(`!!document.querySelector('.review-thread[data-reviewer-thread]')`, 'saved row thread');

let state;
for (let attempt = 0; attempt < 50; attempt++) {
  state = await (await fetch(`${discussUrl}/api/state`)).json();
  if (state.threads?.[0]?.id === 'u-1') break;
  await new Promise(resolve => setTimeout(resolve, 100));
}
const saved = state.threads?.[0];
if (!saved || saved.anchorStart !== 5 || saved.anchorEnd !== 5 || !saved.snippet.startsWith('Beta 20 days wide value')) {
  throw new Error(`Server did not persist the row anchor: ${JSON.stringify(saved)}`);
}

await waitFor(`!!document.querySelector('.review-document [data-anchor-thread="u-1"]')`, 'saved row comment control');
const markerHost = await evaluate(`(() => {
  const row = document.querySelector('.review-document tbody tr:nth-child(2)');
  const wrapper = document.querySelector('.review-document .table-wrap');
  const marker = wrapper?.querySelector(':scope > .thread-marker-stack[data-row-anchor-idx="5"]');
  if (!marker) return { gutter: false, insideRow: row.contains(document.querySelector('.review-document [data-anchor-thread="u-1"]')) };
  const rowRect = row.getBoundingClientRect();
  const markerRect = marker.getBoundingClientRect();
  const scrollRect = wrapper.querySelector('.table-scroll').getBoundingClientRect();
  const button = marker.querySelector('[data-anchor-thread="u-1"]');
  const buttonRect = button.getBoundingClientRect();
  const hit = document.elementFromPoint(buttonRect.x + buttonRect.width / 2, buttonRect.y + buttonRect.height / 2);
  return { gutter: true, insideRow: row.contains(marker), directChildOfWrapper: marker.parentElement === wrapper,
    outsideScroll: markerRect.left >= scrollRect.right, hitTestable: hit === button || button.contains(hit),
    rowY: rowRect.y, markerY: markerRect.y };
})()`);
await send('Emulation.setDeviceMetricsOverride', {
  width: 390, height: 700, deviceScaleFactor: 1, mobile: true,
});
await waitFor(`(() => {
  const wrap = document.querySelector('.review-document .table-wrap');
  const row = wrap.querySelector('tr[data-anchor-idx="5"]');
  const marker = wrap.querySelector('[data-row-anchor-idx="5"]');
  return marker && Math.abs(marker.getBoundingClientRect().y - row.getBoundingClientRect().y) < 3;
})()`, 'mobile row marker alignment');
// Saving selects the thread and opens the mobile thread sheet over the document.
// Dismiss the sheet before testing the document gutter's hit target.
await evaluate(`document.querySelector('button[aria-label="Close Threads"]')?.click()`);
await waitFor(`(() => {
  const button = document.querySelector('.review-document [data-row-anchor-idx="5"] [data-anchor-thread="u-1"]');
  const rect = button?.getBoundingClientRect();
  const hit = rect && document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2);
  return hit === button || button?.contains(hit);
})()`, 'mobile threads sheet to close and expose row marker');
const mobile = await evaluate(`(() => {
  const wrap = document.querySelector('.review-document .table-wrap');
  const scroll = wrap.querySelector('.table-scroll').getBoundingClientRect();
  const marker = wrap.querySelector('[data-row-anchor-idx="5"]');
  const button = marker.querySelector('[data-anchor-thread="u-1"]');
  const rect = button.getBoundingClientRect();
  const hit = document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2);
  return { lane: rect.left >= scroll.right, target: rect.width >= 44 && rect.height >= 44,
    hitTestable: hit === button || button.contains(hit) };
})()`);
if (mobile.hitTestable) {
  await evaluate(`document.querySelector('.review-document [data-row-anchor-idx="5"] [data-anchor-thread="u-1"]')
    .addEventListener('click', event => event.currentTarget.dataset.smokeClicked = 'true', { once: true })`);
  await click(await center('.review-document [data-row-anchor-idx="5"] [data-anchor-thread="u-1"]'));
  await waitFor(`document.querySelector('.review-document [data-row-anchor-idx="5"] [data-anchor-thread="u-1"]')?.dataset.smokeClicked === 'true'`, 'mobile row marker click');
}
if (runtimeErrors.length) throw new Error(`Browser runtime errors: ${runtimeErrors.join('; ')}`);
if (!presentation || !focusState.row || focusState.table || !markerHost.gutter || markerHost.insideRow
    || !markerHost.directChildOfWrapper || !markerHost.outsideScroll || !markerHost.hitTestable
    || Math.abs(markerHost.rowY - markerHost.markerY) > 3 || !mobile.lane || !mobile.target || !mobile.hitTestable) {
  throw new Error(`Table overflow, focus or gutter contract regressed: ${JSON.stringify({ presentation, focusState, markerHost, mobile })}`);
}

console.log(JSON.stringify({
  ok: true,
  rowAnchors: anchors.map(anchor => anchor.index),
  editorRef,
  savedAnchor: saved.anchorStart,
  markerAnchoredToTableGutter: true,
}));
socket.close();
