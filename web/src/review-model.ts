import { reviewJson, threadApiPath } from './review-api.ts';
import { imageBreadcrumb, sameImageAnchor, type ElementAnchor, type ImageAnchor } from './review-anchors.ts';
import { createDraftQueue, draftKey, type DraftTarget } from './review-drafts.ts';
import { createSessionSync } from './session-sync.ts';
import type { PrPublicationResult, PrSession } from './review-pr-state.ts';
import type { DemoScenarioLink } from './review-demo';
import type { AgentStatus } from './review-activity';

export interface ReviewFile { id: string; path: string; kind: 'markdown' | 'diff' | 'image' | 'html' }
export interface ReviewThread {
  id: string; fileId: string; anchorStart: number; anchorEnd: number; snippet: string;
  breadcrumb: string; text: string; createdAt: string; kind: 'prepopulated' | 'user' | 'agent';
  orphaned?: boolean; lineRange?: { start: number; end: number }; imageAnchor?: ImageAnchor;
  elementAnchor?: ElementAnchor; audioId?: string; audioPath?: string;
}
export interface ReviewReply { id: string; threadId: string; text: string; createdAt: string }
export type ReviewTake = ReviewReply;
export interface ReviewResolution { decision: string | null; resolvedAt: string; resolvedBy?: 'user' | 'agent' | null }
export interface ReviewDraft { text: string; updatedAt: string }
export interface VerdictConfig { prompt?: string | null; options: Array<{ id: string; label: string; style: 'positive' | 'neutral' | 'negative'; feedbackRequired: boolean }> }
export interface ReviewSnapshot {
  threads: ReviewThread[];
  replies: Record<string, ReviewReply[]>;
  takes: Record<string, ReviewTake[]>;
  resolutions: Record<string, ReviewResolution>;
  drafts: { newThread: Record<string, ReviewDraft>; followup: Record<string, ReviewDraft> };
  files: ReviewFile[];
  sourceVersion: number;
  reviewRevision: number;
  fileSourceVersions?: Record<string, number>;
  verdictConfig?: VerdictConfig | null;
  prSession?: PrSession | null;
  demoScenarios?: DemoScenarioLink[] | null;
  sharedSession?: boolean;
  liveSession?: boolean;
  voiceNotesEnabled?: boolean;
  reviewComplete?: boolean;
  [key: string]: unknown;
}
export type CreateThreadRequest = {
  fileId: string; snippet: string; text: string; sourceVersion: number; breadcrumb?: string; audioId?: string;
} & (
  | { anchorStart: number; anchorEnd: number; lineRange?: { start: number; end: number }; imageAnchor?: never; elementAnchor?: never }
  | { imageAnchor: ImageAnchor; anchorStart?: never; anchorEnd?: never; lineRange?: never; elementAnchor?: never }
  | { elementAnchor: ElementAnchor; anchorStart: 0; anchorEnd: 0; lineRange?: never; imageAnchor?: never }
);
interface ThreadCreated {
  id: string;
  createdAt: string;
  anchorStart?: number;
  imageAnchor?: ImageAnchor;
  elementAnchor?: ElementAnchor;
}
export interface VerdictSelection { optionId: string; feedback?: string }
export type SourceUpdated = {
  fileId: string; renderedHtml: string; sourceVersion: number;
  threadAnchors: Array<{ threadId: string; anchorStart: number; anchorEnd: number; orphaned: boolean }>;
  orphanedThreadIds: string[];
} & ({ kind: 'html'; markdown?: never } | { kind?: never; markdown: string });
export interface ReviewActivity { threadId: string; status: 'thinking' | 'replying' | 'idle'; expiresAt: string | null }
export interface ReviewModelHooks {
  onSourceUpdated?(source: SourceUpdated): void;
  onConnected?(): void;
  onSnapshotAdopted?(): void;
  onProposalsChanged?(): void;
  onSourceSaveFailed?(reason: string, message: string): void;
  onActivity?(activity: ReviewActivity, current: ReviewSnapshot): void;
  onAgentStatus?(statuses: AgentStatus[]): void;
  onNewActivity?(kind: 'thread.created' | 'reply.added' | 'take.added', payload: ReviewThread | ReviewReply | ReviewTake): void;
  onSessionEnded?(): void;
}

