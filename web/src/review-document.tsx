import { useImperativeHandle, useLayoutEffect, useRef, useState, type KeyboardEvent, type MouseEvent, type Ref } from 'react';
import { Button } from './siteplane/components/button';
import { anchorBreadcrumb, anchorElement, anchorIndex, anchorSnippet, closestAnchor, selectedAnchorRange, type AnchorRange } from './markdown-anchors';
import { highlightReviewCode } from './review-prism';
import './review-document.css';

export interface DocumentAnchor extends AnchorRange {
  snippet: string;
  breadcrumb: string;
}

interface AnchoredThread {
  id: string;
  anchorStart: number;
  anchorEnd: number;
  orphaned?: boolean;
}

export interface ReviewDocumentHandle {
  jumpTo(index: number): boolean;
}

interface ReviewDocumentProps {
  ref?: Ref<ReviewDocumentHandle>;
  fileId: string;
  html: string;
  acceptFirstPaint: boolean;
  complete: boolean;
  foldSections: boolean;
  threads: readonly AnchoredThread[];
  activeThreadId?: string;
  onComment(anchor: DocumentAnchor): void;
  onOpenThread(threadId: string): void;
}

type MermaidWindow = Window & { __discussRenderMermaid?: () => void };

function makeControl(doc: Document, className: string, label: string, data: Record<string, string>) {
  const control = doc.createElement('button');
  control.type = 'button';
  control.className = className;
  control.setAttribute('aria-label', label);
  Object.assign(control.dataset, data);
  return control;
}

function mountAnchorControls(root: Element) {
  for (const anchor of root.querySelectorAll('[data-anchor-idx]')) {
    const index = anchorIndex(anchor);
    if (index === null) continue;
    const cell = anchor.tagName === 'TR' ? anchor.firstElementChild : null;
    const host = cell ?? anchor;
    host.classList.add(cell ? 'review-anchor-cell' : 'review-anchor-host');
    const controls = root.ownerDocument.createElement('span');
    controls.className = 'review-anchor-actions';
    controls.dataset.discussDecoration = '';
    controls.dataset.anchorActions = String(index);
    const add = makeControl(root.ownerDocument, 'review-add-anchor', `Comment on block ${index}`, { anchorComment: String(index) });
    add.textContent = '+';
    controls.append(add);
    host.append(controls);
  }
}

function mountCodeLineControls(root: Element) {
  for (const gutter of root.querySelectorAll('.line-numbers-rows')) {
    const anchor = closestAnchor(root, gutter);
    const index = anchor && anchorIndex(anchor);
    if (!index) continue;
    gutter.removeAttribute('aria-hidden');
    Array.from(gutter.children).forEach((row, position) => {
      if (!(row instanceof HTMLElement)) return;
      row.dataset.anchorLine = String(position + 1);
      row.setAttribute('role', 'button');
      row.setAttribute('aria-label', `Comment on line ${position + 1} in block ${index}`);
      row.tabIndex = 0;
    });
  }
}

function foldHeadingSections(root: Element) {
  const doc = root.ownerDocument;
  for (const level of ['h2', 'h1']) {
    const boundary = level === 'h1' ? 'h1' : 'h1, h2';
    for (const heading of root.querySelectorAll(`:scope > ${level}`)) {
      const section = doc.createElement('details');
      section.className = 'review-fold-section';
      section.open = true;
      const summary = doc.createElement('summary');
      heading.before(section);
      summary.append(heading);
      section.append(summary);
      for (let sibling = section.nextSibling; sibling; sibling = section.nextSibling) {
        if (sibling instanceof Element && sibling.matches(boundary)) break;
        section.append(sibling);
      }
    }
  }
}

function syncThreadControls(root: Element, threads: readonly AnchoredThread[], activeThreadId: string | undefined, complete: boolean) {
  const byAnchor = new Map<number, AnchoredThread[]>();
  for (const thread of threads) {
    if (thread.orphaned) continue;
    const anchored = byAnchor.get(thread.anchorStart) ?? [];
    anchored.push(thread);
    byAnchor.set(thread.anchorStart, anchored);
  }
  for (const controls of root.querySelectorAll<HTMLElement>('[data-anchor-actions]')) {
    const index = Number(controls.dataset.anchorActions);
    const desired = byAnchor.get(index) ?? [];
    const add = controls.querySelector<HTMLButtonElement>('[data-anchor-comment]');
    if (add) add.disabled = complete;
    const existing = new Map(Array.from(controls.querySelectorAll<HTMLButtonElement>('[data-anchor-thread]'))
      .map(button => [button.dataset.anchorThread, button]));
    for (const [position, thread] of desired.entries()) {
      const marker = existing.get(thread.id) ?? makeControl(root.ownerDocument, 'review-anchor-marker',
        `Open comment ${position + 1} on block ${index}`, { anchorThread: thread.id });
      existing.delete(thread.id);
      marker.textContent = String(position + 1);
      marker.setAttribute('aria-label', `Open comment ${position + 1} on block ${index}`);
      marker.setAttribute('aria-current', thread.id === activeThreadId ? 'true' : 'false');
      if (!marker.isConnected) controls.append(marker);
    }
    for (const marker of existing.values()) marker.remove();
  }
}

