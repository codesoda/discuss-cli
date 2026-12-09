import { useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type KeyboardEvent } from 'react';
import { reviewJson, ReviewApiError } from './review-api';
import { formatImagePercent, selectorDraftAnchor, type ElementAnchor, type ImageAnchor } from './review-anchors';
import { SettingsDialog, VerdictDialog, type ReviewPreferences } from './review-dialogs';
import { ReviewDocument, type DocumentAnchor, type ReviewDocumentHandle } from './review-document';
import { useReviewEditing } from './review-editing';
import { useReviewProposals } from './review-proposals';
import { draftKey, type DraftTarget } from './review-drafts';
import { ReviewLayout, reviewFileOrder, type ReviewLayoutHandle, type ReviewPanel } from './review-layout';
import { ReviewDemo } from './review-demo';
import { useReviewPrControls } from './review-pr-controls';
import { useReviewPrPublication } from './review-pr-publication';
import { viewedForHead } from './review-pr-state';
import { ReviewPrototype, type PrototypeSelection, type PrototypeSelectionState, type ReviewPrototypeHandle } from './review-prototype';
import { useReviewVoice } from './review-voice';
import { createReviewModel, type ReviewSnapshot, type ReviewThread, type VerdictSelection } from './review-model';
import { Button } from './siteplane/components/button';
import { Menu, MenuItem, MenuPopup, MenuTrigger } from './siteplane/components/menu';
import { Textarea } from './siteplane/components/textarea';
import './review-app.css';

