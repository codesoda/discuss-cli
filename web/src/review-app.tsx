import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore, type KeyboardEvent } from 'react';
import { reviewJson } from './review-api';
import { SettingsDialog, VerdictDialog, type ReviewPreferences } from './review-dialogs';
import { ReviewDocument, type DocumentAnchor, type ReviewDocumentHandle } from './review-document';
import { draftKey, type DraftTarget } from './review-drafts';
import { ReviewLayout, type ReviewLayoutHandle, type ReviewPanel } from './review-layout';
import { createReviewModel, type ReviewSnapshot, type ReviewThread, type VerdictSelection } from './review-model';
import { Button } from './siteplane/components/button';
import { Menu, MenuItem, MenuPopup, MenuTrigger } from './siteplane/components/menu';
import { Textarea } from './siteplane/components/textarea';
import './review-app.css';

export type RenderedFile = { id: string; html: string };
interface Composer { target: DraftTarget; anchor?: DocumentAnchor; sourceVersion: number }
interface MutationFailure { message: string; retry: () => void }

function Fail({ failure }: { failure?: MutationFailure }) {
  if (!failure) return null;
  return <p className="review-mutation-error" role="alert">{failure.message} <Button type="button" size="sm" variant="outline" onClick={failure.retry}>Retry</Button></p>;
}

function errorText(error: unknown, fallback: string) { return error instanceof Error ? error.message : fallback; }

