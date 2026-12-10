import { useEffect, useRef, useState, type ReactNode } from 'react';
import { reviewJson, ReviewApiError } from './review-api';
import { Button } from './siteplane/components/button';
import { Dialog, DialogClose, DialogDescription, DialogFooter, DialogHeader, DialogPanel, DialogPopup, DialogTitle } from './siteplane/components/dialog';
import { Textarea } from './siteplane/components/textarea';
import './review-proposals.css';

interface Hunk {
  id: number;
  oldAnchorIndices: number[];
  insertAfter: number;
  oldMarkdown: string;
  newMarkdown: string;
  newHtml: string;
}
interface Proposal {
  proposalId: string;
  fileId: string;
  summary: string;
  baseVersion: number;
  stale: boolean;
  origin: 'source' | 'proposal';
  hunks: Hunk[];
}
export interface ReviewProposalPreview {
  key: string;
  hunks: readonly Hunk[];
  skipped: readonly number[];
  busy: boolean;
  onChoose(id: number, use: boolean): void;
}
interface Listing { holdAgentEdits: boolean; proposals: Proposal[] }
interface ActionResult { proposalId: string; fileId: string; sourceVersion?: number }

export interface ReviewProposalsOptions {
  file: { id: string; kind: string } | undefined;
  /** The active file's revision; do not pass the global sourceVersion in multi-file sessions. */
  sourceVersion: number;
  local: boolean;
  complete: boolean;
  /** Increment on reconnect and on proposal.created/discarded/accepted/hold_changed (or proposals.updated). */
  eventSignal: number;
  /** Refresh state and rendered document after a successful accept. */
  onSourceUpdated(result: { fileId: string; sourceVersion?: number }): void | Promise<void>;
}

function message(error: unknown) { return error instanceof Error ? error.message : 'Request failed.'; }

