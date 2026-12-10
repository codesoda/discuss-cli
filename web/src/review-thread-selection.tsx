import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from 'react';
import './review-thread-selection.css';

export interface ReviewThreadSelectionProps {
  /** The thread-list element; each open card needs data-thread-id and data-open. */
  rootRef: RefObject<HTMLElement | null>;
  complete: boolean;
  /** Append the selected raw text to this thread’s follow-up draft. */
  onQuote(threadId: string, selectedText: string): void;
}

type SelectedText = { threadId: string; text: string; range: Range; card: HTMLElement; rect: DOMRect };

/** Append to the current composer draft (not a stale closure or a new blank draft). */
export function appendThreadQuote(draft: string, text: string): string {
  const separator = draft ? (draft.endsWith('\n\n') ? '' : draft.endsWith('\n') ? '\n' : '\n\n') : '';
  return draft + separator + text.replace(/\r\n?/g, '\n').split('\n').map(line => `> ${line}`).join('\n') + '\n\n';
}

/** Only a selection fully inside one open thread message is actionable. */
export function getThreadTextSelection(root: HTMLElement, selection: Selection | null): SelectedText | null {
  if (!selection || selection.isCollapsed || !selection.rangeCount) return null;
  const range = selection.getRangeAt(0);
  const element = range.commonAncestorContainer.nodeType === Node.ELEMENT_NODE
    ? range.commonAncestorContainer as Element : range.commonAncestorContainer.parentElement;
  const textNode = element?.closest('.review-thread-text');
  const card = textNode?.closest<HTMLElement>('.review-thread[data-thread-id][data-open]');
  if (!textNode || !card || !root.contains(card) || !textNode.contains(range.startContainer)
    || !textNode.contains(range.endContainer)) return null;
  const text = selection.toString();
  if (!text.trim()) return null;
  return { threadId: card.dataset.threadId!, text, range: range.cloneRange(), card, rect: range.getBoundingClientRect() };
}

async function copyThreadText(text: string): Promise<void> {
  if (navigator.clipboard?.writeText) return navigator.clipboard.writeText(text);
  const temporary = document.createElement('textarea');
  temporary.value = text;
  temporary.style.position = 'fixed';
  temporary.style.opacity = '0';
  document.body.appendChild(temporary);
  try {
    temporary.select();
    if (!document.execCommand('copy')) throw new Error('Copy failed');
  } finally {
    temporary.remove();
  }
}

/** Mount once near the thread list; no thread content is rendered or mutated here. */
export function ReviewThreadSelection({ rootRef, complete, onQuote }: ReviewThreadSelectionProps) {
  const [selected, setSelected] = useState<SelectedText | null>(null);
  const [error, setError] = useState('');
  const menu = useRef<HTMLDivElement>(null);
  const current = useRef<SelectedText | null>(null);
  const latest = useRef({ complete, onQuote });
  latest.current = { complete, onQuote };

  function show(next: SelectedText | null) {
    current.current = next;
    setSelected(next);
    setError('');
  }

  useEffect(() => {
    let timer: number | undefined;
    function dismiss() { window.clearTimeout(timer); show(null); }
    function onSelectionChange() {
      const selection = window.getSelection();
      const previous = current.current?.range;
      if (previous && selection?.rangeCount && !selection.isCollapsed) {
        const range = selection.getRangeAt(0);
        if (range.startContainer === previous.startContainer && range.startOffset === previous.startOffset
          && range.endContainer === previous.endContainer && range.endOffset === previous.endOffset) return;
      }
      dismiss();
      timer = window.setTimeout(() => show(rootRef.current ? getThreadTextSelection(rootRef.current, window.getSelection()) : null), 80);
    }
    function onPointerDown(event: PointerEvent) {
      if (!menu.current?.contains(event.target as Node)) dismiss();
    }
    function onKeyDown(event: KeyboardEvent) {
      if (event.key !== 'Escape' || !current.current) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      dismiss();
    }
    document.addEventListener('selectionchange', onSelectionChange);
    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKeyDown, true);
    document.addEventListener('scroll', dismiss, true);
    window.addEventListener('resize', dismiss);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener('selectionchange', onSelectionChange);
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown, true);
      document.removeEventListener('scroll', dismiss, true);
      window.removeEventListener('resize', dismiss);
    };
  }, [rootRef]);

  useLayoutEffect(() => {
    if (!selected || !menu.current) return;
    const toolbar = menu.current;
    toolbar.style.left = '0px';
    toolbar.style.top = '0px';
    const origin = toolbar.getBoundingClientRect();
    const dialog = toolbar.closest('[role="dialog"][aria-modal="true"]')?.getBoundingClientRect();
    const left = Math.max((dialog?.left ?? 0) + 8,
      Math.min(selected.rect.left, (dialog?.right ?? window.innerWidth) - origin.width - 8));
    const top = Math.max((dialog?.top ?? 0) + 8,
      Math.min(selected.rect.top - origin.height - 8, (dialog?.bottom ?? window.innerHeight) - origin.height - 8));
    toolbar.style.left = `${left - origin.left}px`;
    toolbar.style.top = `${top - origin.top}px`;
  }, [selected]);

  async function copy() {
    const message = current.current;
    if (!message) return;
    try {
      const copying = copyThreadText(message.text);
      // execCommand selects a temporary textarea; restore the original range.
      if (!navigator.clipboard?.writeText) {
        const selection = window.getSelection();
        selection?.removeAllRanges();
        selection?.addRange(message.range);
      }
      await copying;
      if (current.current === message) show(null);
    } catch {
      if (current.current === message) setError('Copy failed — try again.');
    }
  }

  function quote() {
    const message = current.current;
    if (!message || latest.current.complete || !message.card.isConnected || !message.card.hasAttribute('data-open')
      || message.card.hasAttribute('data-resolved')) {
      show(null);
      return;
    }
    show(null);
    window.getSelection()?.removeAllRanges();
    latest.current.onQuote(message.threadId, message.text);
  }

  return <div ref={menu} className="review-thread-selection" role="group" aria-label="Selected message text"
    hidden={!selected} onPointerDown={event => event.preventDefault()}>
    <button type="button" onClick={() => void copy()}>Copy</button>
    <button type="button" disabled={complete || selected?.card.hasAttribute('data-resolved')} onClick={quote}>Add to chat</button>
    <span role="status">{error}</span>
  </div>;
}
