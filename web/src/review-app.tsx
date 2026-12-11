import { useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type KeyboardEvent } from 'react';
import { reviewJson, ReviewApiError } from './review-api';
import { useReviewActivity } from './review-activity';
import { formatImagePercent, selectorDraftAnchor, shortElementLabel, type ElementAnchor, type ImageAnchor } from './review-anchors';
import { SettingsDialog, VerdictDialog, type ReviewPreferences } from './review-dialogs';
import { ReviewDocument, type DocumentAnchor, type ReviewDocumentHandle } from './review-document';
import { useReviewEditing } from './review-editing';
import { useReviewProposals } from './review-proposals';
import { draftKey, type DraftTarget } from './review-drafts';
import { ReviewLayout, reviewFileOrder, type ReviewLayoutHandle, type ReviewPanel } from './review-layout';
import { ReviewDemo } from './review-demo';
import { ReviewFollowup } from './review-followup';
import { appendThreadQuote, ReviewThreadSelection } from './review-thread-selection';
import { useReviewPrControls } from './review-pr-controls';
import { useReviewPrPublication } from './review-pr-publication';
import { viewedForHead } from './review-pr-state';
import { ReviewPrototype, type PrototypeSelection, type PrototypeSelectionState, type ReviewPrototypeHandle } from './review-prototype';
import { useReviewVoice } from './review-voice';
import { createReviewModel, type ReviewSnapshot, type ReviewThread, type VerdictSelection } from './review-model';
import { Button } from './siteplane/components/button';
import { Menu, MenuCheckboxItem, MenuItem, MenuPopup, MenuSeparator, MenuTrigger } from './siteplane/components/menu';
import { Textarea } from './siteplane/components/textarea';
import './review-app.css';