type EventPayload = Record<string, unknown>;

function isSourceUpdate(value: EventPayload): value is EventPayload & SourceUpdated {
  return typeof value.fileId === 'string' && (value.kind === 'html' || typeof value.markdown === 'string')
    && typeof value.renderedHtml === 'string' && typeof value.sourceVersion === 'number'
    && Array.isArray(value.threadAnchors) && Array.isArray(value.orphanedThreadIds);
}

function isSuccessfulPublication(value: unknown): value is PrPublicationResult {
  if (!value || typeof value !== 'object') return false;
  return 'status' in value && value.status === 'succeeded' && 'requestId' in value && typeof value.requestId === 'string'
    && 'replies' in value && Array.isArray(value.replies)
    && 'completedOperations' in value && Array.isArray(value.completedOperations)
    && 'unknownOperations' in value && Array.isArray(value.unknownOperations);
}

function isActivity(value: EventPayload): value is EventPayload & ReviewActivity {
  return typeof value.threadId === 'string'
    && (value.status === 'thinking' || value.status === 'replying' || value.status === 'idle')
    && (value.expiresAt === null || typeof value.expiresAt === 'string');
}

function isThread(value: EventPayload): value is EventPayload & ReviewThread {
  return typeof value.id === 'string' && typeof value.fileId === 'string' && typeof value.createdAt === 'string'
    && typeof value.snippet === 'string' && typeof value.text === 'string' && typeof value.breadcrumb === 'string'
    && typeof value.anchorStart === 'number' && typeof value.anchorEnd === 'number'
    && (value.kind === 'prepopulated' || value.kind === 'user' || value.kind === 'agent');
}

function isReply(value: EventPayload): value is EventPayload & ReviewReply {
  return typeof value.id === 'string' && typeof value.threadId === 'string'
    && typeof value.text === 'string' && typeof value.createdAt === 'string';
}

function isAddedHtmlFile(value: unknown): value is ReviewFile {
  if (!value || typeof value !== 'object') return false;
  return 'id' in value && typeof value.id === 'string' && 'path' in value && typeof value.path === 'string'
    && 'kind' in value && value.kind === 'html';
}

function matchesPending(request: CreateThreadRequest, thread: ReviewThread): boolean {
  if (request.fileId !== thread.fileId || request.text !== thread.text) return false;
  if (request.imageAnchor) return !!thread.imageAnchor && sameImageAnchor(request.imageAnchor, thread.imageAnchor);
  if (request.elementAnchor) return request.elementAnchor.selector === thread.elementAnchor?.selector
    && request.elementAnchor.route === thread.elementAnchor.route;
  return !thread.imageAnchor && !thread.elementAnchor
    && request.anchorStart === thread.anchorStart && request.anchorEnd === thread.anchorEnd
    && request.lineRange?.start === thread.lineRange?.start && request.lineRange?.end === thread.lineRange?.end;
}

function confirmedThread(preview: ReviewThread, response: ThreadCreated): ReviewThread {
  const imageAnchor = response.imageAnchor ?? preview.imageAnchor;
  const anchorStart = response.anchorStart ?? preview.anchorStart;
  return { ...preview, id: response.id, createdAt: response.createdAt, anchorStart,
    anchorEnd: imageAnchor ? anchorStart : preview.anchorEnd, imageAnchor,
    elementAnchor: response.elementAnchor ?? preview.elementAnchor,
    breadcrumb: imageAnchor ? imageBreadcrumb(anchorStart, imageAnchor) : preview.breadcrumb };
}

function draftLocation(target: DraftTarget): [keyof ReviewSnapshot['drafts'], string] {
  return target.scope === 'followup'
    ? ['followup', target.threadId]
    : ['newThread', `${target.fileId}|${target.anchorStart}-${target.anchorEnd}`];
}

