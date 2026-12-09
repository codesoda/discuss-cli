import { useEffect, useRef, useState, type ReactNode } from 'react';
import { reviewJson, ReviewApiError } from './review-api';
import type { PrDestination, PrDraft, PrPhase, PrPublicationResult, PrReviewAction, PrSession } from './review-pr-state';
import { Button } from './siteplane/components/button';
import { Dialog, DialogDescription, DialogFooter, DialogHeader, DialogPanel, DialogPopup, DialogTitle } from './siteplane/components/dialog';
import { Textarea } from './siteplane/components/textarea';
import './review-pr-publication.css';

interface Confirmation { draftId: string; revision: number; digest: string; previewGfm: string; previewHtml: string }
interface Edits { draftId: string; revision: number; action: PrReviewAction; summary: string; items: { itemId: string; include: boolean; text: string }[] }
export interface ReviewPrPublicationOptions { session: PrSession | null | undefined; complete: boolean; onRefresh(): void }

export function destinationDescription(destination: PrDestination, demo: boolean): { label: string; context: string } {
  if (destination.kind === 'none') return { label: 'Will not publish', context: destination.reason || 'No GitHub destination is available.' };
  if (destination.kind === 'existingReviewThread') return {
    label: demo ? 'Demo target: existing review thread' : 'Reply to existing review thread',
    context: `${demo ? 'Synthetic' : 'GitHub'} root comment #${destination.rootCommentId}`,
  };
  return {
    label: demo ? 'Demo target: new inline comment' : 'New review comment',
    context: `${destination.path} · ${destination.side.toUpperCase()} line ${destination.line}`,
  };
}

export function draftUpdate(draft: PrDraft): Edits {
  return { draftId: draft.draftId, revision: draft.revision, action: draft.action, summary: draft.summary,
    items: draft.items.map(item => ({ itemId: item.id, include: item.include, text: item.text })) };
}

const previewTags = new Set('a blockquote br code del div em h1 h2 h3 h4 h5 h6 hr li ol p pre span strong table tbody td th thead tr ul'.split(' '));

function RenderedPreview({ html }: { html: string }) {
  const host = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const template = document.createElement('template');
    template.innerHTML = html;
    // A private preview must not load remote content or mount active controls.
    const copy = (node: Node): Node | null => {
      if (node.nodeType === Node.TEXT_NODE) return document.createTextNode(node.textContent ?? '');
      if (!(node instanceof Element)) return null;
      if (node.matches('input[type="checkbox"][disabled]')) return document.createTextNode(node.hasAttribute('checked') ? '☑' : '☐');
      const tag = node.localName;
      if (!previewTags.has(tag)) return null;
      const clean = document.createElement(tag);
      if (tag === 'a') {
        const href = node.getAttribute('href')?.trim() ?? '';
        if (/^(https?:\/\/|mailto:|#|\/(?![/\\]))/i.test(href)) {
          clean.setAttribute('href', href);
          clean.setAttribute('target', '_blank');
          clean.setAttribute('rel', 'noopener noreferrer');
        }
      }
      if (tag === 'ol' && /^\d+$/.test(node.getAttribute('start') ?? '')) clean.setAttribute('start', node.getAttribute('start')!);
      for (const child of node.childNodes) { const item = copy(child); if (item) clean.append(item); }
      return clean;
    };
    const nodes = Array.from(template.content.childNodes, copy).filter((node): node is Node => node !== null);
    host.current?.replaceChildren(...nodes);
  }, [html]);
  return <section className="review-pr-rendered" aria-label="Secondary rendered preview">
    <h3>Secondary rendered preview</h3><div ref={host} />
  </section>;
}

function message(error: unknown): string { return error instanceof Error ? error.message : 'Request failed.'; }
function ambiguous(error: unknown): boolean {
  return !(error instanceof ReviewApiError) || error.code === 'stale_draft' || error.code === 'invalid_pr_phase';
}

