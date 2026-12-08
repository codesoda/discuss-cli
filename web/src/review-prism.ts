import Prism from 'prismjs';
import 'prismjs/plugins/diff-highlight/prism-diff-highlight';
import 'prismjs/plugins/line-numbers/prism-line-numbers';
import 'prismjs/plugins/diff-highlight/prism-diff-highlight.css';
import 'prismjs/plugins/line-numbers/prism-line-numbers.css';
import { aliases, grammarOrder, grammars } from 'virtual:discuss-prism-grammars';

Prism.manual = true;
// Present in Prism 1.30; the upstream types omit this public utility.
const getLanguage = (Prism.util as typeof Prism.util & { getLanguage(element: Element): string }).getLanguage;
const loaded = new Set(['markup', 'css', 'clike', 'javascript']);

function loadGrammar(name: string) {
  const language = Object.hasOwn(aliases, name) ? aliases[name] : name;
  if (!Object.hasOwn(grammarOrder, language)) return;
  for (const dependency of grammarOrder[language]) {
    if (!loaded.has(dependency)) {
      grammars[dependency](Prism);
      loaded.add(dependency);
    }
  }
}

function plainDiff(code: Element, language: string) {
  if (language !== 'diff' && !language.startsWith('diff-')) return;
  if (code.querySelector('.token.inserted-sign, .token.inserted, .token.deleted-sign, .token.deleted, .token.coord')) return;
  const text = code.textContent ?? '';
  const lineNumbers = code.querySelector('.line-numbers-rows');
  const doc = code.ownerDocument;
  const content = doc.createDocumentFragment();
  const lines = text.split('\n');
  lines.forEach((line, index) => {
    const row = doc.createElement('span');
    row.className = 'diff-line ' + (line.startsWith('@@') ? 'diff-line-hunk'
      : line.startsWith('+') && !line.startsWith('+++') ? 'diff-line-add'
      : line.startsWith('-') && !line.startsWith('---') ? 'diff-line-delete'
      : 'diff-line-context');
    row.textContent = line;
    if (index > 0) content.append('\n');
    content.append(row);
  });
  if (lineNumbers) content.append(lineNumbers);
  code.replaceChildren(content);
}

/** Decorate only newly mounted document markup. Repeat on source/file changes, not thread events. */
export function highlightReviewCode(root: Element) {
  for (const pre of root.querySelectorAll('pre')) {
    if (pre.classList.contains('no-line-numbers')) continue;
    const code = pre.querySelector(':scope > code');
    if (!code) continue;
    const language = getLanguage(code);
    if (language === 'mermaid') continue;
    for (const dependency of (code.getAttribute('data-dependencies')
      ?? pre.getAttribute('data-dependencies') ?? '').split(',')) {
      loadGrammar(dependency.trim());
    }
    pre.classList.add('line-numbers');
    if (language.startsWith('diff-')) {
      loadGrammar('diff');
      loadGrammar(language.slice(5));
    } else {
      loadGrammar(language);
    }
    Prism.highlightElement(code);
    plainDiff(code, language);
  }
}
