import { reviewJson } from './review-api.ts';

export type DraftTarget =
  | { scope: 'newThread'; fileId: string; anchorStart: number; anchorEnd: number }
  | { scope: 'followup'; threadId: string };

export function draftKey(target: DraftTarget): string {
  return target.scope === 'newThread'
    ? `newThread:${target.fileId}|${target.anchorStart}-${target.anchorEnd}`
    : `followup:${target.threadId}`;
}

interface PendingDraft {
  tail: Promise<void>;
  echoes: Array<{ value: string | null }>;
  needsReconcile: boolean;
}

/** Queue writes per target so an older save cannot overwrite a newer clear. */
export function createDraftQueue(requestReconcile: () => void) {
  // A queued or failed write remains dirty until its most recent retry succeeds.
  const pending = new Map<string, PendingDraft>();
  let stopped = false;

  function write(target: DraftTarget, text: string): Promise<void> {
    if (stopped) return Promise.resolve();
    const { scope, ...location } = target;
    const path = scope === 'newThread' ? '/api/drafts/new-thread' : '/api/drafts/followup';
    const key = draftKey(target);
    let entry = pending.get(key);
    if (!entry) {
      entry = { tail: Promise.resolve(), echoes: [], needsReconcile: false };
      pending.set(key, entry);
    }
    const current = entry;
    const value = text.trim() ? text : null;
    const run = current.tail.catch(() => {}).then(async () => {
      if (stopped) return;
      const echo = { value };
      current.echoes.push(echo);
      try {
        if (value === null) await reviewJson(path, 'DELETE', location);
        else await reviewJson(path, 'POST', { ...location, text: value });
      } catch (error) {
        // The request may have committed even if the response was lost. Don't
        // count on its echo; read fresh state after the next successful write.
        const index = current.echoes.indexOf(echo);
        if (index !== -1) current.echoes.splice(index, 1);
        current.needsReconcile = true;
        throw error;
      }
    });
    current.tail = run;
    return run.then(() => {
      if (stopped || current.tail !== run) return;
      pending.delete(key);
      if (current.needsReconcile) requestReconcile();
    });
  }

  /** Ignore a remote write while the local form owns this draft's text. */
  function ignoreEvent(target: DraftTarget, value: string | null): boolean {
    const entry = pending.get(draftKey(target));
    if (!entry) return false;
    if (entry.echoes[0]?.value === value) entry.echoes.shift();
    else entry.needsReconcile = true;
    return true;
  }

  return {
    write,
    ignoreEvent,
    isDirty: (target: DraftTarget) => pending.has(draftKey(target)),
    stop() { stopped = true; pending.clear(); },
  };
}