export type RenderedFile = { id: string; html: string };
type ComposerTarget = DraftTarget | { scope: 'image'; fileId: string; imageAnchor: ImageAnchor };
interface Composer {
  target: ComposerTarget;
  anchor?: DocumentAnchor;
  element?: { anchor: ElementAnchor; snippet: string; breadcrumb: string };
  sourceVersion: number;
}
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
  const [inspect, setInspect] = useState(() => seed.files[0]?.kind === 'html');
  const [proposalSignal, setProposalSignal] = useState(0);
  const [prototypeStatus, setPrototypeStatus] = useState<PrototypeSelectionState>('ready');
  const layout = useRef<ReviewLayoutHandle>(null);
  const doc = useRef<ReviewDocumentHandle>(null);
  const prototype = useRef<ReviewPrototypeHandle>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const focusReturn = useRef<HTMLElement>(null);
  const firstRender = useRef(files[0]);
  const [model] = useState(() => createReviewModel(seed, {
    onSourceUpdated: update => setRendered(previous => new Map(previous).set(update.fileId, update.renderedHtml)),
    onConnected: () => setProposalSignal(value => value + 1),
    onProposalsChanged: () => setProposalSignal(value => value + 1),
    onNewActivity: (kind, payload) => {
      if (kind === 'take.added') setAnnouncement(`Agent replied: ${payload.text.slice(0, 120)}`);
      if (kind === 'thread.created') setAnnouncement('New review thread');
      if (kind === 'reply.added') setAnnouncement('New reply');
    },
  }));
  const snapshot = useSyncExternalStore(model.subscribe, model.getSnapshot);
  const prSession = snapshot.prSession;
  const prPublished = prSession?.phase === 'published';
  const complete = snapshot.reviewComplete === true || prPublished;
  const prLoading = prSession?.phase === 'loading';
  const isDemo = !!snapshot.demoScenarios?.length;
  const activeFile = snapshot.files.find(file => file.id === fileId);
  const fileVersion = snapshot.fileSourceVersions?.[fileId] ?? snapshot.sourceVersion;
  const local = snapshot.sharedSession !== true;
  const canEdit = local && !complete && !prLoading && activeFile?.kind === 'markdown';
  const editing = canEdit && prefs.editMode === true;
  const blockEditing = useReviewEditing({ activeFileId: fileId, activeVersion: fileVersion, canEdit,
    enabled: editing, onSourceUpdated: model.applySourceUpdated });
  const proposals = useReviewProposals({ file: activeFile, sourceVersion: fileVersion, local, complete: complete || prLoading,
    eventSignal: proposalSignal, onSourceUpdated: () => model.requestReconcile() });
  const order = useMemo(() => prSession ? reviewFileOrder(snapshot.files) : [], [prSession, snapshot.files]);
  const prControls = useReviewPrControls({ session: prSession, activeFileId: fileId, treeOrder: order, complete,
    onSelectFile: selectFile, onRefresh: model.requestReconcile });
  const prPublication = useReviewPrPublication({ session: prSession, complete, onRefresh: model.requestReconcile });
  const voice = useReviewVoice({ voiceNotesEnabled: snapshot.voiceNotesEnabled && !editing && !prLoading,
    sharedSession: snapshot.sharedSession, complete, fileId, fileKind: activeFile?.kind ?? 'markdown',
    sourceVersion: snapshot.sourceVersion, getHoveredAnchor: target => doc.current?.anchorAt(target) ?? null,
    async onRecorded(anchor, audioId, text) {
      const thread = await model.createThread({ fileId, anchorStart: anchor.startIdx, anchorEnd: anchor.endIdx,
        snippet: anchor.snippet, breadcrumb: anchor.breadcrumb, text, audioId, sourceVersion: snapshot.sourceVersion,
        ...(anchor.lineRange ? { lineRange: anchor.lineRange } : {}) });
      openThread(thread.id);
    },
  });
  const prototypeFiles = useMemo(() => snapshot.files.filter(file => file.kind === 'html').map(file => ({
    id: file.id, path: file.path, html: rendered.get(file.id), staticAdded: !rendered.has(file.id),
    sourceVersion: snapshot.fileSourceVersions?.[file.id] ?? 0,
  })), [snapshot.files, snapshot.fileSourceVersions, rendered]);
  const threads = snapshot.threads.filter(thread => thread.fileId === fileId)
    .sort((a, b) => a.anchorStart - b.anchorStart || a.createdAt.localeCompare(b.createdAt));

  useEffect(() => {
    model.start();
    return () => model.stop();
  }, [model]);
  useEffect(() => {
    // Import replaces the placeholder with rendered diffs that /api/state does not carry.
    // A snapshot on reconnect detects it even if the event was missed.
    if (seed.prSession?.phase === 'loading' && prSession && !prLoading) window.location.reload();
  }, [seed.prSession?.phase, prSession, prLoading]);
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
  const composerKey = composer && (composer.target.scope === 'image' ? `image:${composer.target.fileId}` : draftKey(composer.target));
  useLayoutEffect(() => { if (composerKey && !complete) input.current?.focus(); }, [composerKey, complete]);
  useEffect(() => {
    if (activeFile?.kind !== 'html' || complete) return;
    function toggleInspect(event: globalThis.KeyboardEvent) {
      if (event.key.toLowerCase() !== 'i' || event.metaKey || event.ctrlKey || event.altKey
          || (event.target instanceof Element && event.target.closest('textarea, input, select, [contenteditable="true"]'))) return;
      event.preventDefault();
      setInspect(previous => !previous);
    }
    document.addEventListener('keydown', toggleInspect);
    return () => document.removeEventListener('keydown', toggleInspect);
  }, [activeFile?.kind, complete]);
  useEffect(() => {
    if (!canEdit) return;
    function toggleEdit(event: globalThis.KeyboardEvent) {
      if (event.key.toLowerCase() !== 'e' || event.repeat || event.metaKey || event.ctrlKey || event.altKey
          || (event.target instanceof Element && event.target.closest('textarea, input, select, [contenteditable="true"]'))) return;
      event.preventDefault();
      changePrefs({ editMode: !editing });
    }
    document.addEventListener('keydown', toggleEdit);
    return () => document.removeEventListener('keydown', toggleEdit);
  }, [canEdit, editing]);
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
    setInspect(model.getSnapshot().files.find(file => file.id === id)?.kind === 'html');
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
    if (complete || prLoading || sending) return;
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
    requestAnimationFrame(() => {
      if (thread.elementAnchor) prototype.current?.jumpToThread(thread.id);
      else if (thread.imageAnchor) doc.current?.jumpToImageThread(thread.id);
      else doc.current?.jumpTo(thread.anchorStart);
    });
  }
  function readDraft(target: ComposerTarget) {
    // Image points/regions don't use the numeric draft-anchor REST routes.
    if (target.scope === 'image') return '';
    const state = model.getSnapshot().drafts;
    return target.scope === 'followup' ? state.followup[target.threadId]?.text ?? ''
      : state.newThread[`${target.fileId}|${target.anchorStart}-${target.anchorEnd}`]?.text ?? '';
  }
  function selectElement(selection: PrototypeSelection) {
    if (complete || sending) return;
    const index = selectorDraftAnchor(selection.anchor.selector);
    const target: DraftTarget = { scope: 'newThread', fileId: selection.fileId, anchorStart: index, anchorEnd: index };
    const from = composer?.target;
    const moved = prototypeStatus !== 'ready' && composer?.element && from?.scope === 'newThread'
      && from.fileId === selection.fileId && draftKey(from) !== draftKey(target) ? readDraft(from) : '';
    openComposer({ target, sourceVersion: selection.sourceVersion,
      element: { anchor: selection.anchor, breadcrumb: selection.breadcrumb, snippet: selection.snippet } });
    if (!from || !moved.trim() || from.scope === 'image') return;
    const previous = readDraft(target);
    const text = previous.trim() && previous !== moved ? `${previous}\n\n${moved}` : moved;
    setComposerText(text);
    const transfer = () => {
      void model.writeDraft(target, text).then(() => model.writeDraft(from, '')).then(() => setComposeFailure(undefined), error => {
        setComposeFailure({ message: errorText(error, 'Could not move the element draft.'), retry: transfer });
      });
    };
    transfer();
  }
  function updatePrototypeSelection(status: PrototypeSelectionState, sourceVersion?: number) {
    setPrototypeStatus(status);
    if (status === 'ready' && sourceVersion !== undefined) {
      setComposer(previous => previous?.element ? { ...previous, sourceVersion } : previous);
    }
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
    const draft = target.target;
    const text = (draft.scope === 'image' ? input.current?.value ?? composerText : readDraft(draft)).trim();
    if (sending || complete || !text || (target.element && prototypeStatus !== 'ready')) return;
    setSending(true);
    setComposeFailure(undefined);
    try {
      if (draft.scope === 'followup') {
        await model.reply(draft.threadId, text);
        setThreadId(draft.threadId);
      } else {
        let created;
        if (draft.scope === 'image') {
          created = await model.createThread({ fileId: draft.fileId, imageAnchor: draft.imageAnchor,
            snippet: '', text, sourceVersion: target.sourceVersion });
        } else if (target.element) {
          created = await model.createThread({ fileId: draft.fileId, anchorStart: 0, anchorEnd: 0,
            elementAnchor: target.element.anchor, snippet: target.element.snippet, breadcrumb: target.element.breadcrumb,
            text, sourceVersion: target.sourceVersion });
        } else if (target.anchor) {
          const { snippet, lineRange } = target.anchor;
          created = await model.createThread({ fileId: draft.fileId, anchorStart: draft.anchorStart, anchorEnd: draft.anchorEnd,
            snippet, text, sourceVersion: target.sourceVersion, ...(lineRange ? { lineRange } : {}) });
        } else return;
        if (draft.fileId !== fileId) setFileId(draft.fileId);
        setThreadId(created.id);
      }
      setComposer(undefined);
      layout.current?.openPanel('threads');
      if (draft.scope === 'image') return;
      await model.writeDraft(draft, '').catch(error => {
        const retry = () => void model.writeDraft(draft, '').then(() => setThreadFailure(undefined), error => {
          setThreadFailure({ message: errorText(error, 'Could not clear the submitted draft.'), retry });
        });
        setThreadFailure({ message: errorText(error, 'Could not clear the submitted draft.'), retry });
      });
    } catch (error) {
      if (target.element && error instanceof ReviewApiError && error.code === 'stale_source_version') {
        setPrototypeStatus('stale');
        model.requestReconcile();
      } else {
        setComposeFailure({ message: errorText(error, 'Could not post comment.'), retry: () => void submit(target) });
      }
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
  const fileRows = snapshot.files.map(file => ({ ...file, viewed: viewedForHead(prSession, file.id),
    openThreadCount: snapshot.threads.filter(thread => thread.fileId === file.id && !snapshot.resolutions[thread.id]).length }));
  return <>
    <ReviewLayout ref={layout} files={fileRows} activeFileId={fileId} onSelectFile={selectFile}
      panel={panel} onPanelChange={setPanel} complete={complete} theme={prefs.theme ?? 'system'}
      finishing={finishing} verdictRequired={!!snapshot.verdictConfig}
      finishText={prSession ? prLoading ? 'Importing PR…' : 'Finish review…' : undefined}
      finishDisabled={prLoading} showVersion={local}
      completionNotice={prPublished ? prSession.demo ? <><strong>Demo publication simulated locally.</strong> Nothing was sent to GitHub.</> : <>
        <strong>GitHub review published.</strong>
        {prSession.publicationResult?.review && <> <a href={prSession.publicationResult.review.url} target="_blank" rel="noopener noreferrer">View published review</a>.</>}
        {prSession.publicationResult?.replies?.map((reply, index) => <span key={reply.operationId}>
          {' '}<a href={reply.url} target="_blank" rel="noopener noreferrer">View published reply {index + 1}</a>.
        </span>)}
      </> : undefined}
      headerExtra={isDemo ? <ReviewDemo scenarios={snapshot.demoScenarios} demoPr={prSession?.demo} /> : prControls.toolbar}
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
        if (prSession) prPublication.open();
        else if (snapshot.verdictConfig) setVerdict(true);
        else void finishPlain();
      }}
      documentTools={canEdit || proposals.toolbar || voice.control ? <>
        {canEdit && <Button type="button" size="sm" variant="outline" aria-pressed={editing}
          onClick={() => changePrefs({ editMode: !editing })}>Edit</Button>}
        {proposals.toolbar}
        {voice.control}
      </> : null}
      documentBanner={<>
        {isDemo && prControls.toolbar}
        {prControls.error && <p className="review-mutation-error" role="alert">{prControls.error}</p>}
        {proposals.ribbon}
      </>}
      document={<>
        <div hidden={activeFile?.kind === 'html'}>
          <ReviewDocument ref={doc} fileId={fileId} kind={activeFile?.kind ?? 'markdown'} html={activeFile?.kind === 'html' ? '' : activeHtml} complete={complete || prLoading}
            diffFileAction={prControls.viewedControl}
            foldSections={prefs.foldSections !== false}
            editing={editing} onEditBlock={blockEditing.openBlock} onDocumentPrepared={blockEditing.sync}
            proposalPreview={proposals.documentPreview}
            acceptFirstPaint={activeFile?.kind !== 'html' && firstRender.current?.id === fileId && firstRender.current.html === activeHtml}
            threads={threads} activeThreadId={threadId} onOpenThread={openThread}
            imageDraft={composer?.target.scope === 'image' && composer.target.fileId === fileId ? composer.target.imageAnchor : undefined}
            onImageComment={imageAnchor => openComposer({ sourceVersion: snapshot.sourceVersion,
              target: { scope: 'image', fileId, imageAnchor } })}
            onComment={anchor => openComposer({ anchor, sourceVersion: snapshot.sourceVersion,
              target: { scope: 'newThread', fileId, anchorStart: anchor.startIdx, anchorEnd: anchor.endIdx } })} />
        </div>
        {blockEditing.editor}
        {prototypeFiles.length > 0 && <div className="review-prototype-panel" hidden={activeFile?.kind !== 'html'}>
          <ReviewPrototype ref={prototype} files={prototypeFiles} activeFileId={fileId} threads={snapshot.threads}
            inspect={inspect} onInspectChange={setInspect} complete={complete}
            onComment={selectElement} onOpenThread={openThread} onSelectionState={updatePrototypeSelection}
            onReconcile={model.requestReconcile} />
        </div>}
      </>}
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
              {thread.imageAnchor || thread.elementAnchor ? <strong>{thread.breadcrumb || thread.snippet || 'Comment'}</strong> : <>
                <strong>#{thread.anchorStart}{thread.anchorEnd !== thread.anchorStart ? `–${thread.anchorEnd}` : ''}</strong> {thread.snippet || 'Comment'}
              </>}
              {resolution && <small>Resolved</small>}
            </button>
            {open && <div className="review-thread-body">
              {thread.audioId && <audio controls preload="none" aria-label="Voice note" src={`/api/audio/${encodeURIComponent(thread.audioId)}`} />}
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
      composer={composer && !complete ? <form key={composerKey} className="review-compose-form"
        onSubmit={event => { event.preventDefault(); void submit(composer); }}>
        <label htmlFor="review-compose-text">{composer.target.scope === 'followup' ? 'Reply' : 'New comment'}</label>
        {composer.anchor && <p className="review-compose-anchor">{composer.anchor.snippet}</p>}
        {composer.element && <p className="review-compose-anchor">{composer.element.breadcrumb}</p>}
        {composer.element && prototypeStatus !== 'ready' && <p role="status">{prototypeStatus === 'stale'
          ? 'Prototype updated — checking selection…' : 'Element is gone — select it again'}</p>}
        {composer.target.scope === 'image' && <p className="review-compose-anchor">
          New {composer.target.imageAnchor.xEndPct !== undefined ? 'region' : 'point'} at {formatImagePercent(composer.target.imageAnchor.xPct)}%, {formatImagePercent(composer.target.imageAnchor.yPct)}%
        </p>}
        <Textarea id="review-compose-text" ref={input} value={composerText} rows={3} disabled={sending}
          onChange={event => {
            setComposerText(event.currentTarget.value);
            if (composer.target.scope !== 'image') writeDraft(composer.target, event.currentTarget.value);
          }} onKeyDown={event => handleComposeKey(event, composer)} />
        <div className="review-thread-actions">
          <Button type="submit" disabled={sending || !composerText.trim() || (!!composer.element && prototypeStatus !== 'ready')}>
            {sending ? 'Posting…' : 'Post comment'}
          </Button>
          <Button type="button" variant="ghost" disabled={sending} onClick={closeComposer}>Back to document</Button>
        </div>
        <Fail failure={composeFailure} />
      </form> : null} />
    <Fail failure={finishFailure} />
    {finishing && <p role="status" className="review-announcement">Finishing review</p>}
    <p role="status" aria-live="polite" className="review-announcement">{announcement}</p>
    <SettingsDialog open={settings} onClose={() => setSettings(false)} returnFocus={() => focusReturn.current} prefs={prefs}
      onChange={changePrefs} extraControls={proposals.settingsControl} />
    {prPublication.dialog}
    {!prSession && snapshot.verdictConfig && <VerdictDialog open={verdict && !complete} onClose={() => setVerdict(false)} returnFocus={() => focusReturn.current}
      config={snapshot.verdictConfig} onSubmit={finish} />}
  </>;
}
