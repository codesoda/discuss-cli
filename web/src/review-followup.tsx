import { useLayoutEffect, useRef, useState, type FormEvent } from 'react';
import { Button } from './siteplane/components/button';
import { Textarea } from './siteplane/components/textarea';

const SHORTCUT_MOD = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent) ? '\u2318' : 'Ctrl+';
const RESOLVE_SHORTCUT = `${SHORTCUT_MOD}\u21e7\u21a9`;

export function ReviewFollowup({ draft, resolved, cmdEnter, onShortcutChange, write, submit }: {
  draft: string;
  resolved: boolean;
  cmdEnter: boolean;
  onShortcutChange(checked: boolean): void;
  write(text: string): Promise<void>;
  submit(text: string, resolve: boolean): Promise<unknown>;
}) {
  const [text, setText] = useState(draft);
  const [busy, setBusy] = useState(false);
  const [writeError, setWriteError] = useState('');
  const [submitError, setSubmitError] = useState<boolean>();
  const [clearError, setClearError] = useState(false);
  const attempt = useRef(0);
  useLayoutEffect(() => {
    // Whitespace is not a server draft, but can be the start of a note.
    setText(previous => !draft && !previous.trim() ? previous : draft);
  }, [draft]);

  async function saveDraft(value: string) {
    const current = ++attempt.current;
    setWriteError('');
    try { await write(value); }
    catch { if (attempt.current === current) setWriteError(value.trim() ? 'Could not save draft.' : 'Could not clear draft.'); }
  }
  function change(value: string) {
    setText(value);
    setSubmitError(undefined);
    setClearError(false);
    void saveDraft(value);
  }
  async function clearDraft() {
    // A successful note/decision is never retried just because clearing its draft failed.
    try { await write(''); setClearError(false); }
    catch { setClearError(true); }
  }
  async function send(resolve: boolean) {
    if (busy || resolved || (!resolve && !text.trim())) return;
    setBusy(true);
    setSubmitError(undefined);
    try {
      await submit(text.trim(), resolve);
      attempt.current++;
      setWriteError('');
      setText('');
      await clearDraft();
    } catch { setSubmitError(resolve); }
    finally { setBusy(false); }
  }
  function onSubmit(event: FormEvent) { event.preventDefault(); void send(false); }

  return <>
    <form className="review-followup" hidden={resolved} onSubmit={onSubmit}>
      <Textarea data-followup-input="" aria-label="Add note" placeholder="Add note — or leave blank and press Resolve" rows={2}
        value={text} disabled={busy} onChange={event => change(event.currentTarget.value)} onKeyDown={event => {
          if (event.key !== 'Enter' || event.nativeEvent.isComposing || event.altKey) return;
          if (event.shiftKey) {
            if (event.metaKey || event.ctrlKey) { event.preventDefault(); void send(true); }
            return;
          }
          if (!cmdEnter || event.metaKey || event.ctrlKey) { event.preventDefault(); void send(false); }
        }} />
      <div className="review-thread-actions">
        <Button type="submit" size="sm" disabled={busy || !text.trim()}
          aria-keyshortcuts={cmdEnter ? 'Meta+Enter Control+Enter' : 'Enter'}>
          Save <kbd aria-hidden="true">{cmdEnter ? SHORTCUT_MOD : ''}{'\u21a9'}</kbd>
        </Button>
        <Button type="button" size="sm" className="review-followup-resolve" variant="outline" disabled={busy}
          aria-keyshortcuts="Meta+Shift+Enter Control+Shift+Enter" title={`Resolve (${RESOLVE_SHORTCUT})`}
          onClick={() => void send(true)}>Resolve <span aria-hidden="true">✓</span> <kbd aria-hidden="true">{RESOLVE_SHORTCUT}</kbd></Button>
        {text && <Button type="button" size="sm" variant="ghost" disabled={busy} onClick={() => change('')}>Clear</Button>}
        <label className="review-compose-shortcut"><input type="checkbox" checked={cmdEnter}
          onChange={event => onShortcutChange(event.target.checked)} /> ⌘ Enter to send</label>
      </div>
      {writeError && <p className="review-mutation-error" role="alert">{writeError} <Button type="button" size="sm" onClick={() => void saveDraft(text)}>Retry</Button></p>}
      {submitError !== undefined && <p className="review-mutation-error" role="alert">Could not {submitError ? 'resolve' : 'save'} note. <Button type="button" size="sm" onClick={() => void send(submitError)}>Retry</Button></p>}
    </form>
    {clearError && <p className="review-mutation-error" role="alert">Could not clear the submitted draft. <Button type="button" size="sm" onClick={() => void clearDraft()}>Retry</Button></p>}
  </>;
}
