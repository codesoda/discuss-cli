import { useImperativeHandle, useLayoutEffect, useRef, useState, type KeyboardEvent, type MouseEvent, type ReactNode, type Ref } from 'react';
import { createPortal } from 'react-dom';
import { Button } from './siteplane/components/button';
import { anchorBreadcrumb, anchorElement, anchorIndex, anchorSnippet, closestAnchor, selectedAnchorRange, type AnchorRange } from './markdown-anchors';
import { highlightReviewCode } from './review-prism';
import type { ImageAnchor } from './review-anchors';
import type { ReviewFile } from './review-model';
import type { ReviewProposalPreview } from './review-proposals';
import { isDiffFileHeading, prepareReviewDiff } from './review-diff';
import { installImageReview, type ImageReviewHandle } from './review-image';
import './review-document.css';
import './review-diff.css';

export interface DocumentAnchor extends AnchorRange {
  snippet: string;
  breadcrumb: string;
}

interface AnchoredThread {
  id: string;
  anchorStart: number;
  anchorEnd: number;
  orphaned?: boolean;
  imageAnchor?: ImageAnchor;
}

export interface ReviewDocumentHandle {
  jumpTo(index: number): boolean;
  jumpToImageThread(id: string): boolean;
  anchorAt(target: Element): DocumentAnchor | null;
}

