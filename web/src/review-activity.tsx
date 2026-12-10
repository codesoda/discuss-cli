import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import { reviewJson } from './review-api';
import type { ReviewActivity, ReviewSnapshot } from './review-model';
import './review-activity.css';

export interface AgentStatus {
  id: string;
  label: string;
  threadId?: string;
  startedAt: string;
}

export interface ReviewActivityOptions {
  snapshot: ReviewSnapshot;
  complete: boolean;
  local: boolean;
}

type ActivityEntry = { status: 'thinking' | 'replying'; expiresAt: number; lastTakeId?: string };
type ThreadIndicator = { kind: 'activity' | 'pending' | 'stale'; label: string };

const REPLY_WAIT_MS = 5 * 60 * 1000;
const STATUS_TTL_MS = 10 * 60 * 1000;

function lastTakeId(snapshot: ReviewSnapshot, threadId: string): string | undefined {
  return snapshot.takes[threadId]?.at(-1)?.id;
}

/** Pure projection: neither the activity lease nor agent status is persisted in review state. */
export function deriveReviewActivity(snapshot: ReviewSnapshot, statuses: readonly AgentStatus[],
  activities: Readonly<Record<string, ActivityEntry>>, now: number, complete: boolean, local: boolean) {
  const threads: Record<string, ThreadIndicator> = {};
  const header: string[] = [];
  let nextTransition = Infinity;
  if (complete) return { threads, header, nextTransition };
  const liveStatuses = local ? statuses.filter(status => {
    const started = Date.parse(status.startedAt);
    if (!status.label || !Number.isFinite(started) || now - started >= STATUS_TTL_MS) return false;
    if (!status.threadId) return true;
    const thread = snapshot.threads.find(item => item.id === status.threadId);
    if (!thread || snapshot.resolutions[thread.id]) return false;
    const lastTake = snapshot.takes[thread.id]?.at(-1);
    return !lastTake || Date.parse(lastTake.createdAt) < started;
  }) : [];
  for (const status of liveStatuses) {
    header.push(status.label);
    nextTransition = Math.min(nextTransition, Date.parse(status.startedAt) + STATUS_TTL_MS);
  }
  let waiting = 0;
  for (const thread of snapshot.threads) {
    const id = thread.id;
    if (snapshot.resolutions[id]) continue;
    const status = liveStatuses.find(item => item.threadId === id);
    const activity = activities[id];
    if (activity && activity.expiresAt > now && activity.lastTakeId === lastTakeId(snapshot, id)) {
      threads[id] = { kind: 'activity', label: `Agent ${activity.status}…` };
      if (!status) header.push(`Agent ${activity.status}…`);
      nextTransition = Math.min(nextTransition, activity.expiresAt);
      continue;
    }
    // A take ends the waiting period. A reviewer reply starts a new one.
    const comments = [...(thread.kind === 'user' ? [thread] : []), ...(snapshot.replies[id] ?? []), ...(snapshot.takes[id] ?? [])]
      .map((item, index) => ({ item, index, time: Date.parse(item.createdAt) }))
      .filter(entry => Number.isFinite(entry.time))
      .sort((a, b) => a.time - b.time || a.index - b.index);
    const last = comments.at(-1)?.item;
    if (!last || ('threadId' in last && (snapshot.takes[id] ?? []).some(take => take.id === last.id))) continue;
    const since = Date.parse(last.createdAt);
    if (status) threads[id] = { kind: 'pending', label: status.label };
    else if (now - since > REPLY_WAIT_MS) threads[id] = { kind: 'stale', label: 'No reply yet' };
    else {
      threads[id] = { kind: 'pending', label: 'Waiting for agent…' };
      if (thread.kind === 'user') waiting++;
      nextTransition = Math.min(nextTransition, since + REPLY_WAIT_MS + 1);
    }
  }
  if (waiting) header.push(waiting === 1 ? 'Waiting for agent…' : `Waiting for agent · ${waiting} comments`);
  return { threads, header, nextTransition };
}

