// Offline: node --test web/tests/review-thread-selection.test.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';
import ts from 'typescript';

const source = readFileSync(new URL('../src/review-thread-selection.tsx', import.meta.url), 'utf8');
const compiled = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS, jsx: ts.JsxEmit.ReactJSX } }).outputText;

function mount() {
  const state = [], refs = [], listeners = {};
  let slot = 0, refSlot = 0, mounted = false, pending;
  const react = {
    useState(initial) { const id = slot++; if (!(id in state)) state[id] = initial; return [state[id], value => { state[id] = value; }]; },
    useRef(initial) { const id = refSlot++; return refs[id] ??= { current: initial }; },
    useEffect(callback) { if (!mounted) callback(); }, useLayoutEffect() {},
  };
  const document = { addEventListener(type, fn) { listeners[type] = fn; }, removeEventListener() {},
    createElement() { return {}; }, body: { appendChild() {} } };
  const window = { getSelection: () => selection, setTimeout(fn) { pending = fn; return 1; }, clearTimeout() { pending = undefined; },
    addEventListener() {}, removeEventListener() {}, innerWidth: 800, innerHeight: 600 };
  const text = { nodeType: 1, contains(node) { return node === this || node === content; }, closest(selector) { return selector === '.review-thread-text' ? this : null; } };
  const content = { nodeType: 3, parentElement: text };
  const card = { isConnected: true, dataset: { threadId: 't-1' }, hasAttribute: name => name === 'data-open' };
  text.closest = selector => selector === '.review-thread-text' ? text : selector === '.review-thread[data-thread-id][data-open]' ? card : null;
  const root = { contains: node => node === card };
  const range = { commonAncestorContainer: content, startContainer: content, endContainer: content, startOffset: 0, endOffset: 5,
    cloneRange() { return this; }, getBoundingClientRect() { return { left: 100, top: 120 }; } };
  const selection = { isCollapsed: false, rangeCount: 1, getRangeAt: () => range, toString: () => 'first\r\nsecond',
    removeAllRanges() { this.isCollapsed = true; } };
  let copied = '', copyPromise = Promise.resolve();
  const navigator = { clipboard: { writeText(value) { copied = value; return copyPromise; } } };
  const exports = {};
  vm.runInNewContext(compiled, { exports, document, window, navigator, Node: { ELEMENT_NODE: 1 },
    require(id) { if (id === 'react') return react; if (id === 'react/jsx-runtime') return { jsx: (type, props) => ({ type, props }), jsxs: (type, props) => ({ type, props }) };
      if (id.endsWith('.css')) return {}; throw new Error(id); } });
  const quotes = [];
  const props = { rootRef: { current: root }, complete: false, onQuote: (...args) => quotes.push(args) };
  function render() { slot = 0; refSlot = 0; const result = exports.ReviewThreadSelection(props); mounted = true; return result; }
  return { exports, props, render, listeners, selection, range, card, root, text, content, quotes, navigator,
    flushSelection() { listeners.selectionchange(); pending?.(); },
    get copied() { return copied; }, set copyPromise(promise) { copyPromise = promise; } };
}

test('quotes normalize newlines and preserve all existing draft separators', () => {
  const { exports } = mount();
  for (const [draft, separator] of [['', ''], ['Draft', '\n\n'], ['Draft\n', '\n'], ['Draft\n\n', '']]) {
    const next = exports.appendThreadQuote(draft, 'first\r\nsecond\n\nlast');
    assert.equal(next, `${draft}${separator}> first\n> second\n> \n> last\n\n`);
    assert.equal(exports.appendThreadQuote(next, 'again'), `${next}> again\n\n`);
  }
  assert.equal(exports.appendThreadQuote('', '<img onerror=alert(1)>'), '> <img onerror=alert(1)>\n\n');
});

test('only a selection inside one open message can show actions', () => {
  const app = mount();
  app.render();
  assert.equal(app.exports.getThreadTextSelection(app.root, app.selection)?.threadId, 't-1');
  app.selection.toString = () => '  ';
  assert.equal(app.exports.getThreadTextSelection(app.root, app.selection), null);
  app.selection.toString = () => 'valid';
  app.range.endContainer = { nodeType: 1 };
  assert.equal(app.exports.getThreadTextSelection(app.root, app.selection), null);
  app.range.endContainer = app.content;
  app.root.contains = () => false;
  assert.equal(app.exports.getThreadTextSelection(app.root, app.selection), null);
});

test('copy uses raw selection, late completion keeps newer selection, and errors are dismissible', async () => {
  const app = mount();
  app.render(); app.flushSelection();
  let actions = app.render();
  assert.equal(actions.props.hidden, false);
  const [copy, quote, status] = actions.props.children;
  copy.props.onClick();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(app.copied, 'first\r\nsecond');
  assert.equal(app.render().props.hidden, true);
  app.flushSelection(); actions = app.render();
  app.navigator.clipboard.writeText = () => Promise.reject(new Error('Denied'));
  actions.props.children[0].props.onClick();
  await new Promise(resolve => setImmediate(resolve));
  assert.match(app.render().props.children[2].props.children, /Copy failed/);
  let stopped = false;
  app.listeners.keydown({ key: 'Escape', preventDefault() {}, stopImmediatePropagation() { stopped = true; } });
  assert.equal(stopped, true);
  assert.equal(app.render().props.hidden, true);
  assert.equal(status.props.children, '');
  assert.equal(quote.props.disabled, false);
});

test('late clipboard completion does not dismiss a newer selection', async () => {
  const app = mount();
  app.render(); app.flushSelection();
  let finish;
  app.copyPromise = new Promise(resolve => { finish = resolve; });
  app.render().props.children[0].props.onClick();
  app.range.endOffset = 4;
  app.listeners.selectionchange();
  app.listeners.selectionchange();
  app.flushSelection();
  assert.equal(app.render().props.hidden, false);
  finish();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(app.render().props.hidden, false);
});

test('quote emits thread id and raw text, clears selection, and disables on completion', () => {
  const app = mount();
  app.render(); app.flushSelection();
  app.render().props.children[1].props.onClick();
  assert.deepEqual(app.quotes, [['t-1', 'first\r\nsecond']]);
  assert.equal(app.selection.isCollapsed, true);
  assert.equal(app.render().props.hidden, true);
  app.selection.isCollapsed = false;
  app.props.complete = true;
  app.flushSelection();
  assert.equal(app.render().props.children[1].props.disabled, true);
});