interface ReviewDocumentProps {
  ref?: Ref<ReviewDocumentHandle>;
  fileId: string;
  kind: ReviewFile['kind'];
  html: string;
  acceptFirstPaint: boolean;
  complete: boolean;
  foldSections: boolean;
  editing?: boolean;
  onEditBlock?(target: HTMLElement, index: number): void;
  onDocumentPrepared?(): void;
  proposalPreview?: ReviewProposalPreview;
  diffFileAction?: ReactNode;
  threads: readonly AnchoredThread[];
  activeThreadId?: string;
  imageDraft?: ImageAnchor;
  onComment(anchor: DocumentAnchor): void;
  onImageComment(anchor: ImageAnchor): void;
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
    const heading = isDiffFileHeading(anchor);
    const label = heading ? `Start a thread on ${anchor.querySelector('code')?.textContent || 'the file'} itself, not a particular line` : `Comment on block ${index}`;
    const add = makeControl(root.ownerDocument, 'review-add-anchor', label, { anchorComment: String(index) });
    if (heading) add.innerHTML = '<svg class="review-diff-comment-icon" viewBox="0 0 16 16" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"><path d="M2 2.5h12v8H8l-3.5 3v-3H2z"/></svg>';
    else add.textContent = '+';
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

function syncThreadControls(root: Element, threads: readonly AnchoredThread[], activeThreadId: string | undefined, complete: boolean, editing: boolean) {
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
    if (add) {
      add.disabled = complete;
      if (!add.querySelector('svg')) {
        const editBlock = editing && !controls.closest('tr');
        add.textContent = editBlock ? 'Edit' : '+';
        add.setAttribute('aria-label', `${editBlock ? 'Edit block' : 'Comment on block'} ${index}`);
      }
    }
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

function clearProposalPreview(root: Element) {
  root.querySelectorAll('.review-proposal-old').forEach(el => el.classList.remove('review-proposal-old', 'review-proposal-kept'));
  root.querySelectorAll('.review-proposal-card').forEach(el => el.remove());
}

function mountProposalPreview(root: Element, preview: ReviewProposalPreview) {
  for (const hunk of preview.hunks) {
    const oldBlocks = hunk.oldAnchorIndices.map(index => anchorElement(root, index)).filter((el): el is Element => !!el);
    const after = oldBlocks.at(-1) ?? (hunk.insertAfter > 0 ? anchorElement(root, hunk.insertAfter) : null);
    const summary = after?.closest('summary');
    const card = root.ownerDocument.createElement(after?.tagName === 'LI' && !after.closest('.table-wrap') ? 'li' : 'div');
    card.className = 'review-proposal-card';
    card.dataset.discussDecoration = '';
    card.dataset.proposalHunk = String(hunk.id);
    const head = root.ownerDocument.createElement('div');
    head.className = 'review-proposal-card-head';
    const label = root.ownerDocument.createElement('span');
    const removing = !hunk.newMarkdown.trim();
    label.textContent = removing ? 'Removes the block above' : oldBlocks.length ? 'Replaces the block above' : 'Adds';
    head.append(label);
    for (const choice of ['use', 'skip'] as const) {
      const button = root.ownerDocument.createElement('button');
      button.type = 'button';
      button.dataset.proposalChoice = choice;
      button.textContent = choice === 'use' ? 'Use' : 'Skip';
      head.append(button);
    }
    const body = root.ownerDocument.createElement('div');
    body.className = removing ? 'review-proposal-empty' : 'review-proposal-new';
    if (removing) body.textContent = 'This block will be removed.';
    else {
      // This is the server's Comrak-rendered HTML, as for the main document.
      // Remove its stamps so it cannot become a selectable review anchor or duplicate an ID.
      const template = root.ownerDocument.createElement('template');
      template.innerHTML = hunk.newHtml || '';
      template.content.querySelectorAll('[data-anchor-idx]').forEach(el => el.removeAttribute('data-anchor-idx'));
      template.content.querySelectorAll('[id]').forEach(el => el.removeAttribute('id'));
      body.append(template.content);
    }
    card.append(head, body);
    if (summary) {
      const section = summary.parentElement;
      if (section instanceof HTMLDetailsElement) section.open = true;
      summary.after(card);
    } else if (after) (after.closest('.table-wrap') ?? after).after(card);
    else root.prepend(card);
  }
}

function updateProposalPreview(root: Element, preview: ReviewProposalPreview) {
  for (const hunk of preview.hunks) {
    const use = !preview.skipped.includes(hunk.id);
    for (const index of hunk.oldAnchorIndices) {
      const block = anchorElement(root, index);
      block?.classList.add('review-proposal-old');
      block?.classList.toggle('review-proposal-kept', !use);
    }
    const card = Array.from(root.querySelectorAll<HTMLElement>('.review-proposal-card'))
      .find(el => el.dataset.proposalHunk === String(hunk.id));
    card?.classList.toggle('review-proposal-skipped', !use);
    const empty = card?.querySelector('.review-proposal-empty');
    if (empty) empty.textContent = use ? 'This block will be removed.' : 'This block stays.';
    for (const button of card?.querySelectorAll<HTMLButtonElement>('[data-proposal-choice]') ?? []) {
      button.disabled = preview.busy;
      button.setAttribute('aria-pressed', String((button.dataset.proposalChoice === 'use') === use));
    }
  }
}

/** Keep the server-owned document isolated from React's reconciliation. */
export function ReviewDocument({ ref, fileId, kind, html, acceptFirstPaint, threads, activeThreadId, complete, foldSections,
  editing = false, onEditBlock, onDocumentPrepared, proposalPreview, diffFileAction, imageDraft, onComment, onImageComment, onOpenThread }: ReviewDocumentProps) {
  const host = useRef<HTMLDivElement>(null);
  const node = useRef<HTMLElement>(null);
  const imageReview = useRef<ImageReviewHandle | null>(null);
  const mountedProposal = useRef<{ root: Element; key: string; ids: string } | null>(null);
  const callbacks = useRef({ onImageComment, onOpenThread, onDocumentPrepared });
  callbacks.current = { onImageComment, onOpenThread, onDocumentPrepared };
  const [selection, setSelection] = useState<ReturnType<typeof selectedAnchorRange>>(null);
  const [diffActionHost, setDiffActionHost] = useState<HTMLElement | null>(null);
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
  }, jumpToImageThread: id => imageReview.current?.jumpToThread(id) ?? false, anchorAt(target) {
    const root = node.current;
    if (!root || target.closest('a, button, input, textarea, select, summary, [data-discuss-decoration]')) return null;
    const anchor = closestAnchor(root, target);
    const index = anchor && anchorIndex(anchor);
    if (!anchor || !index || isDiffFileHeading(anchor)) return null;
    return { startIdx: index, endIdx: index, lineRange: null, snippet: anchorSnippet(root, index, index),
      breadcrumb: anchorBreadcrumb(root, anchor) };
  } }), []);

  useLayoutEffect(() => {
    const original = node.current ?? document.getElementById('doc-content');
    const section = original ?? document.createElement('section');
    const reuse = acceptFirstPaint && original !== null && node.current === null;
    node.current = section;
    section.id = 'doc-content';
    if (section.parentElement !== host.current) host.current?.append(section);
    if (!reuse) section.innerHTML = html;
    mountedProposal.current = null;
    section.classList.remove('review-diff');
    // A remote refresh changes only source-owned DOM. Clear any selection that
    // belonged to the previous set of anchors, without touching native selection.
    setSelection(null);
    setDiffActionHost(null);
    if (kind === 'image') {
      const image = installImageReview(section, {
        onComment: anchor => callbacks.current.onImageComment(anchor),
        onOpenThread: id => callbacks.current.onOpenThread(id),
      });
      imageReview.current = image;
      return () => { image?.dispose(); imageReview.current = null; };
    }
    if (kind === 'diff') {
      prepareReviewDiff(section);
      const heading = section.querySelector('.review-diff-file-heading');
      if (heading) {
        const actionHost = section.ownerDocument.createElement('span');
        actionHost.className = 'review-diff-file-action';
        actionHost.dataset.discussDecoration = '';
        heading.append(actionHost);
        setDiffActionHost(actionHost);
      }
    }
    if (foldSections) foldHeadingSections(section);
    highlightReviewCode(section);
    mountCodeLineControls(section);
    mountAnchorControls(section);
    (window as MermaidWindow).__discussRenderMermaid?.();
    callbacks.current.onDocumentPrepared?.();
  }, [fileId, kind, html, acceptFirstPaint, foldSections]);

  useLayoutEffect(() => {
    const root = node.current;
    if (!root) return;
    if (!proposalPreview || kind !== 'markdown' || complete) {
      clearProposalPreview(root);
      mountedProposal.current = null;
      return;
    }
    const ids = proposalPreview.hunks.map(hunk => hunk.id).join(',');
    if (mountedProposal.current?.root !== root || mountedProposal.current.key !== proposalPreview.key || mountedProposal.current.ids !== ids) {
      clearProposalPreview(root);
      mountProposalPreview(root, proposalPreview);
      mountedProposal.current = { root, key: proposalPreview.key, ids };
      root.querySelector('.review-proposal-old, .review-proposal-card')?.scrollIntoView({ block: 'center', behavior: 'smooth' });
    }
    updateProposalPreview(root, proposalPreview);
  });

  useLayoutEffect(() => {
    if (kind === 'image') imageReview.current?.update(threads, activeThreadId, imageDraft, complete);
    else if (node.current) syncThreadControls(node.current, threads, activeThreadId, complete, editing);
  }, [fileId, kind, html, acceptFirstPaint, foldSections, threads, activeThreadId, complete, editing, imageDraft]);

  useLayoutEffect(() => {
    if (complete || editing || kind === 'image' || kind === 'html') return;
    function readSelection() {
      const root = node.current;
      const native = window.getSelection();
      const inPreview = (node: Node | null) => (node instanceof Element ? node : node?.parentElement)?.closest('.review-proposal-card');
      const selection = root && !inPreview(native?.anchorNode ?? null) && !inPreview(native?.focusNode ?? null)
        ? selectedAnchorRange(root, native) : null;
      if (root && selection && kind === 'diff' && selection.startIdx === selection.endIdx) {
        const anchor = anchorElement(root, selection.startIdx);
        if (anchor && isDiffFileHeading(anchor)) { setSelection(null); return; }
      }
      setSelection(selection);
    }
    document.addEventListener('selectionchange', readSelection);
    return () => document.removeEventListener('selectionchange', readSelection);
  }, [complete, editing, kind]);

  function comment(range: AnchorRange) {
    const root = node.current;
    const anchor = root && anchorElement(root, range.startIdx);
    if (!root || !anchor || complete) return;
    onComment({ ...range, snippet: anchorSnippet(root, range.startIdx, range.endIdx), breadcrumb: anchorBreadcrumb(root, anchor) });
  }

  function commentOnCodeLine(target: Element): boolean {
    const root = node.current;
    const row = target.closest<HTMLElement>('[data-anchor-line]');
    if (!root || !row || complete || editing || target.closest('.review-proposal-card')) return false;
    const anchor = closestAnchor(root, row);
    const index = anchor && anchorIndex(anchor);
    if (!index) return false;
    const line = Number(row.dataset.anchorLine);
    comment({ startIdx: index, endIdx: index, lineRange: { start: line, end: line } });
    return true;
  }

  function onKeyDown(event: KeyboardEvent) {
    if (event.key !== 'Enter' && event.key !== ' ') return;
    if (event.target instanceof Element && !event.target.closest('.review-proposal-card') && commentOnCodeLine(event.target)) event.preventDefault();
  }

  function onClick(event: MouseEvent) {
    const root = node.current;
    if (!root || !(event.target instanceof Element)) return;
    const target = event.target;
    const proposalCard = target.closest<HTMLElement>('.review-proposal-card');
    if (proposalCard) {
      const choice = target.closest<HTMLButtonElement>('[data-proposal-choice]')?.dataset.proposalChoice;
      if (choice && proposalPreview) proposalPreview.onChoose(Number(proposalCard.dataset.proposalHunk), choice === 'use');
      return;
    }
    const threadId = target.closest<HTMLElement>('[data-anchor-thread]')?.dataset.anchorThread;
    if (threadId) { onOpenThread(threadId); return; }
    if (complete) return;
    if (commentOnCodeLine(target)) { event.preventDefault(); return; }
    const explicit = target.closest<HTMLElement>('[data-anchor-comment]')?.dataset.anchorComment;
    if (explicit) {
      const index = Number(explicit);
      const anchor = anchorElement(root, index);
      if (editing && anchor instanceof HTMLElement && anchor.tagName !== 'TR') onEditBlock?.(anchor, index);
      else comment({ startIdx: index, endIdx: index, lineRange: null });
      return;
    }
    if (editing) {
      if (target.closest('button, input, select, textarea, [contenteditable="true"]') || window.getSelection()?.toString().trim()) return;
      const anchor = closestAnchor(root, target);
      const index = anchor && anchorIndex(anchor);
      if (index && anchor instanceof HTMLElement && anchor.tagName !== 'TR') {
        event.preventDefault();
        onEditBlock?.(anchor, index);
      }
      return;
    }
    // Keep desktop paragraph clicks; touch users have an explicit control.
    if (matchMedia('(pointer: coarse), (max-width: 1023px)').matches ||
        target.closest('a, button, input, select, textarea, summary') || window.getSelection()?.toString().trim()) return;
    const anchor = closestAnchor(root, target);
    const index = anchor && anchorIndex(anchor);
    if (!anchor || !index || isDiffFileHeading(anchor)) return;
    const exact = threads.find(thread => !thread.orphaned && thread.anchorStart === index);
    const inRange = exact ?? threads.find(thread => !thread.orphaned && thread.anchorStart <= index && thread.anchorEnd >= index);
    if (inRange) onOpenThread(inRange.id);
    else comment({ startIdx: index, endIdx: index, lineRange: null });
  }

  return <>
    <div className="review-document" ref={host} onClick={onClick} onKeyDown={onKeyDown} />
    {diffActionHost && diffFileAction && createPortal(diffFileAction, diffActionHost)}
    {selection && !complete && !editing && <Button className="review-selection-action" size="sm" type="button"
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
