// Only review events carry reviewRevision. Other events dispatch immediately.
export const REVIEW_EVENT_KINDS = new Set([
  'thread.created', 'thread.deleted', 'thread.resolved', 'thread.unresolved',
  'reply.added', 'take.added', 'draft.updated', 'draft.cleared',
]);

type Payload = Record<string, unknown>;

export interface SessionSyncOptions<T extends { reviewRevision: number }> {
  initialRevision: number;
  /** Return an already validated, normalized snapshot; this transport does not normalize state. */
  fetchSnapshot(): Promise<T>;
  /** Preserve dirty drafts, pending echoes, and unsent editor text here before replacing store state. */
  adoptSnapshot(snapshot: T): void;
  applyEvent(kind: string, payload: Payload): void;
  onSessionEnded(): void;
  onConnected?(): void;
}

const RETRY_DELAY = 1000;
const MAX_RECONNECT_DELAY = 30000;

export function createSessionSync<T extends { reviewRevision: number }>(options: SessionSyncOptions<T>) {
  let running = false;
  let epoch = 0;
  let socket: WebSocket | null = null;
  let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  let retryTimer: ReturnType<typeof setTimeout> | null = null;
  let reconnectDelay = RETRY_DELAY;
  let revision = options.initialRevision;
  let watermark = revision;
  let syncGeneration = 0;
  let mutationGeneration = 0;
  let mutations = 0;
  let wanted = false;
  let inFlight = false;
  let buffered: Array<[string, Payload]> = [];

  function applyReview(kind: string, payload: Payload) {
    const next = Number(payload.reviewRevision);
    if (!Number.isSafeInteger(next) || next < 0) {
      options.applyEvent(kind, payload);
    } else if (next > revision) {
      options.applyEvent(kind, payload);
      if (running) revision = next;
    }
  }

  function flush() {
    const events = buffered;
    buffered = [];
    for (const [kind, payload] of events) {
      if (!running) break;
      applyReview(kind, payload);
    }
  }

  function scheduleRetry() {
    if (!running || retryTimer !== null || mutations) return;
    retryTimer = setTimeout(() => {
      retryTimer = null;
      reconcile();
    }, RETRY_DELAY);
  }

  function reconcile() {
    if (!running || !wanted || inFlight || mutations || retryTimer !== null) return;
    wanted = false;
    inFlight = true;
    const currentEpoch = epoch;
    const syncAtStart = syncGeneration;
    const mutationAtStart = mutationGeneration;
    // Resolve through a promise so a synchronous throw follows the same retry path.
    Promise.resolve().then(() => {
      if (running && currentEpoch === epoch) return options.fetchSnapshot();
    }).then(snapshot => {
      if (!snapshot || !running || currentEpoch !== epoch) return;
      if (syncAtStart !== syncGeneration || mutationAtStart !== mutationGeneration || mutations
          || !Number.isSafeInteger(snapshot.reviewRevision) || snapshot.reviewRevision < revision) {
        wanted = true;
      } else {
        options.adoptSnapshot(snapshot);
        if (!running || currentEpoch !== epoch) return;
        revision = snapshot.reviewRevision;
        if (watermark > revision) wanted = true;
      }
    }).catch(() => {
      if (running && currentEpoch === epoch) wanted = true;
    }).finally(() => {
      if (!running || currentEpoch !== epoch) return;
      inFlight = false;
      flush();
      // An unchanged or stale server read must not spin when the watermark is ahead.
      if (wanted && !mutations) scheduleRetry();
    });
  }

  function requestReconcile() {
    if (!running) return;
    syncGeneration++;
    wanted = true;
    reconcile();
  }

  function connect() {
    if (!running || socket || reconnectTimer !== null) return;
    const scheme = globalThis.location.protocol === 'https:' ? 'wss:' : 'ws:';
    const ws = new WebSocket(`${scheme}//${globalThis.location.host}/api/ws`);
    socket = ws;
    ws.onopen = () => {
      if (!running || socket !== ws) return;
      reconnectDelay = RETRY_DELAY;
      options.onConnected?.();
    };
    ws.onmessage = message => {
      if (!running || socket !== ws) return;
      let event: { kind?: unknown; payload?: unknown };
      try { event = JSON.parse(message.data); } catch { return; }
      if (!event || typeof event.kind !== 'string') return;
      const payload: Payload = event.payload && typeof event.payload === 'object' && !Array.isArray(event.payload)
        ? event.payload as Payload : {};
      if (event.kind === 'stream.sync') {
        const next = Number(payload.reviewRevision);
        if (Number.isSafeInteger(next) && next >= 0) watermark = Math.max(watermark, next);
        requestReconcile();
      } else if (REVIEW_EVENT_KINDS.has(event.kind)) {
        if (inFlight) buffered.push([event.kind, payload]);
        else applyReview(event.kind, payload);
      } else {
        options.applyEvent(event.kind, payload);
      }
    };
    ws.onclose = event => {
      if (!running || socket !== ws) return;
      socket = null;
      if (event.code === 4410) {
        stop();
        options.onSessionEnded();
        return;
      }
      if (reconnectTimer !== null) return;
      reconnectTimer = setTimeout(() => {
        reconnectTimer = null;
        connect();
      }, reconnectDelay);
      reconnectDelay = Math.min(reconnectDelay * 2, MAX_RECONNECT_DELAY);
    };
  }

  function start() {
    if (running) return;
    if (typeof WebSocket === 'undefined') {
      console.warn('WebSocket is not supported; live updates are disabled.');
      return;
    }
    running = true;
    connect();
  }

  function stop() {
    if (!running) return;
    running = false;
    epoch++;
    if (reconnectTimer !== null) clearTimeout(reconnectTimer);
    if (retryTimer !== null) clearTimeout(retryTimer);
    reconnectTimer = retryTimer = null;
    const old = socket;
    socket = null;
    if (old) {
      old.onopen = old.onmessage = old.onclose = null;
      old.close();
    }
    inFlight = false;
    buffered = [];
    wanted = false;
  }

  function beginMutation() {
    mutations++;
    mutationGeneration++;
    let released = false;
    return () => {
      if (released) return;
      released = true;
      mutations--;
      if (running && mutations === 0) reconcile();
    };
  }

  return { start, stop, beginMutation, requestReconcile };
}