export function ReviewApp({ seed, files, initialPrefs }: {
  seed: ReviewSnapshot;
  files: RenderedFile[];
  initialPrefs?: ReviewPreferences;
}) {
  const [rendered, setRendered] = useState(() => new Map(files.map(file => [file.id, file.html])));
  const [prefs, setPrefs] = useState<ReviewPreferences>(initialPrefs ?? {});
  const [fileId, setFileId] = useState(seed.files[0]?.id ?? '');
  const [threadId, setThreadId] = useState<string>();
  const [showAll, setShowAll] = useState(false);
  const [panel, setPanel] = useState<ReviewPanel>(null);
  const [composer, setComposer] = useState<Composer>();
  const [composerText, setComposerText] = useState('');
  const draftAttempt = useRef(0);
  const [composeFailure, setComposeFailure] = useState<MutationFailure>();
  const [threadFailure, setThreadFailure] = useState<MutationFailure>();
  const [finishFailure, setFinishFailure] = useState<MutationFailure>();
  const [sending, setSending] = useState(false);
  const [finishing, setFinishing] = useState(false);
  const [settings, setSettings] = useState(false);
  const [verdict, setVerdict] = useState(false);
  const [announcement, setAnnouncement] = useState('');
  const layout = useRef<ReviewLayoutHandle>(null);
  const doc = useRef<ReviewDocumentHandle>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const focusReturn = useRef<HTMLElement>(null);
  const firstRender = useRef(files[0]);
  const [model] = useState(() => createReviewModel(seed, {
    onSourceUpdated: update => setRendered(previous => new Map(previous).set(update.fileId, update.renderedHtml)),
    onNewActivity: (kind, payload) => {
      if (kind === 'take.added') setAnnouncement(`Agent replied: ${payload.text.slice(0, 120)}`);
      if (kind === 'thread.created') setAnnouncement('New review thread');
      if (kind === 'reply.added') setAnnouncement('New reply');
    },
  }));
  const snapshot = useSyncExternalStore(model.subscribe, model.getSnapshot);
  const complete = snapshot.reviewComplete === true;
  const threads = snapshot.threads.filter(thread => thread.fileId === fileId)
    .sort((a, b) => a.anchorStart - b.anchorStart || a.createdAt.localeCompare(b.createdAt));

  useEffect(() => {
    model.start();
    return () => model.stop();
  }, [model]);
  useLayoutEffect(() => {
    const preference = prefs.theme ?? 'system';
    const query = matchMedia('(prefers-color-scheme: dark)');
    function color() {
      const dark = preference === 'dark' || (preference === 'system' && query.matches);
      document.documentElement.dataset.theme = dark ? 'dark' : 'light';
      document.documentElement.classList.toggle('dark', dark);
    }
    color();
    query.addEventListener('change', color);
    return () => query.removeEventListener('change', color);
  }, [prefs.theme]);
  useLayoutEffect(() => { if (composer && !complete) input.current?.focus(); }, [composer, complete]);
  const storedDraft = composer ? readDraft(composer.target) : '';
  useEffect(() => {
    if (!composer) return;
    // The wire treats whitespace-only drafts as cleared. Keep that whitespace
    // in the physical editor so the user can begin with an indentation or line break.
    setComposerText(previous => !previous.trim() && !storedDraft ? previous : storedDraft);
  }, [composer, storedDraft]);

  function changePrefs(patch: Partial<ReviewPreferences>) {
    setPrefs(previous => ({ ...previous, ...patch }));
    reviewJson('/api/prefs', 'POST', patch).catch(error => console.warn('Could not save preference:', error));
  }

  function selectFile(id: string) {
    if (id === fileId) return;
    setFileId(id);
    setThreadId(undefined);
    setThreadFailure(undefined);
    window.scrollTo(0, 0);
  }

  function rememberFocus() { if (document.activeElement instanceof HTMLElement) focusReturn.current = document.activeElement; }
  function closeComposer() {
    if (sending) return;
    draftAttempt.current++;
    setComposer(undefined);
    setComposeFailure(undefined);
    if (focusReturn.current?.getClientRects().length) focusReturn.current.focus({ preventScroll: true });
    else if (composer?.anchor) doc.current?.jumpTo(composer.anchor.startIdx);
  }
  function openComposer(next: Composer) {
    if (complete || sending) return;
    rememberFocus();
    draftAttempt.current++;
    setComposeFailure(undefined);
    setComposerText(readDraft(next.target));
    layout.current?.closePanel();
    setComposer(next);
  }
  function openThread(id: string) {
    setThreadId(id);
    setThreadFailure(undefined);
    layout.current?.openPanel('threads');
  }
  function jump(thread: ReviewThread) {
    layout.current?.closePanel();
    requestAnimationFrame(() => doc.current?.jumpTo(thread.anchorStart));
  }
  function readDraft(target: DraftTarget) {
    const state = model.getSnapshot().drafts;
    return target.scope === 'followup' ? state.followup[target.threadId]?.text ?? ''
      : state.newThread[`${target.fileId}|${target.anchorStart}-${target.anchorEnd}`]?.text ?? '';
  }
  function writeDraft(target: DraftTarget, text: string) {
    const attempt = ++draftAttempt.current;
    setComposeFailure(undefined);
    model.writeDraft(target, text).catch(error => {
      if (draftAttempt.current !== attempt) return;
      setComposeFailure({ message: errorText(error, 'Could not save draft.'), retry: () => writeDraft(target, readDraft(target)) });
    });
  }
  async function submit(target: Composer) {
    const text = readDraft(target.target).trim();
    if (sending || complete || !text) return;
    setSending(true);
    setComposeFailure(undefined);
    try {
      const draft = target.target;
      if (draft.scope === 'followup') {
        await model.reply(draft.threadId, text);
        setThreadId(draft.threadId);
      } else if (target.anchor) {
        const { snippet, lineRange } = target.anchor;
        const created = await model.createThread({ fileId: draft.fileId, anchorStart: draft.anchorStart, anchorEnd: draft.anchorEnd,
          snippet, text, sourceVersion: target.sourceVersion, ...(lineRange ? { lineRange } : {}) });
        setThreadId(created.id);
      }
      setComposer(undefined);
      layout.current?.openPanel('threads');
      await model.writeDraft(draft, '').catch(error => {
        const retry = () => void model.writeDraft(draft, '').then(() => setThreadFailure(undefined), error => {
          setThreadFailure({ message: errorText(error, 'Could not clear the submitted draft.'), retry });
        });
        setThreadFailure({ message: errorText(error, 'Could not clear the submitted draft.'), retry });
      });
    } catch (error) {
      setComposeFailure({ message: errorText(error, 'Could not post comment.'), retry: () => void submit(target) });
    } finally {
      setSending(false);
    }
  }
  function handleComposeKey(event: KeyboardEvent<HTMLTextAreaElement>, target: Composer) {
    if (event.key === 'Escape') { event.preventDefault(); closeComposer(); return; }
    if (event.key !== 'Enter' || event.nativeEvent.isComposing || event.shiftKey || event.altKey) return;
    if (prefs.cmdEnterToSend === false || event.metaKey || event.ctrlKey) {
      event.preventDefault();
      void submit(target);
    }
  }
  async function threadMutation(action: () => Promise<unknown>) {
    setThreadFailure(undefined);
    try { await action(); } catch (error) {
      setThreadFailure({ message: errorText(error, 'Could not update this thread.'), retry: () => void threadMutation(action) });
    }
  }
  async function finish(selection?: VerdictSelection) {
    await model.finish(selection);
    setTimeout(() => window.close(), 600);
  }
  async function finishPlain() {
    if (finishing || complete) return;
    setFinishing(true);
    setFinishFailure(undefined);
    try { await finish(); } catch (error) {
      setFinishFailure({ message: errorText(error, 'Could not finish review.'), retry: () => void finishPlain() });
    } finally { setFinishing(false); }
  }

  const activeHtml = rendered.get(fileId) ?? '';
  const fileRows = snapshot.files.map(file => ({ ...file, openThreadCount: snapshot.threads.filter(thread => thread.fileId === file.id && !snapshot.resolutions[thread.id]).length }));
  return <>
    <ReviewLayout ref={layout} files={fileRows} activeFileId={fileId} onSelectFile={selectFile}
      panel={panel} onPanelChange={setPanel} complete={complete} theme={prefs.theme ?? 'system'}
      finishing={finishing} verdictRequired={!!snapshot.verdictConfig}
      filesCollapsed={prefs.filesCollapsed === true} onFilesCollapsedChange={filesCollapsed => changePrefs({ filesCollapsed })}
      threadPaneWidth={prefs.threadPaneWidth} onThreadPaneWidthChange={threadPaneWidth => changePrefs({ threadPaneWidth })}
      onThemeChange={theme => changePrefs({ theme })} onOpenSettings={() => { rememberFocus(); setSettings(true); }}
      toolbar={<Menu>
        <MenuTrigger render={<Button size="sm" variant="outline" type="button" disabled={complete} />}>
          {snapshot.threads.filter(thread => snapshot.resolutions[thread.id]).length} of {snapshot.threads.length} resolved ▾
        </MenuTrigger>
        <MenuPopup align="end">
          <MenuItem onClick={() => setShowAll(!showAll)}>{showAll ? 'Hide all threads' : 'Show all threads'}</MenuItem>
          {threads.map(thread => <MenuItem key={thread.id} onClick={() => openThread(thread.id)}>{thread.snippet || `Comment on block ${thread.anchorStart}`}</MenuItem>)}
        </MenuPopup>
      </Menu>}
      onFinish={() => {
        rememberFocus();
        if (snapshot.verdictConfig) setVerdict(true); else void finishPlain();
      }}
      document={<ReviewDocument ref={doc} fileId={fileId} html={activeHtml} complete={complete}
        foldSections={prefs.foldSections !== false}
        acceptFirstPaint={firstRender.current?.id === fileId && firstRender.current.html === activeHtml}
        threads={threads} activeThreadId={threadId} onOpenThread={openThread}
        onComment={anchor => openComposer({ anchor, sourceVersion: snapshot.sourceVersion,
          target: { scope: 'newThread', fileId, anchorStart: anchor.startIdx, anchorEnd: anchor.endIdx } })} />}
      threads={<section aria-label="Review threads" className="review-thread-list">
        {!threads.length && <p>Click on an element to comment.</p>}
        {threads.map(thread => {
          const open = showAll || thread.id === threadId;
          const resolution = snapshot.resolutions[thread.id];
          const messages = [...(snapshot.replies[thread.id] ?? []).map(item => ({ ...item, author: 'Reviewer' })),
            ...(snapshot.takes[thread.id] ?? []).map(item => ({ ...item, author: 'Agent' }))]
            .sort((a, b) => a.createdAt.localeCompare(b.createdAt));
          return <article className="review-thread" key={thread.id}>
            <button type="button" className="review-thread-heading" aria-expanded={open}
              disabled={complete} onClick={() => { setShowAll(false); setThreadId(open ? undefined : thread.id); setThreadFailure(undefined); }}>
              <strong>#{thread.anchorStart}{thread.anchorEnd !== thread.anchorStart ? `–${thread.anchorEnd}` : ''}</strong> {thread.snippet || 'Comment'}
              {resolution && <small>Resolved</small>}
            </button>
            {open && <div className="review-thread-body">
              {thread.text && <p className="review-thread-text">{thread.text}</p>}
              {messages.map(message => <div key={message.id} className="review-message">
                <small>{message.author}</small><p className="review-thread-text">{message.text}</p>
              </div>)}
              {resolution && <p>Resolved{resolution.resolvedBy ? ` by ${resolution.resolvedBy}` : ''}{resolution.decision ? `: ${resolution.decision}` : ''}</p>}
              <div className="review-thread-actions">
                {!thread.orphaned && <Button type="button" variant="ghost" size="sm" onClick={() => jump(thread)}>Go to anchor</Button>}
                {!complete && <>
                  <Button type="button" size="sm" onClick={() => openComposer({ target: { scope: 'followup', threadId: thread.id }, sourceVersion: snapshot.sourceVersion })}>Reply</Button>
                  <Button type="button" variant="outline" size="sm" onClick={() => void threadMutation(() => resolution ? model.reopen(thread.id) : model.setResolved(thread.id))}>{resolution ? 'Reopen' : 'Resolve'}</Button>
                  {thread.kind !== 'prepopulated' && <Button type="button" variant="ghost-destructive" size="sm" onClick={() => void threadMutation(() => model.deleteThread(thread.id))}>Delete thread</Button>}
                </>}
              </div>
            </div>}
          </article>;
        })}
        <Fail failure={threadFailure} />
      </section>}
      composer={composer && !complete ? <form key={draftKey(composer.target)} className="review-compose-form" onSubmit={event => { event.preventDefault(); void submit(composer); }}>
        <label htmlFor="review-compose-text">{composer.target.scope === 'newThread' ? 'New comment' : 'Reply'}</label>
        {composer.anchor && <p className="review-compose-anchor">{composer.anchor.snippet}</p>}
        <Textarea id="review-compose-text" ref={input} value={composerText} rows={3} disabled={sending}
          onChange={event => {
            setComposerText(event.currentTarget.value);
            writeDraft(composer.target, event.currentTarget.value);
          }} onKeyDown={event => handleComposeKey(event, composer)} />
        <div className="review-thread-actions">
          <Button type="submit" disabled={sending || !composerText.trim()}>{sending ? 'Posting…' : 'Post comment'}</Button>
          <Button type="button" variant="ghost" disabled={sending} onClick={closeComposer}>Back to document</Button>
        </div>
        <Fail failure={composeFailure} />
      </form> : null} />
    <Fail failure={finishFailure} />
    {finishing && <p role="status" className="review-announcement">Finishing review</p>}
    <p role="status" aria-live="polite" className="review-announcement">{announcement}</p>
    <SettingsDialog open={settings} onClose={() => setSettings(false)} returnFocus={() => focusReturn.current} prefs={prefs} onChange={changePrefs} />
    {snapshot.verdictConfig && <VerdictDialog open={verdict && !complete} onClose={() => setVerdict(false)} returnFocus={() => focusReturn.current}
      config={snapshot.verdictConfig} onSubmit={finish} />}
  </>;
}
