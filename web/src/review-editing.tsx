import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { ReviewApiError, reviewJson } from './review-api.ts';
import type { SourceUpdated } from './review-model.ts';
import { Button } from './siteplane/components/button';
import './review-editing.css';

interface BlockResponse {
  markdown: string;
  fileId: string;
  sourceVersion: number;
  lineStart: number;
  lineEnd: number;
  kind: string;
  persisted: boolean;
}
interface Draft {
  fileId: string;
  index: number;
  original?: BlockResponse;
  text: string;
  error: string;
  conflicted: boolean;
}
interface Editor extends Draft {
  original: BlockResponse;
  slot: HTMLElement;
  target: HTMLElement;
  targetDisplay: string;
  saving: boolean;
}
interface EditingOptions {
  activeFileId: string;
  activeVersion: number;
  canEdit: boolean;
  enabled: boolean;
  onSourceUpdated(source: SourceUpdated): void;
}

const conflictMessage = 'This block changed or moved. Your draft is kept; copy it or cancel and reopen the intended block. Saving here is blocked.';
const normalize = (text: string) => text.replace(/\r\n?/g, '\n');
const keyFor = (fileId: string, index: number) => `${fileId}\u0000${index}`;
function sameBlock(a: BlockResponse, b: BlockResponse): boolean {
  return a.fileId === b.fileId && a.kind === b.kind && a.lineStart === b.lineStart
    && a.lineEnd === b.lineEnd && a.markdown === b.markdown;
}
function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : 'The block could not be saved.';
}