/** Keep the server-owned document isolated from React's reconciliation. */
export function ReviewDocument({ ref, fileId, html, acceptFirstPaint, threads, activeThreadId, complete, foldSections, onComment, onOpenThread }: ReviewDocumentProps) {
  const host = useRef<HTMLDivElement>(null);
  const node = useRef<HTMLElement>(null);
  const [selection, setSelection] = useState<ReturnType<typeof selectedAnchorRange>>(null);
  useImperativeHandle(ref, () => ({ jumpTo(index) {
    const target = node.current && anchorElement(node.current, index);
    if (!(target instanceof HTMLElement)) return false;
    for (let details = target.closest('details:not([open])'); details instanceof HTMLDetailsElement; details = details.parentElement?.closest('details:not([open])') ?? null) {
      details.open = true;
    }
    target.tabIndex = -1;
    target.focus({ preventScroll: true });
    target.scrollIntoView({ block: 'center', inline: 'nearest' });
    return true;
  } }), []);

  useLayoutEffect(() => {
    const original = node.current ?? document.getElementById('doc-content');
    const section = original ?? document.createElement('section');
    const reuse = acceptFirstPaint && original !== null && node.current === null;
    node.current = section;
    section.id = 'doc-content';
    if (section.parentElement !== host.current) host.current?.append(section);
    if (!reuse) section.innerHTML = html;
    if (foldSections) foldHeadingSections(section);
    highlightReviewCode(section);
    mountCodeLineControls(section);
    mountAnchorControls(section);
    (window as MermaidWindow).__discussRenderMermaid?.();
    // A remote refresh changes only source-owned DOM. Clear any selection that
    // belonged to the previous set of anchors, without touching native selection.
    setSelection(null);
  }, [fileId, html, acceptFirstPaint, foldSections]);

  useLayoutEffect(() => {
    if (node.current) syncThreadControls(node.current, threads, activeThreadId, complete);
  }, [fileId, html, acceptFirstPaint, foldSections, threads, activeThreadId, complete]);

  useLayoutEffect(() => {
    if (complete) return;
    function readSelection() {
      const root = node.current;
      setSelection(root ? selectedAnchorRange(root, window.getSelection()) : null);
    }
    document.addEventListener('selectionchange', readSelection);
    return () => document.removeEventListener('selectionchange', readSelection);
  }, [complete]);

  function comment(range: AnchorRange) {
    const root = node.current;
    const anchor = root && anchorElement(root, range.startIdx);
    if (!root || !anchor || complete) return;
    onComment({ ...range, snippet: anchorSnippet(root, range.startIdx, range.endIdx), breadcrumb: anchorBreadcrumb(root, anchor) });
  }

  function commentOnCodeLine(target: Element): boolean {
    const root = node.current;
    const row = target.closest<HTMLElement>('[data-anchor-line]');
    if (!root || !row || complete) return false;
    const anchor = closestAnchor(root, row);
    const index = anchor && anchorIndex(anchor);
    if (!index) return false;
    const line = Number(row.dataset.anchorLine);
    comment({ startIdx: index, endIdx: index, lineRange: { start: line, end: line } });
    return true;
  }

  function onKeyDown(event: KeyboardEvent) {
    if (event.key !== 'Enter' && event.key !== ' ') return;
    if (event.target instanceof Element && commentOnCodeLine(event.target)) event.preventDefault();
  }

  function onClick(event: MouseEvent) {
    const root = node.current;
    if (!root || !(event.target instanceof Element)) return;
    const target = event.target;
    const threadId = target.closest<HTMLElement>('[data-anchor-thread]')?.dataset.anchorThread;
    if (threadId) { onOpenThread(threadId); return; }
    if (complete) return;
    if (commentOnCodeLine(target)) { event.preventDefault(); return; }
    const explicit = target.closest<HTMLElement>('[data-anchor-comment]')?.dataset.anchorComment;
    if (explicit) {
      const index = Number(explicit);
      comment({ startIdx: index, endIdx: index, lineRange: null });
      return;
    }
    // Keep desktop paragraph clicks; touch users have an explicit control.
    if (matchMedia('(pointer: coarse), (max-width: 1023px)').matches ||
        target.closest('a, button, input, select, textarea, summary') || window.getSelection()?.toString().trim()) return;
    const anchor = closestAnchor(root, target);
    const index = anchor && anchorIndex(anchor);
    if (!index) return;
    const exact = threads.find(thread => !thread.orphaned && thread.anchorStart === index);
    const inRange = exact ?? threads.find(thread => !thread.orphaned && thread.anchorStart <= index && thread.anchorEnd >= index);
    if (inRange) onOpenThread(inRange.id);
    else comment({ startIdx: index, endIdx: index, lineRange: null });
  }

  return <>
    <div className="review-document" ref={host} onClick={onClick} onKeyDown={onKeyDown} />
    {selection && !complete && <Button className="review-selection-action" size="sm" type="button"
      style={{ inlineSize: 160, top: Math.min(window.innerHeight - 52, Math.max(8, selection.rect.bottom + 6)),
        left: Math.min(window.innerWidth - 166, Math.max(6, selection.rect.right - 160)) }}
      onMouseDown={event => event.preventDefault()}
      onClick={() => {
        const { startIdx, endIdx, lineRange } = selection;
        comment({ startIdx, endIdx, lineRange });
        window.getSelection()?.removeAllRanges();
        setSelection(null);
      }}>Comment on selection</Button>}
  </>;
}