/** One hook per review session, not per file: file switches retain the rewrite draft. */
export function useReviewProposals({ file, sourceVersion, local, complete, eventSignal, onSourceUpdated }: ReviewProposalsOptions): {
  rewriteDialog: ReactNode; openRewrite?: () => void; ribbon: ReactNode; settingsControl: ReactNode; documentPreview?: ReviewProposalPreview;
} {
  const [listing, setListing] = useState<Listing>();
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState('');
  const [refresh, setRefresh] = useState(0);
  const [failure, setFailure] = useState<{ text: string; retry: () => void }>();
  const [announcement, setAnnouncement] = useState('');
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const [holdPending, setHoldPending] = useState(false);
  const holdPendingRef = useRef(false);
  const [rewriteOpen, setRewriteOpen] = useState(false);
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [preview, setPreview] = useState<{ key: string; skipped: number[] }>();
  const requestId = useRef(0);
  const fileId = file?.id;
  const currentFileId = fileId ?? '';
  const available = local && !complete && file?.kind === 'markdown';
  const proposal = listing?.proposals.find(item => item.fileId === fileId);
  const proposalKey = `${fileId}:${proposal?.proposalId}`;
  const showing = preview?.key === proposalKey;
  const skipped = showing ? preview.skipped : [];
  // The server's per-file stale bit is authoritative: other files can advance the global revision.
  const stale = !!proposal && (proposal.stale || sourceVersion > proposal.baseVersion);

  useEffect(() => { setPreview(undefined); }, [fileId]);
  useEffect(() => {
    if (!local || complete) { requestId.current++; return; }
    const id = ++requestId.current;
    setLoading(true);
    reviewJson<Listing>('/api/proposals').then(data => {
      if (id !== requestId.current) return;
      setListing(previous => holdPendingRef.current ? { ...data, holdAgentEdits: previous?.holdAgentEdits ?? data.holdAgentEdits } : data);
      setLoadError('');
    }).catch(error => { if (id === requestId.current) setLoadError(message(error)); })
      .finally(() => { if (id === requestId.current) setLoading(false); });
    return () => { requestId.current++; };
  }, [local, complete, eventSignal, refresh]);

  function reload() { setRefresh(value => value + 1); }
  function report(text: string, retry?: () => void) {
    setFailure(retry ? { text, retry } : undefined);
    setAnnouncement(text);
  }
  async function setHold(hold: boolean) {
    if (!local || complete || holdPendingRef.current || !listing) return;
    const prior = listing.holdAgentEdits;
    holdPendingRef.current = true;
    setHoldPending(true);
    setListing(current => current && { ...current, holdAgentEdits: hold });
    setFailure(undefined);
    try {
      await reviewJson('/api/proposals/hold', 'PUT', { hold });
      report(hold ? 'Agent changes now wait for your review.' : 'Agent changes now apply without review.');
    } catch (error) {
      setListing(current => current && { ...current, holdAgentEdits: prior });
      report(`Could not change review setting: ${message(error)}`, () => void setHold(hold));
    } finally {
      holdPendingRef.current = false;
      setHoldPending(false);
      reload();
    }
  }
  async function requestRewrite(id: string, instruction: string) {
    if (!available || busyRef.current) return;
    busyRef.current = true; setBusy(true); setFailure(undefined);
    try {
      await reviewJson('/api/rewrite', 'POST', { instruction: instruction.trim(), fileId: id });
      setDrafts(previous => ({ ...previous, [id]: '' }));
      setRewriteOpen(false);
      report('Rewrite requested. Review the proposed version before applying it.');
    } catch (error) {
      report(`Could not request a rewrite: ${message(error)}`, () => void requestRewrite(id, instruction));
    } finally { busyRef.current = false; setBusy(false); }
  }
  async function act(item: Proposal, kind: 'accept' | 'discard', ids?: number[], redo = false) {
    if (!available || busyRef.current || (kind === 'accept' && (stale || ids?.length === 0))) return;
    busyRef.current = true; setBusy(true); setFailure(undefined);
    try {
      const result = await reviewJson<ActionResult>(`/api/proposals/${encodeURIComponent(item.proposalId)}/${kind}`,
        'POST', kind === 'accept' ? ids === undefined ? {} : { hunkIds: ids } : { redo });
      // An event may already have installed a newer proposal for this file.
      setListing(current => current && { ...current, proposals: current.proposals.filter(p => p.proposalId !== result.proposalId) });
      setPreview(undefined);
      report(kind === 'accept' ? 'Document updated.' : redo ? 'Another rewrite requested.' : 'Suggestion discarded.');
      reload();
      if (kind === 'accept') {
        try { await onSourceUpdated(result); }
        catch (error) { report(`Document updated, but refresh failed: ${message(error)}`, reload); }
      }
    } catch (error) {
      report(`Could not ${kind === 'accept' ? 'update the document' : 'discard the suggestion'}: ${message(error)}`,
        () => void act(item, kind, ids, redo));
      if (error instanceof ReviewApiError && (error.status === 404 || error.status === 409)) reload();
    } finally { busyRef.current = false; setBusy(false); }
  }

  useEffect(() => {
    if (!available || !proposal || stale || rewriteOpen) return;
    const shortcut = (event: KeyboardEvent) => {
      if (event.key !== 'Enter' || !(event.metaKey || event.ctrlKey) || event.shiftKey || event.altKey || busyRef.current) return;
      const target = event.target;
      if (target instanceof HTMLElement && (target.isContentEditable || target.closest('input, textarea, select, [contenteditable="true"]'))) return;
      const ids = showing ? proposal.hunks.filter(h => !skipped.includes(h.id)).map(h => h.id) : undefined;
      if (ids?.length === 0) return;
      event.preventDefault();
      void act(proposal, 'accept', ids);
    };
    document.addEventListener('keydown', shortcut);
    return () => document.removeEventListener('keydown', shortcut);
  });

  if (!local) return { rewriteDialog: null, ribbon: null, settingsControl: null };
  const error = failure && <p className="review-proposal-error" role="alert">{failure.text} <Button type="button" variant="outline" onClick={failure.retry}>Retry</Button></p>;
  const live = <span className="review-proposal-sr" aria-live="polite" aria-atomic="true">{announcement}</span>;
  const rewriteDialog = available && <Dialog open={rewriteOpen} onOpenChange={open => { if (!open && !busy) setRewriteOpen(false); }}>
      <DialogPopup size="sm" className="review-proposal-dialog" showCloseButton={false}>
        <DialogHeader><DialogTitle>Request rewrite</DialogTitle><DialogDescription>Tell the agent what to change in this document.</DialogDescription></DialogHeader>
        <DialogPanel><label htmlFor="review-rewrite-instruction">Instructions (optional)</label>
          <Textarea id="review-rewrite-instruction" rows={4} value={drafts[currentFileId] ?? ''}
            onKeyDown={event => { if (event.key === 'Enter' && (event.metaKey || event.ctrlKey)) { event.preventDefault(); void requestRewrite(currentFileId, drafts[currentFileId] ?? ''); } }}
            onChange={event => setDrafts(current => ({ ...current, [currentFileId]: event.currentTarget.value }))} />
        </DialogPanel>
        <DialogFooter><DialogClose render={<Button type="button" variant="ghost" disabled={busy} />}>Cancel</DialogClose>
          <Button type="button" disabled={busy} onClick={() => void requestRewrite(currentFileId, drafts[currentFileId] ?? '')}>{busy ? 'Sending…' : 'Request rewrite'}</Button></DialogFooter>
      </DialogPopup>
  </Dialog>;
  const settingsControl = !complete && <div className="review-proposal-setting">
    <Button type="button" variant="outline" aria-pressed={listing?.holdAgentEdits ?? false} disabled={holdPending || !listing}
      onClick={() => void setHold(!listing?.holdAgentEdits)}>Review changes before applying: {listing?.holdAgentEdits ? 'On' : 'Off'}</Button>
    <span className="review-proposal-help">When on, agent changes wait for your approval.</span>
  </div>;
  const documentPreview: ReviewProposalPreview | undefined = available && showing && !stale && proposal ? {
    key: proposalKey, hunks: proposal.hunks, skipped, busy,
    onChoose(id, use) {
      if (busyRef.current) return;
      setPreview(previous => previous?.key === proposalKey ? {
        key: proposalKey, skipped: use ? previous.skipped.filter(value => value !== id)
          : previous.skipped.includes(id) ? previous.skipped : [...previous.skipped, id],
      } : previous);
    },
  } : undefined;
  const ribbon = <div className="review-proposal-area">{live}{error}
    {available && loading && !listing && <p role="status">Loading suggestions…</p>}
    {available && loadError && <p role="alert">Could not load suggestions: {loadError} <Button type="button" variant="outline" onClick={reload}>Retry</Button></p>}
    {available && proposal && <section className="review-proposal-ribbon" aria-label="Suggested document change">
      <div className="review-proposal-lead"><strong>{stale ? 'The document changed since this proposal was made.' : 'Suggested change:'}</strong> {proposal.summary || (proposal.origin === 'source' ? 'Edit to this document' : 'Rewrite to this document')}</div>
      <div className="review-proposal-actions">
        {stale ? <Button type="button" disabled={busy} onClick={() => void act(proposal, 'discard', undefined, true)}>Request another rewrite</Button> : <>
          <Button type="button" variant="outline" disabled={busy} aria-expanded={showing} onClick={() => setPreview(showing ? undefined : { key: proposalKey, skipped: [] })}>{showing ? 'Hide changes' : `${proposal.hunks.length} change${proposal.hunks.length === 1 ? '' : 's'}`}</Button>
          <Button type="button" disabled={busy || (showing && skipped.length === proposal.hunks.length)}
            title="Update document (Command or Control + Enter)"
            onClick={() => void act(proposal, 'accept', showing ? proposal.hunks.filter(h => !skipped.includes(h.id)).map(h => h.id) : undefined)}>
            {busy ? 'Updating…' : showing && skipped.length ? `Update document (${proposal.hunks.length - skipped.length} of ${proposal.hunks.length})` : 'Update document'}
          </Button>
        </>}
        <Button type="button" variant="ghost" disabled={busy} onClick={() => void act(proposal, 'discard')}>Discard suggestion</Button>
      </div>
    </section>}
  </div>;
  return { rewriteDialog, openRewrite: available && !busy ? () => setRewriteOpen(true) : undefined, ribbon, settingsControl, documentPreview };
}
