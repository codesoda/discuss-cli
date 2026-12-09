import { useRef, useState, type ReactNode } from 'react';
import { reviewJson } from './review-api';
import { nextUnviewed, viewedForHead, type PrSession, type PrViewedFile } from './review-pr-state';
import './review-pr-controls.css';

export type ReviewPrControlsOptions = {
  session: PrSession | null | undefined;
  activeFileId: string | null;
  /** IDs in the sidebar's actual rendered tree order, not import order. */
  treeOrder: readonly string[];
  complete: boolean;
  onSelectFile(fileId: string): void;
  /** Re-read the server snapshot after a successful mutation or a stale-head response. */
  onRefresh(): void | Promise<void>;
};

function PrIdentity({ session }: { session: PrSession }) {
  const pr = session.pr;
  const label = pr ? `${pr.owner}/${pr.repo}#${pr.number}` : session.demo ? 'Example pull request' : 'Importing pull request…';
  const identity = session.demo || !pr
    ? <span>{label}</span>
    : <a href={pr.url} target="_blank" rel="noopener noreferrer">{label}</a>;
  const phase = session.phase === 'loading' ? 'Importing' : session.phase === 'preparing' ? 'Preparing summary'
    : session.phase === 'failed' ? 'Publication failed' : session.phase === 'published' ? 'Published'
      : session.phase === 'publishing' ? 'Publishing' : session.phase === 'reviewing' ? 'Reviewing' : 'Draft in progress';
  return <div className="review-pr-identity" aria-label="Pull request" aria-live="polite">
    {identity}
    {pr && <span className="review-pr-detail" title={pr.title}>{pr.title} · @{pr.author} · {pr.baseRef} → {pr.headRef}</span>}
    <span className="review-pr-phase">{phase}</span>
    {pr && !session.demo && <a href={`${pr.url}/files`} target="_blank" rel="noopener noreferrer">Files on GitHub</a>}
  </div>;
}

export function useReviewPrControls({ session, activeFileId, treeOrder, complete, onSelectFile, onRefresh }: ReviewPrControlsOptions) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const current = useRef({ session, activeFileId, treeOrder, onSelectFile });
  current.current = { session, activeFileId, treeOrder, onSelectFile };
  const canReview = !!session?.pr && session.phase === 'reviewing' && !complete;
  const viewed = activeFileId ? viewedForHead(session, activeFileId) : undefined;
  const activeIsDiff = !!activeFileId && !!session?.files.some(file => file.fileId === activeFileId);
  async function setViewed(fileId: string, checked: boolean) {
    if (!canReview || busy || !session?.pr || !session.files.some(file => file.fileId === fileId)) return;
    const headSha = session.pr.headSha;
    setBusy(true);
    setError(null);
    try {
      if (checked) {
        const record = await reviewJson<PrViewedFile>(`/api/pr/files/${encodeURIComponent(fileId)}/viewed`, 'POST');
        // Do not advance on a response for a different imported head.
        if (record.headSha !== headSha || record.fileId !== fileId) {
          setError('The pull request head changed. Refresh before marking another file viewed.');
          return;
        }
        await onRefresh();
        const latest = current.current;
        if (latest.session?.pr?.headSha !== headSha) {
          setError('The pull request head changed. Refresh before marking another file viewed.');
          return;
        }
        if (latest.activeFileId === fileId && latest.session.phase === 'reviewing') {
          const next = nextUnviewed(latest.treeOrder, fileId, {
            ...latest.session, viewedFiles: [...latest.session.viewedFiles.filter(file => file.fileId !== fileId), record],
          });
          if (next) latest.onSelectFile(next);
        }
      } else {
        await reviewJson(`/api/pr/files/${encodeURIComponent(fileId)}/viewed`, 'DELETE');
        await onRefresh();
      }
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Could not save viewed state. Retry.');
      try { await onRefresh(); } catch { /* Keep the mutation error visible. */ }
    } finally {
      setBusy(false);
    }
  }

  const toolbar: ReactNode = session ? <PrIdentity session={session} /> : null;
  const viewedControl: ReactNode = activeIsDiff && session && <label className="review-pr-viewed">
    <input type="checkbox" checked={!!viewed} disabled={!canReview || busy}
      onChange={event => void setViewed(activeFileId, event.currentTarget.checked)}
      aria-label={`Mark ${session.files.find(file => file.fileId === activeFileId)?.path ?? 'file'} as viewed`} />
    Viewed
    {viewed && <small title={`Viewed at ${viewed.viewedAt} for PR head ${viewed.headSha}`}>
      {viewed.viewedAt} · {viewed.headSha.slice(0, 8)}
    </small>}
  </label>;
  return { toolbar, viewedControl, error };
}