export type RenderedFile = { id: string; html: string };
type NewThreadDraft = Extract<DraftTarget, { scope: 'newThread' }>;
type ComposerTarget = NewThreadDraft | { scope: 'image'; fileId: string; imageAnchor: ImageAnchor };
interface Composer {
  target: ComposerTarget;
  anchor?: DocumentAnchor;
  element?: { anchor: ElementAnchor; snippet: string; breadcrumb: string };
  sourceVersion: number;
}
interface MutationFailure { message: string; retry: () => void }
type Submission = { generation: number; key?: string; raw: string; edit?: symbol };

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
  const composerGeneration = useRef(0);
  const [submission, setSubmission] = useState<Submission>();
  const draftEdits = useRef(new Map<string, symbol>());
  const [composeFailure, setComposeFailure] = useState<MutationFailure>();
  const [threadFailure, setThreadFailure] = useState<MutationFailure>();
  const [finishFailure, setFinishFailure] = useState<MutationFailure>();
  const sending = submission !== undefined;
  const [finishing, setFinishing] = useState(false);
  const [settings, setSettings] = useState(false);
  const [verdict, setVerdict] = useState(false);
  const [announcement, setAnnouncement] = useState('');
  const [takeNotices, setTakeNotices] = useState<{ id: string; threadId: string; text: string }[]>([]);
  const [sourceWarning, setSourceWarning] = useState<{ title: string; message: string }>();
  const [inspect, setInspect] = useState(() => seed.files[0]?.kind === 'html');
  const [proposalSignal, setProposalSignal] = useState(0);
  const [prototypeStatus, setPrototypeStatus] = useState<PrototypeSelectionState>('ready');
  const [prototypeSync, setPrototypeSync] = useState(0);
  const layout = useRef<ReviewLayoutHandle>(null);
  const doc = useRef<ReviewDocumentHandle>(null);
  const prototype = useRef<ReviewPrototypeHandle>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const focusReturn = useRef<HTMLElement>(null);
  const firstRender = useRef(files[0]);
  const threadList = useRef<HTMLElement>(null);
  const threadCards = useRef(new Map<string, HTMLElement>());
  const pendingThreadJump = useRef<string | undefined>(undefined);
  const activityRef = useRef<ReturnType<typeof useReviewActivity> | null>(null);
  const [model] = useState(() => createReviewModel(seed, {
    onSourceUpdated: update => setRendered(previous => new Map(previous).set(update.fileId, update.renderedHtml)),
    onConnected: () => {
      setProposalSignal(value => value + 1);
      activityRef.current?.refreshAgentStatuses();
    },
    onSnapshotAdopted: () => setPrototypeSync(generation => generation + 1),
    onActivity: (activity, current) => activityRef.current?.onActivity(activity, current),
    onAgentStatus: statuses => activityRef.current?.onAgentStatus(statuses),
    onProposalsChanged: () => setProposalSignal(value => value + 1),
    onSourceSaveFailed: (reason, message) => setSourceWarning({ title: reason === 'external_change'
      ? 'File changed outside Discuss — edit not written' : 'Edit not written to file', message }),
    onNewActivity: (kind, payload) => {
      if (kind === 'take.added' && 'threadId' in payload) {
        setAnnouncement(`Agent replied: ${payload.text.slice(0, 120)}`);
        const card = threadCards.current.get(payload.threadId);
        if (!card?.hasAttribute('data-open') || !card.getClientRects().length) setTakeNotices(previous => [...previous, payload]);
      }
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
  const takeNotice = !complete ? takeNotices[0] : undefined;
  useEffect(() => {
    if (!takeNotice) return;
    const timer = window.setTimeout(dismissTake, 6000);
    return () => window.clearTimeout(timer);
  }, [takeNotice]);
  function dismissTake() { setTakeNotices(notices => notices.slice(1)); }
  const activeFile = snapshot.files.find(file => file.id === fileId);
  const downloadHref = activeFile && !complete && snapshot.liveSession !== true
    ? `/api/files/${encodeURIComponent(activeFile.id)}/download` : undefined;
  const fileVersion = snapshot.fileSourceVersions?.[fileId] ?? snapshot.sourceVersion;
  const local = snapshot.sharedSession !== true;
  const activity = useReviewActivity({ snapshot, complete, local });
  activityRef.current = activity;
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
  const orderedThreads = useMemo(() => {
    const orderByFile = new Map(snapshot.files.map((file, index) => [file.id, index]));
    return [...snapshot.threads].sort((a, b) =>
      (orderByFile.get(a.fileId) ?? Infinity) - (orderByFile.get(b.fileId) ?? Infinity)
      || Number(!!a.orphaned) - Number(!!b.orphaned)
      || a.anchorStart - b.anchorStart || a.createdAt.localeCompare(b.createdAt));
  }, [snapshot.files, snapshot.threads]);
  const threads = orderedThreads.filter(thread => thread.fileId === fileId);
  const selectedThreadIndex = orderedThreads.findIndex(thread => thread.id === threadId);
  useEffect(() => {
    if (!threadId || pendingThreadJump.current !== threadId) return;
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => {
        const card = threadCards.current.get(threadId);
        if (!card?.getClientRects().length) return;
        pendingThreadJump.current = undefined;
        const thread = model.getSnapshot().threads.find(item => item.id === threadId);
        if (thread) scrollToThreadAnchor(thread);
        card.scrollIntoView({ block: 'nearest', inline: 'nearest' });
        card.querySelector<HTMLElement>('.review-thread-heading')?.focus({ preventScroll: true });
      });
    });
    return () => cancelAnimationFrame(frame);
  }, [threadId, fileId, panel]);

  useEffect(() => {
    model.start();
    return () => model.stop();
  }, [model]);
  useEffect(() => {
    // State snapshots do not carry the rendered diffs for a newly imported PR.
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
  const composerKey = composer && composerGeneration.current;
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
  const storedDraft = composer ? visibleDraft(composer.target) : '';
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
  const composerSending = submission?.generation === composerGeneration.current;
  function closeComposer() {
    if (composerSending) return;
    composerGeneration.current++;
    draftAttempt.current++;
    setComposer(undefined);
    setComposeFailure(undefined);
    if (focusReturn.current?.getClientRects().length) focusReturn.current.focus({ preventScroll: true });
    else if (composer?.anchor) doc.current?.jumpTo(composer.anchor.startIdx);
  }
  function openComposer(next: Composer) {
    if (complete || prLoading || (sending && !next.element)) return;
    rememberFocus();
    composerGeneration.current++;
    draftAttempt.current++;
    setComposeFailure(undefined);
    setComposerText(visibleDraft(next.target));
    layout.current?.closePanel();
    setComposer(next);
  }
  function openThread(id: string) {
    setThreadId(id);
    setThreadFailure(undefined);
    layout.current?.openPanel('threads');
  }
  function revealThread(thread: ReviewThread) {
    if (thread.fileId !== fileId) selectFile(thread.fileId);
    pendingThreadJump.current = thread.id;
    const existing = threadCards.current.get(thread.id);
    if (thread.id === threadId && existing?.getClientRects().length) {
      pendingThreadJump.current = undefined;
      scrollToThreadAnchor(thread);
      existing.scrollIntoView({ block: 'nearest', inline: 'nearest' });
      existing.querySelector<HTMLElement>('.review-thread-heading')?.focus({ preventScroll: true });
    }
    openThread(thread.id);
  }
  function scrollToThreadAnchor(thread: ReviewThread) {
    if (thread.orphaned) return;
    if (thread.elementAnchor) prototype.current?.jumpToThread(thread.id);
    else if (thread.imageAnchor) doc.current?.jumpToImageThread(thread.id);
    else doc.current?.jumpTo(thread.anchorStart);
  }
  function jump(thread: ReviewThread) {
    layout.current?.closePanel();
    requestAnimationFrame(() => scrollToThreadAnchor(thread));
  }
  function quoteThread(id: string, quote: string) {
    if (complete || snapshot.resolutions[id]) return;
    const editor = threadCards.current.get(id)?.querySelector<HTMLTextAreaElement>('[data-followup-input]');
    if (!editor || editor.disabled) return;
    const text = appendThreadQuote(editor.value, quote);
    void model.writeDraft({ scope: 'followup', threadId: id }, text).catch(error => {
      setThreadFailure({ message: errorText(error, 'Could not save quoted draft.'), retry: () => {
        const latest = threadCards.current.get(id)?.querySelector<HTMLTextAreaElement>('[data-followup-input]');
        if (latest) void threadMutation(() => model.writeDraft({ scope: 'followup', threadId: id }, latest.value));
      } });
    });
    requestAnimationFrame(() => { editor.focus(); editor.setSelectionRange(editor.value.length, editor.value.length); });
  }
  function readDraft(target: ComposerTarget) {
    // Image points/regions don't use the numeric draft-anchor REST routes.
    if (target.scope === 'image') return '';
    const state = model.getSnapshot().drafts;
    return state.newThread[`${target.fileId}|${target.anchorStart}-${target.anchorEnd}`]?.text ?? '';
  }
  function visibleDraft(target: ComposerTarget) {
    const raw = readDraft(target);
    if (target.scope === 'image') return raw;
    const key = draftKey(target);
    return submission?.key === key && submission.edit === draftEdits.current.get(key) && submission.raw === raw
      && submission.generation !== composerGeneration.current ? '' : raw;
  }
  function selectElement(selection: PrototypeSelection) {
    if (complete || prLoading) return;
    const index = selectorDraftAnchor(selection.anchor.selector);
    const target: DraftTarget = { scope: 'newThread', fileId: selection.fileId, anchorStart: index, anchorEnd: index };
    const from = composer?.target;
    const moved = !composerSending && prototypeStatus !== 'ready' && composer?.element && from?.scope === 'newThread'
      && from.fileId === selection.fileId && draftKey(from) !== draftKey(target) ? readDraft(from) : '';
    openComposer({ target, sourceVersion: selection.sourceVersion,
      element: { anchor: selection.anchor, breadcrumb: selection.breadcrumb, snippet: selection.snippet } });
    if (!from || !moved.trim() || from.scope === 'image') return;
    const previous = readDraft(target);
    const text = previous.trim() && previous !== moved ? `${previous}\n\n${moved}` : moved;
    setComposerText(text);
    draftEdits.current.set(draftKey(target), Symbol());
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

  function writeDraft(target: NewThreadDraft, text: string) {
    draftEdits.current.set(draftKey(target), Symbol());
    const attempt = ++draftAttempt.current;
    setComposeFailure(undefined);
    model.writeDraft(target, text).catch(error => {
      if (draftAttempt.current !== attempt) return;
      setComposeFailure({ message: errorText(error, 'Could not save draft.'), retry: () => writeDraft(target, readDraft(target)) });
    });
  }
  async function submit(target: Composer, previous?: Submission) {
    const draft = target.target;
    const generation = previous?.generation ?? composerGeneration.current;
    const raw = previous?.raw ?? input.current?.value ?? composerText;
    const text = raw.trim();
    if (sending || complete || model.getSnapshot().reviewComplete || !text || (!previous && target.element && prototypeStatus !== 'ready')) return;
    const key = draft.scope === 'image' ? undefined : draftKey(draft);
    const pending: Submission = previous ?? { generation, key, raw, edit: key ? draftEdits.current.get(key) : undefined };
    const wasEdited = () => !!key && draftEdits.current.get(key) !== pending.edit;
    setSubmission(pending);
    setComposeFailure(undefined);
    try {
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
      if (composerGeneration.current === generation) {
        if (draft.fileId !== fileId) setFileId(draft.fileId);
        setThreadId(created.id);
        setComposer(undefined);
        layout.current?.openPanel('threads');
      }
      // Inspect can open the next element while this request is in flight.
      if (draft.scope === 'image' || wasEdited() || readDraft(draft) !== raw) return;
      await model.writeDraft(draft, '').catch(error => {
        const retry = () => {
          if (wasEdited() || readDraft(draft)) { setThreadFailure(undefined); return; }
          void model.writeDraft(draft, '').then(() => setThreadFailure(undefined), error => {
            setThreadFailure({ message: errorText(error, 'Could not clear the submitted draft.'), retry });
          });
        };
        setThreadFailure({ message: errorText(error, 'Could not clear the submitted draft.'), retry });
      });
    } catch (error) {
      if (composerGeneration.current !== generation) {
        setThreadFailure({ message: errorText(error, 'Could not post the previous comment.'),
          retry: () => { setThreadFailure(undefined); void submit(target, pending); } });
      } else if (target.element && error instanceof ReviewApiError && error.code === 'stale_source_version') {
        setPrototypeStatus('stale');
        model.requestReconcile();
      } else {
        setComposeFailure({ message: errorText(error, 'Could not post comment.'), retry: () => void submit(target) });
      }
    } finally {
      setSubmission(undefined);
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
      panel={panel} onPanelChange={setPanel} complete={complete}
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
      headerExtra={prControls.toolbar}
      demoStrip={isDemo ? <ReviewDemo scenarios={snapshot.demoScenarios} demoPr={prSession?.demo} /> : undefined}
      filesCollapsed={prefs.filesCollapsed === true} onFilesCollapsedChange={filesCollapsed => changePrefs({ filesCollapsed })}
      threadPaneWidth={prefs.threadPaneWidth} onThreadPaneWidthChange={threadPaneWidth => changePrefs({ threadPaneWidth })}
      onOpenSettings={() => { rememberFocus(); setSettings(true); }}
      agentStatus={activity.header}
      toolbar={<Menu>
        <MenuTrigger render={<Button className="review-thread-summary-trigger" size="sm" variant="outline" type="button" disabled={complete} />}>
          <strong>{snapshot.threads.filter(thread => snapshot.resolutions[thread.id]).length} of {snapshot.threads.length}</strong> resolved <span aria-hidden="true">▾</span>
        </MenuTrigger>
        <MenuPopup align="end">
          <MenuCheckboxItem checked={showAll} closeOnClick={false} onCheckedChange={checked => {
            setShowAll(checked);
            if (!checked) setThreadId(undefined);
          }}>{showAll ? 'Collapse all threads' : 'Expand all threads'}</MenuCheckboxItem>
          {orderedThreads.map(thread => <MenuItem key={thread.id} onClick={() => revealThread(thread)}>
            {thread.snippet || thread.text || `Comment on block ${thread.anchorStart}`}
            {thread.fileId !== fileId && ` · ${snapshot.files.find(file => file.id === thread.fileId)?.path ?? ''}`}
          </MenuItem>)}
        </MenuPopup>
      </Menu>}
      onFinish={() => {
        rememberFocus();
        if (prSession) prPublication.open();
        else if (snapshot.verdictConfig) setVerdict(true);
        else void finishPlain();
      }}
      documentTools={downloadHref || canEdit || voice.control ? <>
        {voice.control}
        {downloadHref && <Button className="review-pane-icon" size="sm" variant="ghost"
          render={<a id="download-file" aria-label="Download file" title="Download file" href={downloadHref} download />}>
          <svg viewBox="0 0 16 16" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true"><path d="M8 2v8M4.5 7l3.5 3.5L11.5 7M3 13.5h10" /></svg>
        </Button>}
        {canEdit && <Menu>
          <MenuTrigger openOnHover delay={180} closeDelay={220}
            render={<Button type="button" size="sm" variant="ghost" className="review-pane-icon" aria-label={`Mode: ${editing ? 'Edit' : 'Comment'}`} />}>
            <svg viewBox="0 0 16 16" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true">
              <path d={editing ? 'M2 13.75 2.5 10l7.75-7.75L14 6l-7.75 7.75zM9 3.5l3.5 3.5' : 'M14 7.4a6 6 0 0 1-8.5 5.4l-3.7 1.1 1.1-3.2A6 6 0 1 1 14 7.4Z'} />
            </svg>
          </MenuTrigger>
          <MenuPopup align="end" className="review-mode-menu">
            <MenuItem onClick={() => changePrefs({ editMode: false })}>Comment {!editing && <span aria-hidden="true">✓</span>}</MenuItem>
            <MenuItem onClick={() => changePrefs({ editMode: true })}>Edit {editing && <span aria-hidden="true">✓</span>}</MenuItem>
            <MenuSeparator />
            <MenuItem disabled={!proposals.openRewrite} onClick={proposals.openRewrite}>Request rewrite…</MenuItem>
          </MenuPopup>
        </Menu>}
      </> : null}
      documentBanner={<>
        {prControls.error && <p className="review-mutation-error" role="alert">{prControls.error}</p>}
        {sourceWarning && <div className="review-source-warning">
          <div role="alert"><strong>{sourceWarning.title}</strong><p>{sourceWarning.message}</p></div>
          <Button type="button" size="sm" variant="ghost" onClick={() => setSourceWarning(undefined)}>Dismiss</Button>
        </div>}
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
            threads={threads} activeThreadId={threadId} draftRange={composer?.target.scope === 'newThread' && composer.target.fileId === fileId ? composer.anchor : undefined} onOpenThread={openThread}
            imageDraft={composer?.target.scope === 'image' && composer.target.fileId === fileId ? composer.target.imageAnchor : undefined}
            onImageComment={imageAnchor => openComposer({ sourceVersion: snapshot.sourceVersion,
              target: { scope: 'image', fileId, imageAnchor } })}
            onComment={anchor => openComposer({ anchor, sourceVersion: snapshot.sourceVersion,
              target: { scope: 'newThread', fileId, anchorStart: anchor.startIdx, anchorEnd: anchor.endIdx } })} />
        </div>
        {blockEditing.editor}
        {prototypeFiles.length > 0 && <div className="review-prototype-panel" hidden={activeFile?.kind !== 'html'}>
          <ReviewPrototype ref={prototype} files={prototypeFiles} syncGeneration={prototypeSync}
            activeFileId={fileId} activeThreadId={threadId} threads={snapshot.threads}
            inspect={inspect} onInspectChange={setInspect} complete={complete}
            onComment={selectElement} onOpenThread={openThread} onSelectionState={updatePrototypeSelection}
            onReconcile={model.requestReconcile} />
        </div>}
      </>}
      threads={<section ref={threadList} aria-label="Review threads" className="review-thread-list">
        {snapshot.files.length > 1 && orderedThreads.length > 0 && <div className="review-thread-global">
          <label htmlFor="review-thread-jump">Jump to thread</label>
          <select id="review-thread-jump" value={threadId ?? ''} onChange={event => {
            const destination = orderedThreads.find(thread => thread.id === event.currentTarget.value);
            if (destination) revealThread(destination);
          }}>
            <option value="">Choose a thread</option>
            {orderedThreads.map(thread => <option key={thread.id} value={thread.id}>
              {thread.snippet || thread.text || `Comment on block ${thread.anchorStart}`} · {snapshot.files.find(file => file.id === thread.fileId)?.path ?? ''}
            </option>)}
          </select>
        </div>}
        {!threads.length && !composer && <p>Click on an element to comment.</p>}
        {threads.map(thread => {
          const open = showAll || thread.id === threadId;
          const resolution = snapshot.resolutions[thread.id];
          const messages = [...(snapshot.replies[thread.id] ?? []).map(item => ({ ...item, kind: 'reply', author: 'Reviewer' })),
            ...(snapshot.takes[thread.id] ?? []).map(item => ({ ...item, kind: 'take', author: 'Agent' }))]
            .sort((a, b) => a.createdAt.localeCompare(b.createdAt));
          return <article className="review-thread" data-reviewer-thread={thread.kind === 'user' ? '' : undefined}
            data-thread-id={thread.id} data-open={open ? '' : undefined} data-resolved={resolution ? '' : undefined}
            key={thread.id} ref={node => {
            if (node) threadCards.current.set(thread.id, node);
            else threadCards.current.delete(thread.id);
          }}>
            <button type="button" className="review-thread-heading" aria-expanded={open}
              disabled={complete} onClick={() => { setShowAll(false); setThreadId(open ? undefined : thread.id); setThreadFailure(undefined); }}>
              {thread.elementAnchor ? <strong className="review-element-label">{shortElementLabel(thread.breadcrumb, thread.elementAnchor) || thread.snippet || 'Comment'}</strong>
                : thread.imageAnchor ? <strong>{thread.breadcrumb || thread.snippet || 'Comment'}</strong> : <>
                <strong>#{thread.anchorStart}{thread.anchorEnd !== thread.anchorStart ? `–${thread.anchorEnd}` : ''}</strong> {thread.snippet || 'Comment'}
              </>}
              {resolution && <small>Resolved</small>}
            </button>
            {open && <div className="review-thread-body">
              {thread.audioId && <audio controls preload="none" aria-label="Voice note" src={`/api/audio/${encodeURIComponent(thread.audioId)}`} />}
              {thread.text && (thread.kind === 'user' ? <section className="review-thread-notes" aria-label="Your notes">
                <strong>Your notes</strong><div className="review-thread-note"><p className="review-thread-text">{thread.text}</p>
                  <time dateTime={thread.createdAt}>{new Date(thread.createdAt).toLocaleString()}</time></div>
              </section> : <p className="review-thread-text">{thread.text}</p>)}
              {messages.map(message => <div key={message.id} className="review-message" data-message-kind={message.kind}>
                <small>{message.author}</small><p className="review-thread-text">{message.text}</p>
              </div>)}
              {activity.threadStatus(thread.id)}
              {resolution && <p>Resolved{resolution.resolvedBy ? ` by ${resolution.resolvedBy}` : ''}{resolution.decision ? `: ${resolution.decision}` : ''}</p>}
              <div className="review-thread-actions">
                {orderedThreads.length > 1 && thread.id === threadId && <>
                  <Button type="button" variant="ghost" size="sm" disabled={selectedThreadIndex <= 0}
                    onClick={() => revealThread(orderedThreads[selectedThreadIndex - 1])}>Previous thread</Button>
                  <Button type="button" variant="ghost" size="sm" disabled={selectedThreadIndex >= orderedThreads.length - 1}
                    onClick={() => revealThread(orderedThreads[selectedThreadIndex + 1])}>Next thread</Button>
                </>}
                {!thread.orphaned && <Button type="button" variant="ghost" size="sm" onClick={() => jump(thread)}>Go to anchor</Button>}
                {!complete && <>
                  {resolution && <Button type="button" variant="outline" size="sm" onClick={() => void threadMutation(() => model.reopen(thread.id))}>Reopen</Button>}
                  {thread.kind !== 'prepopulated' && <Button type="button" variant="ghost-destructive" size="sm" onClick={() => void threadMutation(() => model.deleteThread(thread.id))}>Delete thread</Button>}
                </>}
              </div>
              {!complete && <ReviewFollowup draft={snapshot.drafts.followup[thread.id]?.text ?? ''} resolved={!!resolution}
                cmdEnter={prefs.cmdEnterToSend !== false} onShortcutChange={cmdEnterToSend => changePrefs({ cmdEnterToSend })}
                write={text => model.writeDraft({ scope: 'followup', threadId: thread.id }, text)}
                submit={(text, resolve) => resolve ? model.setResolved(thread.id, text || null) : model.reply(thread.id, text)} />}
            </div>}
          </article>;
        })}
        <Fail failure={threadFailure} />
        <ReviewThreadSelection rootRef={threadList} complete={complete} onQuote={quoteThread} />
      </section>}
      composerAnchor={!complete && composer?.target.scope === 'newThread' && composer.target.fileId === fileId && composer.anchor
        ? (() => doc.current?.anchorNode(composer.anchor!.startIdx) ?? null) : undefined}
      composer={composer && !complete ? <form key={composerKey} className="review-compose-form"
        onSubmit={event => { event.preventDefault(); void submit(composer); }}>
        <label htmlFor="review-compose-text">New comment</label>
        {composer.anchor && <p className="review-compose-anchor">#{composer.anchor.startIdx} · {composer.anchor.snippet}</p>}
        {composer.element && <p className="review-compose-anchor review-element-label">{shortElementLabel(composer.element.breadcrumb, composer.element.anchor)}</p>}
        {composer.element && prototypeStatus !== 'ready' && <p role="status">{prototypeStatus === 'stale'
          ? 'Prototype updated — checking selection…' : 'Element is gone — select it again'}</p>}
        {composer.target.scope === 'image' && <p className="review-compose-anchor">
          New {composer.target.imageAnchor.xEndPct !== undefined ? 'region' : 'point'} at {formatImagePercent(composer.target.imageAnchor.xPct)}%, {formatImagePercent(composer.target.imageAnchor.yPct)}%
        </p>}
        <Textarea id="review-compose-text" ref={input} value={composerText} rows={3} disabled={composerSending}
          placeholder="New comment anchored here… (Esc to cancel)"
          onChange={event => {
            setComposerText(event.currentTarget.value);
            if (composer.target.scope !== 'image') writeDraft(composer.target, event.currentTarget.value);
          }} onKeyDown={event => handleComposeKey(event, composer)} />
        <div className="review-thread-actions">
          <Button type="submit" disabled={sending || !composerText.trim() || (!!composer.element && prototypeStatus !== 'ready')}>
            {composerSending ? 'Posting…' : 'Post comment'}
          </Button>
          <Button type="button" variant="outline" disabled={composerSending} onClick={closeComposer}>Cancel</Button>
          <label className="review-compose-shortcut"><input type="checkbox" checked={prefs.cmdEnterToSend !== false}
            onChange={event => changePrefs({ cmdEnterToSend: event.target.checked })} /> ⌘ Enter to send</label>
        </div>
        <Fail failure={composeFailure} />
      </form> : null} />
    {takeNotice && <div className="review-take-notice" aria-label="Agent reply notification" role="group">
      <button type="button" onClick={() => {
        const thread = snapshot.threads.find(item => item.id === takeNotice.threadId);
        if (thread) revealThread(thread);
        dismissTake();
      }}><strong>Agent replied</strong><span>{takeNotice.text.slice(0, 120)}{takeNotice.text.length > 120 ? '…' : ''}</span></button>
      <button type="button" aria-label="Dismiss agent reply" onClick={dismissTake}>×</button>
    </div>}
    <Fail failure={finishFailure} />
    {finishing && <p role="status" className="review-announcement">Finishing review</p>}
    <p role="status" aria-live="polite" className="review-announcement">{announcement}</p>
    <SettingsDialog open={settings} onClose={() => setSettings(false)} returnFocus={() => focusReturn.current} prefs={prefs}
      onChange={changePrefs} extraControls={proposals.settingsControl} />
    {proposals.rewriteDialog}
    {prPublication.dialog}
    {!prSession && snapshot.verdictConfig && <VerdictDialog open={verdict && !complete} onClose={() => setVerdict(false)} returnFocus={() => focusReturn.current}
      config={snapshot.verdictConfig} onSubmit={finish} />}
  </>;
}