/** Mount once per session. Pass onActivity/onAgentStatus to model hooks via stable callbacks. */
export function useReviewActivity({ snapshot, complete, local }: ReviewActivityOptions): {
  onActivity(activity: ReviewActivity, state: ReviewSnapshot): void;
  onAgentStatus(statuses: AgentStatus[]): void;
  refreshAgentStatuses(): void;
  header: ReactNode;
  threadStatus(threadId: string): ReactNode;
} {
  const [statuses, setStatuses] = useState<AgentStatus[]>([]);
  const [activities, setActivities] = useState<Record<string, ActivityEntry>>({});
  const [now, setNow] = useState(() => Date.now());
  const request = useRef(0);
  const current = useRef({ snapshot, complete, local });
  current.current = { snapshot, complete, local };

  const onAgentStatus = useCallback((incoming: AgentStatus[]) => {
    request.current++;
    if (!current.current.local || current.current.complete) return;
    setStatuses(Array.isArray(incoming) ? incoming.filter(status => status && typeof status.label === 'string') : []);
    setNow(Date.now());
  }, []);
  const refreshAgentStatuses = useCallback(() => {
    if (!current.current.local || current.current.complete) return;
    const id = ++request.current;
    void reviewJson<{ statuses: AgentStatus[] }>('/api/agent/status').then(data => {
      if (id === request.current && !current.current.complete) {
        setStatuses(Array.isArray(data.statuses) ? data.statuses : []);
        setNow(Date.now());
      }
    }).catch(() => { /* Transient status is optional; keep the last known display. */ });
  }, []);
  const onActivity = useCallback((activity: ReviewActivity, state: ReviewSnapshot) => {
    if (current.current.complete) return;
    const { threadId, status } = activity;
    if (status === 'idle') {
      setActivities(previous => {
        if (!previous[threadId]) return previous;
        const next = { ...previous };
        delete next[threadId];
        return next;
      });
      return;
    }
    if (state.resolutions[threadId] || !state.threads.some(thread => thread.id === threadId)) return;
    const expiresAt = Date.parse(activity.expiresAt ?? '');
    if (!Number.isFinite(expiresAt) || expiresAt <= Date.now()) return;
    setActivities(previous => ({ ...previous, [threadId]: { status, expiresAt, lastTakeId: lastTakeId(state, threadId) } }));
    setNow(Date.now());
  }, []);

  useEffect(() => {
    if (local && !complete) refreshAgentStatuses();
    return () => { request.current++; };
  }, [local, complete, refreshAgentStatuses]);
  useEffect(() => {
    if (complete) { setActivities({}); setStatuses([]); return; }
    setActivities(previous => {
      const next = Object.fromEntries(Object.entries(previous).filter(([id, entry]) =>
        entry.lastTakeId === lastTakeId(snapshot, id)));
      return Object.keys(next).length === Object.keys(previous).length ? previous : next;
    });
  }, [snapshot, complete]);
  const view = deriveReviewActivity(snapshot, statuses, activities, now, complete, local);
  useEffect(() => {
    if (!Number.isFinite(view.nextTransition)) return;
    const timer = window.setTimeout(() => setNow(Date.now()), Math.max(1, view.nextTransition - Date.now()));
    return () => window.clearTimeout(timer);
  }, [view.nextTransition]);
  const header = view.header.length ? <span className="review-agent-status" role="status" aria-live="polite" aria-label="Agent status">
    {view.header.map((label, index) => <span className="review-agent-status-chip" title={label} key={`${label}-${index}`}>
      <span className="review-agent-spinner" aria-hidden="true" />{label}</span>)}
  </span> : null;
  function threadStatus(threadId: string): ReactNode {
    const indicator = view.threads[threadId];
    if (!indicator) return null;
    return <div className={`review-thread-activity${indicator.kind === 'stale' ? ' stale' : ''}`}
      role="status" aria-label={indicator.label}>
      {indicator.kind === 'activity' ? <span className="review-activity-dots" aria-hidden="true"><span /><span /><span /></span>
        : indicator.kind === 'pending' ? <span className="review-agent-spinner" aria-hidden="true" /> : null}
      <span>{indicator.label}</span>
    </div>;
  }
  return { onActivity, onAgentStatus, refreshAgentStatuses, header, threadStatus };
}