/** The caller refreshes the session on pr.draft.ready and pr.publication.{failed,succeeded} events. */
export function useReviewPrPublication({ session, complete, onRefresh }: ReviewPrPublicationOptions): { dialog: ReactNode; open(): void } {
  const [open, setOpen] = useState(false);
  const [phase, setPhase] = useState<PrPhase>('reviewing');
  const [draft, setDraft] = useState<PrDraft>();
  const [confirmation, setConfirmation] = useState<Confirmation>();
  const [result, setResult] = useState<PrPublicationResult>();
  const [busy, setBusy] = useState(false);
  const [checkNeeded, setCheckNeeded] = useState(false);
  const [checking, setChecking] = useState(false);
  const busyRef = useRef(false);
  const prepareAccepted = useRef(false);
  const [error, setError] = useState('');
  const [status, setStatus] = useState('');
  const [retry, setRetry] = useState<(() => void) | null>(null);
  const demo = !!session?.demo;
  const phaseRef = useRef(phase);
  phaseRef.current = phase;
  const draftRef = useRef(draft);
  draftRef.current = draft;

  useEffect(() => {
    if (!session || complete) { if (complete) setOpen(false); return; }
    // A socket event may arrive before the prepare/publish HTTP response. Never replace
    // the editable copy with an older pending response, or unlock a pending publication.
    if (session.phase === 'published') { setOpen(false); return; }
    if (session.phase === 'publishing') {
      setPhase('publishing'); setCheckNeeded(false);
      setStatus(demo ? 'Simulating locally…' : 'Publishing… Keep this tab open.'); return;
    }
    if (session.phase === 'failed') {
      if (session.draft) { setDraft(session.draft); draftRef.current = session.draft; }
      setResult(session.publicationResult ?? undefined);
      setPhase('failed'); setCheckNeeded(false); setBusy(false); busyRef.current = false;
      return;
    }
    if (session.phase === 'preparing') { setPhase('preparing'); return; }
    if (session.phase === 'confirming') {
      // A stale snapshot must not release a publish operation whose outcome is unknown.
      if (phaseRef.current !== 'publishing') setPhase('confirming');
      return;
    }
    if (session.phase === 'editing' && session.draft && !session.draft.summaryPending) {
      // Do not overwrite unsaved typing when an unrelated state refresh occurs.
      if (phaseRef.current === 'preparing' || !draftRef.current || draftRef.current.draftId !== session.draft.draftId) {
        setDraft(session.draft); draftRef.current = session.draft;
        setPhase('editing'); setBusy(false); busyRef.current = false;
      }
    }
  }, [session, complete, demo, onRefresh]);

  function fail(text: string, action?: () => void) { setError(text); setRetry(() => action ?? null); setBusy(false); busyRef.current = false; }
  function start(text: string) { busyRef.current = true; setBusy(true); setError(''); setRetry(null); setStatus(text); }
  function show() {
    if (!session || complete || session.phase === 'loading' || session.phase === 'published') return;
    setOpen(true);
    setError(''); setRetry(null);
    if (session.phase === 'reviewing') { void prepare(); return; }
    setPhase(session.phase);
    if (session.draft && !session.draft.summaryPending) setDraft(session.draft);
    if (session.phase === 'editing' && !session.draft) void loadDraft();
    if (session.phase === 'preparing') setStatus('Generating the review summary…');
    if (session.phase === 'publishing') setStatus(demo ? 'Simulating locally…' : 'Publishing… Keep this tab open.');
    if (session.phase === 'failed') setResult(session.publicationResult ?? undefined);
  }
  async function prepare() {
    if (busyRef.current) return;
    prepareAccepted.current = false;
    setPhase('preparing'); start('Starting draft preparation…');
    try {
      const response = await reviewJson<PrDraft | { draft: PrDraft }>('/api/pr/prepare', 'POST', {});
      const next = 'draft' in response ? response.draft : response;
      prepareAccepted.current = true;
      if (phaseRef.current !== 'preparing' || (draftRef.current?.draftId === next.draftId && !draftRef.current.summaryPending && draftRef.current.revision >= next.revision)) return;
      if (next.summaryPending) { setStatus(demo ? 'Building the local demo summary…' : 'Generating an AI review summary…'); setBusy(false); busyRef.current = false; }
      else { setDraft(next); setPhase('editing'); setBusy(false); busyRef.current = false; }
      onRefresh();
    } catch (cause) { fail(`Draft preparation could not start: ${message(cause)}`, () => void prepare()); }
  }
  async function loadDraft() {
    if (busyRef.current) return;
    start('Loading saved draft…');
    try { const next = await reviewJson<PrDraft>('/api/pr/draft'); setDraft(next); setPhase('editing'); setBusy(false); busyRef.current = false; }
    catch (cause) { fail(`Could not load saved draft: ${message(cause)}`, () => void loadDraft()); }
  }
  async function recover(edits: Edits): Promise<boolean> {
    try {
      const state = await reviewJson<{ prSession?: PrSession }>('/api/state');
      if (state.prSession?.phase === 'confirming') await reviewJson('/api/pr/cancel', 'POST', { mode: 'confirm' });
      const current = await reviewJson<PrDraft>('/api/pr/draft');
      const changes = new Map(edits.items.map(item => [item.itemId, item]));
      const recovered = { ...current, action: current.reviewCompleted ? current.action : edits.action,
        summary: current.reviewCompleted ? current.summary : edits.summary,
        items: current.items.map(item => {
          const change = changes.get(item.id);
          return item.completed || !change ? item : { ...item, include: change.include && item.publishable, text: change.text };
        }) };
      setDraft(recovered); setConfirmation(undefined); setPhase('editing'); setStatus('Recovered the server draft and your local edits. Preview again when ready.');
      return true;
    } catch { return false; }
  }
  async function preview() {
    if (busyRef.current || !draft) return;
    const edits = draftUpdate(draft);
    start('Saving every draft item…');
    try {
      const saved = await reviewJson<PrDraft>('/api/pr/draft', 'POST', edits);
      setDraft(saved);
      setStatus('Building exact GitHub preview…');
      const next = await reviewJson<Confirmation>('/api/pr/confirm', 'POST', { draftId: saved.draftId, revision: saved.revision });
      setConfirmation(next); setPhase('confirming'); setBusy(false); busyRef.current = false;
      onRefresh();
    } catch (cause) {
      if (ambiguous(cause) && await recover(edits)) { setBusy(false); busyRef.current = false; return; }
      fail(`Preview was not created. Your edits are still here: ${message(cause)}`, () => void preview());
    }
  }
  async function back() {
    if (busyRef.current) return;
    start('Returning to draft…');
    try { await reviewJson('/api/pr/cancel', 'POST', { mode: 'confirm' }); setConfirmation(undefined); setPhase('editing'); setBusy(false); busyRef.current = false; onRefresh(); }
    catch (cause) { fail(`Could not return to the draft: ${message(cause)}`, () => void back()); }
  }
  async function cancel() {
    if (busyRef.current || phase === 'publishing') return;
    if (phase === 'preparing' && !prepareAccepted.current && session?.phase === 'reviewing') { setOpen(false); return; }
    start('Returning to review…');
    try { await reviewJson('/api/pr/cancel', 'POST', { mode: 'review' }); setOpen(false); setPhase('reviewing'); setConfirmation(undefined); prepareAccepted.current = false; setBusy(false); busyRef.current = false; onRefresh(); }
    catch (cause) { fail(`Could not return to review. Your draft remains saved: ${message(cause)}`, () => void cancel()); }
  }
  async function publish() {
    if (busyRef.current || !confirmation || result?.unknownOperations?.length) return;
    setCheckNeeded(false);
    setPhase('publishing'); start(demo ? 'Simulating locally…' : 'Publishing… Keep this tab open.');
    try {
      await reviewJson('/api/pr/publish', 'POST', { draftId: confirmation.draftId, revision: confirmation.revision, digest: confirmation.digest });
      // 202/200 acknowledges the request, not the outcome. Stay locked until the
      // publication event or an authoritative refreshed session reports success/failure.
      onRefresh();
    } catch (cause) {
      if (cause instanceof ReviewApiError && ['stale_confirmation', 'empty_review', 'summary_required', 'draft_not_found'].includes(cause.code ?? '')) {
        // These rejections occur before the server creates a publish request.
        setConfirmation(undefined);
        setPhase('confirming');
        setStatus('Publication did not start. Return to the draft and create a new preview.');
        fail(message(cause));
      } else {
        setStatus(`Publication start is not confirmed: ${message(cause)}. Check the server status before trying again.`);
        setCheckNeeded(true);
      }
      onRefresh();
    }
  }
  async function checkPublication() {
    if (!checkNeeded || checking) return;
    setChecking(true);
    try {
      const state = await reviewJson<{ prSession?: PrSession }>('/api/state');
      const remote = state.prSession;
      if (!remote) { setStatus('The server did not report a PR session. Check again before retrying.'); return; }
      if (remote.phase === 'confirming') {
        const sameDraft = remote.draft?.draftId === confirmation?.draftId && remote.draft?.revision === confirmation?.revision;
        if (!sameDraft) setConfirmation(undefined);
        setDraft(remote.draft);
        setPhase('confirming');
        setStatus(sameDraft ? 'The server is still waiting for the exact confirmation. Press OK to try again.' : 'The server preview changed. Return to the draft and create a new preview.');
      } else if (remote.phase === 'editing' || remote.phase === 'reviewing') {
        setConfirmation(undefined);
        setDraft(remote.draft);
        setPhase(remote.phase);
        setStatus('The previous confirmation is no longer active. Nothing will publish from that preview.');
        if (remote.phase === 'reviewing') setOpen(false);
      } else if (remote.phase === 'failed') {
        setDraft(remote.draft); setResult(remote.publicationResult); setPhase('failed');
        setStatus('The server reported a failed publication.');
      } else if (remote.phase === 'publishing' || remote.phase === 'published') {
        onRefresh();
        setStatus(remote.phase === 'publishing' ? 'The server is processing the submitted review. Do not retry.' : 'The server reports that the review was published.');
        return;
      } else { setStatus('The server could not confirm the operation. Check again before retrying.'); return; }
      setCheckNeeded(false); setBusy(false); busyRef.current = false;
    } catch (cause) { setStatus(`Could not check publication status: ${message(cause)}`); }
    finally { setChecking(false); }
  }
  function dismiss() { if (!busyRef.current && phase !== 'publishing') void cancel(); }
  const unknown = result?.unknownOperations?.length ?? 0;
  const dialog = <Dialog open={open} onOpenChange={next => { if (!next) dismiss(); }}>
    <DialogPopup size="lg" showCloseButton={false} className="review-pr-publication">
      <DialogHeader><DialogTitle>{demo ? 'Simulate demo PR review' : 'Publish GitHub review'}</DialogTitle>
        <DialogDescription>{phase === 'editing' ? `Draft revision ${draft?.revision ?? '—'}` : phase === 'confirming' ? `Confirm draft revision ${confirmation?.revision ?? draft?.revision ?? '—'}` : phase === 'publishing' ? 'Publishing' : phase === 'failed' ? 'Publication failed' : 'Preparing draft'}</DialogDescription></DialogHeader>
      <DialogPanel>
        {phase === 'preparing' && <p>{demo ? 'Collecting your review threads into a local-only simulation draft.' : 'Collecting review threads into a server-owned draft. Your review remains open.'}</p>}
        {phase === 'editing' && draft && <>
          <fieldset disabled={busy || !!draft.reviewCompleted} className="review-pr-action"><legend>Review action</legend>
            {([['approve', 'Approve'], ['requestChanges', 'Request changes'], ['commentOnly', 'Comment only']] as const).map(([action, label]) =>
              <label key={action}><input type="radio" name="pr-review-action" value={action} checked={draft.action === action} onChange={() => setDraft({ ...draft, action })} />{label}</label>)}</fieldset>
          <label className="review-pr-field" htmlFor="pr-review-summary">{demo ? 'Deterministic demo review summary' : 'AI-generated review summary'}</label>
          <Textarea id="pr-review-summary" rows={5} value={draft.summary} disabled={busy || !!draft.reviewCompleted} title={draft.reviewCompleted ? 'Already published as part of the grouped review' : undefined}
            onChange={event => setDraft({ ...draft, summary: event.currentTarget.value })} />
          <h3>Review comments ({draft.items.length})</h3>
          <div className="review-pr-items">{draft.items.map((item, index) => {
            const target = destinationDescription(item.destination, demo);
            return <section className="review-pr-item" key={item.id}>
              <div className="review-pr-item-head"><div><strong>{target.label}</strong><div className="review-pr-muted">{target.context}</div></div>
                <label><input type="checkbox" checked={item.include} disabled={busy || !item.publishable || !!item.completed}
                  aria-label={`Include comment ${index + 1} in ${demo ? 'demo' : 'GitHub'} review`}
                  onChange={event => setDraft({ ...draft, items: draft.items.map(row => row.id === item.id ? { ...row, include: event.target.checked } : row) })} />Include</label></div>
              {item.destination.kind === 'newInlineComment' && item.destination.approximate && <p>Approximate target: verify the path, side, line, and context note before publishing.</p>}
              {item.completed && <p>Already published — this destination and text are locked to prevent duplicate comments.</p>}
              {!item.publishable && <p>Will not publish: {item.destination.kind === 'none' ? item.destination.reason : 'no valid GitHub destination'}</p>}
              <label className="review-pr-field" htmlFor={`review-pr-item-${index}`}>Comment {index + 1}</label>
              <Textarea id={`review-pr-item-${index}`} rows={3} value={item.text} disabled={busy || !!item.completed}
                onChange={event => setDraft({ ...draft, items: draft.items.map(row => row.id === item.id ? { ...row, text: event.currentTarget.value } : row) })} />
            </section>;
          })}</div>
        </>}
        {phase === 'confirming' && (confirmation ? <>
          <h3>Exact GitHub-flavored Markdown</h3><pre className="review-pr-preview" data-testid="pr-preview-gfm">{confirmation.previewGfm}</pre>
          <RenderedPreview html={confirmation.previewHtml} />
          <p className="review-pr-muted">{demo ? 'This is a local simulation. No GitHub command or publication request can run.' : 'The exact Markdown above is the publication preview. No GitHub request runs until you press OK.'}</p>
        </> : <p>The exact preview is not available after this page reload. Go back to the saved draft and create it again. Nothing will publish until you press OK.</p>)}
        {phase === 'publishing' && <p>{demo ? 'Simulating the exact confirmed review locally. No GitHub command or publication request can run.' : 'Publishing the exact confirmed review and selected comments to GitHub.'}</p>}
        {phase === 'failed' && <><h3>{demo ? 'Local simulation did not complete.' : 'GitHub did not accept the complete publication.'}</h3>
          <p>{result?.error?.message ?? 'Publication failed; no error details were provided.'}{result?.error?.code && ` (${result.error.code})`}</p>
          <p>{unknown ? 'Retry is blocked until the unknown operation outcomes are reconciled. Your draft remains saved.' : 'Your action, summary, comment text, and include choices remain in the saved draft.'}</p></>}
        {status && <p role="status" aria-live="polite">{status}</p>}
        {error && <p role="alert">{error} {retry && <Button type="button" variant="outline" disabled={busy} onClick={retry}>Retry</Button>}</p>}
      </DialogPanel>
      <DialogFooter>
        {phase === 'publishing' && checkNeeded && <Button type="button" variant="outline" disabled={checking} onClick={() => void checkPublication()}>Check publication status</Button>}
        {phase !== 'publishing' && <Button type="button" variant="ghost" disabled={busy} onClick={() => void cancel()}>Cancel</Button>}
        {phase === 'editing' && <Button type="button" disabled={busy || !draft} onClick={() => void preview()}>Preview</Button>}
        {phase === 'confirming' && <Button type="button" variant="outline" disabled={busy} onClick={() => void back()}>Go back</Button>}
        {phase === 'confirming' && confirmation && <Button type="button" disabled={busy} onClick={() => void publish()}>{demo ? 'OK — Simulate locally' : 'OK — Publish'}</Button>}
        {phase === 'failed' && <Button type="button" variant="outline" disabled={busy} onClick={() => void back()}>Edit draft</Button>}
        {phase === 'failed' && confirmation && !unknown && <Button type="button" disabled={busy} onClick={() => void publish()}>Retry exact publication</Button>}
      </DialogFooter>
    </DialogPopup>
  </Dialog>;
  return { dialog, open: show };
}
