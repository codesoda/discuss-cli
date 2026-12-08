// Markdown and its anchor indices come from the server. UI controls must not
// restamp the document, or change its exported snippets or selection ranges.
const anchorSelector = '[data-anchor-idx]';
const decorationSelector = '[data-discuss-decoration], .thread-marker, .thread-marker-stack';

export interface AnchorRange {
  startIdx: number;
  endIdx: number;
  lineRange: { start: number; end: number } | null;
}

export function anchorElement(root: Element, index: number): Element | null {
  return root.querySelector(`[data-anchor-idx="${index}"]`);
}

export function closestAnchor(root: Element, node: Node | null): Element | null {
  const element = node?.nodeType === 1 ? node as Element : node?.parentElement;
  const anchor = element?.closest(anchorSelector);
  return anchor && root !== anchor && root.contains(anchor) ? anchor : null;
}

export function anchorIndex(anchor: Element): number | null {
  const raw = anchor.getAttribute('data-anchor-idx');
  if (!raw || !/^\d+$/.test(raw)) return null;
  const index = Number(raw);
  return Number.isSafeInteger(index) && index > 0 ? index : null;
}

function anchorText(anchor: Element): string {
  const clone = anchor.cloneNode(true) as Element;
  clone.querySelectorAll(decorationSelector).forEach(node => node.remove());
  return clone.textContent?.trim() ?? '';
}

export function anchorSnippet(root: Element, startIdx: number, endIdx: number): string {
  const parts: string[] = [];
  for (let index = startIdx; index <= endIdx; index++) {
    const anchor = anchorElement(root, index);
    if (anchor) parts.push(anchorText(anchor));
  }
  return parts.join(' / ').replace(/\s+/g, ' ').slice(0, 220);
}

export function anchorBreadcrumb(root: Element, anchor: Element): string {
  const headings: string[] = [];
  for (let element: Element | null = anchor; element && element !== root; element = element.parentElement) {
    let sibling = element.previousElementSibling;
    while (sibling && !/^H[1-5]$/.test(sibling.tagName)) sibling = sibling.previousElementSibling;
    if (sibling) headings.unshift(anchorText(sibling));
  }
  const parts = headings.filter((heading, index) => index === 0 || heading !== headings[index - 1]);
  if (anchor.tagName === 'TR') {
    const section = anchor.parentElement;
    if (section?.tagName === 'THEAD') {
      parts.push('Table header');
    } else if (section) {
      const rows = Array.from(section.children).filter(row => row.tagName === 'TR');
      parts.push(`Table row ${rows.indexOf(anchor) + 1}`);
    }
  }
  return parts.join(' › ');
}

function offsetIn(root: Element, node: Node, offset: number): number | null {
  if (!root.contains(node)) return null;
  const prefix = root.ownerDocument.createRange();
  prefix.selectNodeContents(root);
  prefix.setEnd(node, offset);
  return prefix.toString().length;
}

function lineNumberAt(text: string, offset: number): number {
  let line = 1;
  for (let i = 0; i < offset && i < text.length; i++) {
    if (text.charCodeAt(i) === 10) line++;
  }
  return line;
}

function selectedCodeLines(range: Range, anchor: Element): AnchorRange['lineRange'] {
  const pre = anchor.tagName === 'PRE' ? anchor : anchor.querySelector('pre');
  if (!pre) return null;
  const code = pre.querySelector('code') ?? pre;
  // Measure with a DOM Range, not token element boundaries. Prism may split a
  // line into spans and a native selection may start inside any of them.
  const start = offsetIn(code, range.startContainer, range.startOffset);
  const end = offsetIn(code, range.endContainer, range.endOffset);
  if (start === null || end === null) return null;
  const text = code.textContent ?? '';
  const first = lineNumberAt(text, start);
  const exclusiveNextLine = end > start && text[end - 1] === '\n';
  return { start: first, end: Math.max(first, lineNumberAt(text, end) - Number(exclusiveNextLine)) };
}

/** Read the native selection without clearing it, stopping gestures, or moving focus. */
export function selectedAnchorRange(root: Element, selection: Selection | null): (AnchorRange & { rect: DOMRect }) | null {
  if (!selection || !selection.rangeCount || selection.isCollapsed) return null;
  const range = selection.getRangeAt(0);
  const start = closestAnchor(root, range.startContainer);
  const end = closestAnchor(root, range.endContainer);
  if (!start || !end) return null;
  const first = anchorIndex(start);
  const last = anchorIndex(end);
  if (first === null || last === null) return null;
  return {
    startIdx: Math.min(first, last),
    endIdx: Math.max(first, last),
    lineRange: start === end ? selectedCodeLines(range, start) : null,
    rect: range.getBoundingClientRect(),
  };
}