/** The server snapshot is authoritative; optimistic operations are narrow overlays. */
export function createReviewModel(initial: ReviewSnapshot, hooks: ReviewModelHooks = {}) {
  let server = initial;
  let snapshot = initial;
  let ended = initial.reviewComplete === true;
  let nextId = 0;
  const observedSourceVersions = new Map(initial.files.map(file => [file.id,
    initial.fileSourceVersions?.[file.id] ?? (file.kind === 'html' ? 0 : initial.sourceVersion)]));
  const listeners = new Set<() => void>();
  const overlays = new Map<number, (state: ReviewSnapshot) => ReviewSnapshot>();
  const pendingResolutions = new Map<string, symbol>();
  // IDs are not reused within a session. Deletion is authoritative by ID,
  // even when an optimistic write matched an indistinguishable foreign echo.
  const deletedThreads = new Set<string>();
  const pendingCreates = new Map<CreateThreadRequest, string | null>();
  const pendingReplies = new Map<{ threadId: string; text: string }, string | null>();
  const dirty = new Map<string, { target: DraftTarget; text: string }>();

  function publish() {
    let state = server;
    for (const overlay of overlays.values()) state = overlay(state);
    for (const { target, text } of dirty.values()) state = withDraft(state, target, text);
    snapshot = state;
    listeners.forEach(listener => listener());
  }
  function update(changes: Partial<ReviewSnapshot>) { server = { ...server, ...changes }; publish(); }
  function withDraft(state: ReviewSnapshot, target: DraftTarget, text: string): ReviewSnapshot {
    const [scope, key] = draftLocation(target);
    const entries = { ...state.drafts[scope] };
    if (text.trim()) entries[key] = { text, updatedAt: new Date().toISOString() };
    else delete entries[key];
    return { ...state, drafts: { ...state.drafts, [scope]: entries } };
  }
  function mergeDrafts(incoming: ReviewSnapshot) {
    // In-flight or failed drafts remain overlays, even while other remote
    // changes are applied from a fresh snapshot.
    // Seed-only capabilities are not part of GET /api/state.
    const previousTakes = server.takes;
    server = { ...incoming, sharedSession: server.sharedSession, liveSession: server.liveSession, voiceNotesEnabled: server.voiceNotesEnabled,
      reviewComplete: ended };
    publish();
    hooks.onSnapshotAdopted?.();
    for (const id of Object.keys(incoming.resolutions)) clearThreadActivity(id);
    // A take received only in the snapshot (for example, during a reconnect)
    // must notify the reviewer just like an incremental socket event.
    for (const [id, takes] of Object.entries(incoming.takes)) {
      for (const take of takes) if (!previousTakes[id]?.some(previous => previous.id === take.id)) hooks.onNewActivity?.('take.added', take);
    }
  }
  function resolutionsWith(state: ReviewSnapshot, id: string, value: ReviewResolution | null) {
    const resolutions = { ...state.resolutions };
    if (value) resolutions[id] = value;
    else delete resolutions[id];
    return resolutions;
  }
  function addUnique<T extends { id: string }>(map: Record<string, T[]>, key: string, item: T) {
    const list = map[key] || [];
    return { ...map, [key]: list.some(value => value.id === item.id) ? list : [...list, item] };
  }
  function clearThreadActivity(threadId: string) {
    hooks.onActivity?.({ threadId, status: 'idle', expiresAt: null }, snapshot);
  }
  function removeThread(id: string) {
    clearThreadActivity(id);
    deletedThreads.add(id);
    pendingResolutions.delete(id);
    const followup = { ...server.drafts.followup };
    delete followup[id];
    update({ threads: server.threads.filter(thread => thread.id !== id),
      replies: Object.fromEntries(Object.entries(server.replies).filter(([key]) => key !== id)),
      takes: Object.fromEntries(Object.entries(server.takes).filter(([key]) => key !== id)),
      resolutions: resolutionsWith(server, id, null), drafts: { ...server.drafts, followup } });
  }
  function end() {
    if (ended) return;
    ended = true;
    sync.stop();
    drafts.stop();
    update({ reviewComplete: true });
    hooks.onSessionEnded?.();
  }
  function applySourceUpdated(source: SourceUpdated) {
    if (ended || source.sourceVersion <= (observedSourceVersions.get(source.fileId) ?? -1)
        || source.sourceVersion < (server.fileSourceVersions?.[source.fileId] ?? 0)) return;
    // A source event has no review revision, but a snapshot started before
    // the new source landed must not restore the old anchor positions.
    const release = sync.beginMutation();
    try {
      observedSourceVersions.set(source.fileId, source.sourceVersion);
      const anchors = new Map(source.threadAnchors.map(anchor => [anchor.threadId, anchor]));
      update({ sourceVersion: Math.max(server.sourceVersion, source.sourceVersion),
        fileSourceVersions: { ...server.fileSourceVersions, [source.fileId]: source.sourceVersion },
        threads: server.threads.map(thread => {
          const anchor = anchors.get(thread.id);
          return anchor ? { ...thread, anchorStart: anchor.anchorStart, anchorEnd: anchor.anchorEnd,
            orphaned: anchor.orphaned } : thread;
        }) });
      hooks.onSourceUpdated?.(source);
    } finally { release(); }
  }
  function event(kind: string, payload: EventPayload) {
    const id = payload.threadId;
    if (kind === 'session.done') { end(); return; }
    if (kind === 'source.updated') {
      if (isSourceUpdate(payload)) applySourceUpdated(payload);
      return;
    }
    if (kind === 'source.save_failed') {
      if (typeof payload.reason === 'string' && typeof payload.message === 'string') hooks.onSourceSaveFailed?.(payload.reason, payload.message);
      return;
    }
    if (kind.startsWith('pr.') && server.prSession) {
      if (kind === 'pr.publication.succeeded' && isSuccessfulPublication(payload.result)) {
        // The listener shuts down after publication. Don't depend on one last HTTP read.
        server = { ...server, prSession: { ...server.prSession, phase: 'published', publicationResult: payload.result } };
        end();
      } else sync.requestReconcile();
      return;
    }
    if (kind.startsWith('proposal.')) {
      hooks.onProposalsChanged?.();
      return;
    }
    if (kind === 'file.added') {
      const file = payload.file;
      if (isAddedHtmlFile(file) && !server.files.some(existing => existing.id === file.id)) {
        const release = sync.beginMutation();
        try { update({ files: [...server.files, file] }); }
        finally { release(); }
      }
      return;
    }
    if (kind === 'anchors.resolved') {
      const { fileId, route, detachedThreadIds } = payload;
      if (typeof fileId !== 'string' || (route != null && typeof route !== 'string') || !Array.isArray(detachedThreadIds)) return;
      const detached = new Set(detachedThreadIds);
      const release = sync.beginMutation();
      try {
        update({ threads: server.threads.map(thread => thread.fileId === fileId && thread.elementAnchor
          && (route == null || thread.elementAnchor.route === route) ? { ...thread, orphaned: detached.has(thread.id) } : thread) });
      } finally { release(); }
      return;
    }
    if (kind === 'thread.activity') {
      if (isActivity(payload)) hooks.onActivity?.(payload, snapshot);
      return;
    }
    if (kind === 'agent.status') {
      if (Array.isArray(payload.statuses)) hooks.onAgentStatus?.(payload.statuses);
      return;
    }
    if (typeof payload.reviewRevision === 'number') server = { ...server, reviewRevision: payload.reviewRevision };
    if (kind === 'thread.created' && isThread(payload)) {
      const thread = payload;
      if (!deletedThreads.has(thread.id) && !server.threads.some(item => item.id === thread.id)) {
        const pending = thread.kind === 'user' && [...pendingCreates].find(([request, echo]) =>
          !echo && matchesPending(request, thread));
        if (pending) pendingCreates.set(pending[0], thread.id);
        update({ threads: [...server.threads, thread] });
        if (!pending) hooks.onNewActivity?.(kind, thread);
      } else publish();
    } else if (kind === 'thread.deleted' && typeof id === 'string') {
      removeThread(id);
    } else if (kind === 'thread.resolved' && typeof id === 'string' && payload.resolution) {
      pendingResolutions.delete(id);
      update({ resolutions: resolutionsWith(server, id, payload.resolution as ReviewResolution) });
      clearThreadActivity(id);
    } else if (kind === 'thread.unresolved' && typeof id === 'string') {
      pendingResolutions.delete(id);
      update({ resolutions: resolutionsWith(server, id, null) });
    } else if ((kind === 'reply.added' || kind === 'take.added') && isReply(payload)) {
      const field = kind === 'reply.added' ? 'replies' : 'takes';
      const item = payload;
      const id = item.threadId;
      if (!(server[field][id] || []).some(existing => existing.id === item.id)) {
        const pending = kind === 'reply.added' && [...pendingReplies].find(([request, echo]) =>
          !echo && request.threadId === id && request.text === item.text);
        if (pending) pendingReplies.set(pending[0], item.id);
        update({ [field]: addUnique(server[field], id, item) });
        if (!pending) hooks.onNewActivity?.(kind, item);
      } else publish();
    } else if (kind === 'draft.updated' || kind === 'draft.cleared') {
      const target: DraftTarget | null = payload.scope === 'followup' && typeof id === 'string'
        ? { scope: 'followup', threadId: id }
        : payload.scope === 'newThread' && typeof payload.fileId === 'string'
          && typeof payload.anchorStart === 'number' && typeof payload.anchorEnd === 'number'
          ? { scope: 'newThread', fileId: payload.fileId, anchorStart: payload.anchorStart, anchorEnd: payload.anchorEnd }
          : null;
      if (!target) return;
      const key = draftKey(target);
      const text = kind === 'draft.cleared' ? '' : String(payload.text ?? '');
      if (drafts.ignoreEvent(target, text || null) || dirty.has(key)) return;
      const [scope, location] = draftLocation(target);
      const entries = { ...server.drafts[scope] };
      if (text) entries[location] = { text, updatedAt: String(payload.updatedAt) };
      else delete entries[location];
      update({ drafts: { ...server.drafts, [scope]: entries } });
    } else publish();
  }
  const sync = createSessionSync<ReviewSnapshot>({
    initialRevision: initial.reviewRevision,
    fetchSnapshot: () => reviewJson<ReviewSnapshot>('/api/state'),
    adoptSnapshot: mergeDrafts,
    applyEvent: event,
    onSessionEnded: end,
    onConnected: hooks.onConnected,
  });
  const drafts = createDraftQueue(sync.requestReconcile);
  async function mutate<T>(overlay: (state: ReviewSnapshot) => ReviewSnapshot,
    request: () => Promise<T>, commit: (result: T) => void): Promise<T> {
    const release = sync.beginMutation();
    const id = ++nextId;
    overlays.set(id, overlay); publish();
    try {
      const result = await request();
      commit(result);
      return result;
    } catch (error) {
      sync.requestReconcile();
      throw error;
    } finally {
      overlays.delete(id); publish(); release();
    }
  }
  function createThread(request: CreateThreadRequest): Promise<ReviewThread> {
    const provisional = `pending-${++nextId}`;
    const pin = request.imageAnchor ? 1 + Math.max(0, ...snapshot.threads.filter(thread =>
      thread.fileId === request.fileId && thread.imageAnchor).map(thread => thread.anchorStart)) : 0;
    const preview: ReviewThread = { id: provisional, fileId: request.fileId, anchorStart: request.anchorStart ?? pin,
      anchorEnd: request.anchorEnd ?? pin, snippet: request.snippet,
      breadcrumb: request.imageAnchor ? imageBreadcrumb(pin, request.imageAnchor) : request.breadcrumb ?? '',
      text: request.text, createdAt: new Date().toISOString(), kind: 'user', lineRange: request.lineRange,
      imageAnchor: request.imageAnchor, elementAnchor: request.elementAnchor, audioId: request.audioId };
    pendingCreates.set(request, null);
    return mutate(state => pendingCreates.get(request) ? state : { ...state, threads: [...state.threads, preview] },
      () => reviewJson<ThreadCreated>('/api/threads', 'POST', request),
      response => {
        pendingCreates.set(request, response.id);
        if (!deletedThreads.has(response.id) && !server.threads.some(thread => thread.id === response.id))
          update({ threads: [...server.threads, confirmedThread(preview, response)] });
      }).then(response => server.threads.find(thread => thread.id === response.id)
        ?? confirmedThread(preview, response))
      .finally(() => pendingCreates.delete(request));
  }
  function reply(threadId: string, text: string): Promise<ReviewReply> {
    const preview: ReviewReply = { id: `pending-${++nextId}`, threadId, text, createdAt: new Date().toISOString() };
    const pending = { threadId, text };
    pendingReplies.set(pending, null);
    return mutate(state => pendingReplies.get(pending) ? state : { ...state, replies: addUnique(state.replies, threadId, preview) },
      () => reviewJson<ReviewReply>(threadApiPath(threadId, '/replies'), 'POST', { text }),
      result => {
        pendingReplies.set(pending, result.id);
        if (server.threads.some(thread => thread.id === threadId)) {
          update({ replies: addUnique(server.replies, threadId, result) });
        }
      })
      .finally(() => pendingReplies.delete(pending));
  }
  function changeResolution<T extends ReviewResolution | null>(threadId: string, preview: ReviewResolution | null,
    request: () => Promise<T>): Promise<T> {
    const token = Symbol();
    pendingResolutions.set(threadId, token);
    const current = () => pendingResolutions.get(threadId) === token;
    return mutate(state => current() ? { ...state, resolutions: resolutionsWith(state, threadId, preview) } : state,
      request, result => {
        if (current()) {
          update({ resolutions: resolutionsWith(server, threadId, result) });
          if (result) clearThreadActivity(threadId);
          return;
        }
        // A response without a revision cannot overwrite authoritative socket
        // updates. Re-read if this response is not the event we already saw.
        const authoritative = server.resolutions[threadId];
        if (authoritative?.resolvedAt !== result?.resolvedAt || authoritative?.decision !== result?.decision
            || authoritative?.resolvedBy !== result?.resolvedBy) sync.requestReconcile();
      }).finally(() => { if (current()) pendingResolutions.delete(threadId); });
  }
  function setResolved(threadId: string, decision: string | null = null): Promise<ReviewResolution> {
    const preview: ReviewResolution = { decision, resolvedAt: new Date().toISOString(), resolvedBy: 'user' };
    return changeResolution(threadId, preview,
      () => reviewJson<ReviewResolution>(threadApiPath(threadId, '/resolve'), 'POST', { decision, resolvedBy: 'user' }));
  }
  function reopen(threadId: string): Promise<void> {
    return changeResolution(threadId, null,
      () => reviewJson(threadApiPath(threadId, '/unresolve'), 'POST').then(() => null)).then(() => {});
  }
  function deleteThread(threadId: string): Promise<void> {
    return mutate(state => ({ ...state, threads: state.threads.filter(thread => thread.id !== threadId) }),
      () => reviewJson(threadApiPath(threadId), 'DELETE'),
      () => removeThread(threadId)).then(() => {});
  }
  async function writeDraft(target: DraftTarget, text: string): Promise<void> {
    if (ended) return;
    const key = draftKey(target);
    const write = { target, text };
    dirty.set(key, write);
    publish();
    // On failure the newest local text stays dirty until an explicit retry.
    await drafts.write(target, text);
    if (ended || dirty.get(key) !== write) return;
    // The acknowledgement is enough: only a suppressed external event or
    // an already in-flight, now stale snapshot needs another GET /api/state.
    const release = sync.beginMutation();
    server = withDraft(server, target, text);
    dirty.delete(key);
    publish();
    release();
  }
  async function finish(verdict?: VerdictSelection): Promise<void> {
    await reviewJson('/api/done', 'POST', verdict ? { verdict } : undefined);
    end();
  }
  return {
    getSnapshot: () => snapshot,
    subscribe: (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    start: sync.start,
    requestReconcile: sync.requestReconcile,
    stop: () => { sync.stop(); drafts.stop(); },
    createThread, reply, setResolved, reopen, deleteThread, writeDraft, finish, applySourceUpdated,
  };
}