/** Only the textarea is React-owned. The server-rendered block remains the rendering authority. */
export function useReviewEditing({ activeFileId, activeVersion, canEdit, enabled, onSourceUpdated }: EditingOptions): {
  editor: ReactNode;
  openBlock(anchor: HTMLElement, index: number): void;
  close(): void;
  sync(): void;
} {
  const [, render] = useState(0);
  const refresh = useCallback(() => render(value => value + 1), []);
  const drafts = useRef(new Map<string, Draft>());
  const inFlight = useRef(new Set<string>());
  const current = useRef<Editor | null>(null);
  const generation = useRef(0);
  const options = useRef({ activeFileId, activeVersion, canEdit, enabled, onSourceUpdated });
  options.current = { activeFileId, activeVersion, canEdit, enabled, onSourceUpdated };

  const detach = useCallback((preserve: boolean) => {
    generation.current++;
    const editor = current.current;
    if (!editor) return;
    current.current = null;
    if (preserve) drafts.current.set(keyFor(editor.fileId, editor.index), {
      fileId: editor.fileId, index: editor.index, original: editor.original,
      text: editor.text, error: editor.error, conflicted: editor.conflicted,
    });
    else drafts.current.delete(keyFor(editor.fileId, editor.index));
    editor.slot.remove();
    if (editor.target.isConnected) editor.target.style.display = editor.targetDisplay;
    refresh();
  }, [refresh]);

  const openBlock = useCallback(async (anchor: HTMLElement, index: number) => {
    const { activeFileId: fileId, canEdit: allowed, enabled: editing } = options.current;
    if (!allowed || !editing || !Number.isSafeInteger(index) || index < 0 || anchor.tagName === 'TR' || !anchor.isConnected) return;
    if (inFlight.current.has(keyFor(fileId, index)) ||
        (current.current?.fileId === fileId && current.current.index === index)) return;
    detach(true);
    const request = ++generation.current;
    const saved = drafts.current.get(keyFor(fileId, index));
    let block: BlockResponse;
    try {
      block = await reviewJson<BlockResponse>(`/api/blocks/${index}?fileId=${encodeURIComponent(fileId)}`);
    } catch (error) {
      // An unavailable block must not silently discard an existing draft.
      if (generation.current === request) {
        drafts.current.set(keyFor(fileId, index), { ...saved, fileId, index,
          text: saved?.text ?? '', error: errorMessage(error), conflicted: saved?.conflicted ?? false });
        refresh();
      }
      return;
    }
    if (generation.current !== request || options.current.activeFileId !== fileId
        || !options.current.canEdit || !options.current.enabled || !anchor.isConnected || block.fileId !== fileId) return;
    const slot = anchor.ownerDocument.createElement('div');
    slot.className = 'review-block-editor-slot';
    anchor.before(slot);
    const targetDisplay = anchor.style.display;
    anchor.style.display = 'none';
    const draft = saved?.original ? saved : undefined;
    const original = saved?.original ?? block;
    const conflicted = !!draft && (!sameBlock(original, block) || draft.conflicted);
    current.current = {
      fileId, index, original, text: draft?.text ?? block.markdown,
      error: conflicted ? conflictMessage : draft?.error ?? '', conflicted,
      slot, target: anchor, targetDisplay, saving: false,
    };
    drafts.current.delete(keyFor(fileId, index));
    refresh();
  }, [detach, refresh]);

  const sync = useCallback(() => {
    const { activeFileId: fileId, canEdit: allowed, enabled: editing } = options.current;
    const editor = current.current;
    if (editor && (editor.fileId !== fileId || !allowed || !editing || !editor.target.isConnected)) detach(true);
    if (!allowed || !editing || current.current) return;
    const draft = [...drafts.current.values()].find(value => value.fileId === fileId && !inFlight.current.has(keyFor(fileId, value.index)));
    if (!draft) return;
    const root = document.getElementById('doc-content');
    const target = [...(root?.querySelectorAll<HTMLElement>('[data-anchor-idx]') ?? [])]
      .find(node => node.dataset.anchorIdx === String(draft.index));
    if (target) void openBlock(target, draft.index);
    else if (!draft.error) {
      draft.conflicted = true;
      draft.error = 'The block you were editing is gone. Copy your draft before discarding it.';
      refresh();
    }
  }, [detach, openBlock, refresh]);

  useEffect(() => { sync(); }, [activeFileId, activeVersion, canEdit, enabled, sync]);
  useEffect(() => {
    const root = document.getElementById('doc-content');
    if (!root) return;
    const observer = new MutationObserver(() => {
      if (current.current && !current.current.target.isConnected) {
        detach(true);
        // The document may be replaced in this same mutation batch.
        queueMicrotask(sync);
      }
    });
    observer.observe(root, { childList: true, subtree: true });
    return () => observer.disconnect();
  }, [activeFileId, detach, sync]);
  useEffect(() => () => { generation.current++; current.current?.slot.remove();
    if (current.current?.target.isConnected) current.current.target.style.display = current.current.targetDisplay; }, []);

  const commit = async () => {
    const editor = current.current;
    if (!editor || editor.saving || !options.current.canEdit || !options.current.enabled) return;
    if (editor.conflicted) { editor.error = conflictMessage; refresh(); return; }
    if (normalize(editor.text) === normalize(editor.original.markdown)) { detach(false); return; }
    const key = keyFor(editor.fileId, editor.index);
    // The source event can replace this anchor before PATCH responds. Keep
    // its draft, but do not reopen an editor for our own in-flight write.
    inFlight.current.add(key);
    editor.saving = true;
    editor.error = '';
    refresh();
    const patch = (version: number) => reviewJson<SourceUpdated>(`/api/blocks/${editor.index}`, 'PATCH',
      { markdown: editor.text, sourceVersion: version, fileId: editor.fileId });
    try {
      let source: SourceUpdated;
      try {
        source = await patch(editor.original.sourceVersion);
      } catch (error) {
        if (!(error instanceof ReviewApiError) || error.code !== 'stale_source_version') throw error;
        // One re-read only. Never rebase the draft onto a changed block or a moved anchor.
        const fresh = await reviewJson<BlockResponse>(`/api/blocks/${editor.index}?fileId=${encodeURIComponent(editor.fileId)}`);
        if (!sameBlock(editor.original, fresh)) {
          editor.conflicted = true;
          editor.error = conflictMessage;
          return;
        }
        source = await patch(fresh.sourceVersion);
      }
      if (current.current === editor) detach(false);
      else {
        const saved = drafts.current.get(keyFor(editor.fileId, editor.index));
        if (saved?.text === editor.text) drafts.current.delete(keyFor(editor.fileId, editor.index));
      }
      options.current.onSourceUpdated(source);
    } catch (error) {
      editor.error = errorMessage(error);
    } finally {
      inFlight.current.delete(key);
      editor.saving = false;
      if (current.current === editor) refresh();
      else {
        const saved = drafts.current.get(keyFor(editor.fileId, editor.index));
        if (saved) { saved.text = editor.text; saved.error = editor.error; saved.conflicted = editor.conflicted; refresh(); }
        sync();
      }
    }
  };

  const active = current.current;
  const sample = active?.target.querySelector('pre') ?? active?.target;
  const typography = sample && sample.isConnected ? getComputedStyle(sample) : null;
  const unavailable = !active && enabled && canEdit
    ? [...drafts.current.values()].find(value => value.fileId === activeFileId && value.error) : null;
  const root = document.getElementById('doc-content');
  const fallback = unavailable && root && createPortal(
    <div className="review-block-editor review-block-editor-unavailable" role="alert">
      <p>{unavailable.error}</p>
      {unavailable.original && <textarea aria-label="Unsaved block markdown" value={unavailable.text}
        onChange={event => { unavailable.text = event.target.value; refresh(); }} />}
      <button type="button" onClick={() => {
        const target = [...root.querySelectorAll<HTMLElement>('[data-anchor-idx]')]
          .find(node => node.dataset.anchorIdx === String(unavailable.index));
        if (target) void openBlock(target, unavailable.index);
        else { unavailable.error = conflictMessage; refresh(); }
      }}>{unavailable.original ? 'Reopen block' : 'Retry loading block'}</button>
      <button type="button" onClick={() => { drafts.current.delete(keyFor(unavailable.fileId, unavailable.index)); refresh(); }}>
        {unavailable.original ? 'Discard draft' : 'Dismiss'}
      </button>
    </div>, root);
  const editor = active && createPortal(
    <div className="review-block-editor" onClick={event => event.stopPropagation()}>
      <textarea autoFocus aria-label="Edit block markdown" spellCheck={false} disabled={active.saving}
        value={active.text} style={typography ? {
          fontFamily: typography.fontFamily, fontSize: typography.fontSize,
          lineHeight: typography.lineHeight, fontWeight: typography.fontWeight,
          letterSpacing: typography.letterSpacing,
        } : undefined}
        onChange={event => { active.text = event.target.value; active.error = ''; refresh(); }}
        onKeyDown={event => {
          if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); detach(false); }
          else if (event.key === 'Enter' && (event.metaKey || event.ctrlKey)) {
            event.preventDefault(); event.stopPropagation(); void commit();
          }
        }}
        onBlur={event => {
          if (event.relatedTarget instanceof Element && event.relatedTarget.closest('.review-block-editor')) return;
          setTimeout(() => { if (current.current === active && active.target.isConnected && !active.saving && !active.error) void commit(); }, 0);
        }} />
      <div className="review-block-editor-foot">
        <span className="review-block-editor-shortcuts">⌘/Ctrl+Enter save · Esc cancel</span>
        {!active.original.persisted && <span>Not saved to file</span>}
        <div className="review-block-editor-touch-actions">
          <Button type="button" disabled={active.saving || active.conflicted} onClick={() => void commit()}>Save block</Button>
          <Button type="button" variant="outline" disabled={active.saving} onClick={() => detach(false)}>Cancel edit</Button>
        </div>
        {active.error && <span role="alert" className="review-block-editor-error">{active.error}
          {!active.conflicted && <button type="button" onClick={() => void commit()}>Retry save</button>}
        </span>}
      </div>
    </div>, active.slot);
  return { editor: editor ?? fallback, openBlock: (anchor, index) => { void openBlock(anchor, index); }, close: () => detach(true), sync };
}
