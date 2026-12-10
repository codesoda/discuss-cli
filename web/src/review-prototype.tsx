import { useEffect, useImperativeHandle, useRef, useState, type Ref } from 'react';
import type { ElementAnchor } from './review-anchors';
import { reviewJson } from './review-api';
import './review-prototype.css';

export interface PrototypeFile { id: string; path: string; html?: string; sourceVersion: number; staticAdded?: boolean }
export interface PrototypeThread { id: string; fileId: string; elementAnchor?: ElementAnchor | null; orphaned?: boolean }
export interface PrototypeSelection { fileId: string; anchor: ElementAnchor; snippet: string; breadcrumb: string; sourceVersion: number }
export type PrototypeSelectionState = 'ready' | 'stale' | 'detached';
export interface ReviewPrototypeHandle { jumpToThread(id: string): boolean }
export interface ReviewPrototypeProps {
  ref?: Ref<ReviewPrototypeHandle>;
  files: readonly PrototypeFile[];
  /** Advances when a stream reconciliation adopts a server snapshot. */
  syncGeneration: number;
  activeFileId: string;
  activeThreadId?: string;
  threads: readonly PrototypeThread[];
  inspect: boolean;
  onInspectChange(on: boolean): void;
  complete: boolean;
  onComment(selection: PrototypeSelection): void;
  onOpenThread(id: string): void;
  onSelectionState?(state: PrototypeSelectionState, sourceVersion?: number): void;
  onReconcile(): void;
}

const STATIC_SANDBOX = 'allow-scripts allow-same-origin';
const LIVE_SANDBOX = 'allow-scripts allow-same-origin allow-forms allow-modals allow-popups allow-popups-to-escape-sandbox allow-downloads';
interface FrameDescriptor { src: string; title: string; sandbox: string; live: boolean }
function describe(file: PrototypeFile): FrameDescriptor | null {
  if (!file.html) {
    // Runtime file.added contains no frame markup. Only the caller's known static entries may use this path.
    if (!file.staticAdded) return null;
    return { src: `/files/${encodeURIComponent(file.id)}`, title: `HTML prototype: ${file.path}`, sandbox: STATIC_SANDBOX, live: false };
  }
  const template = document.createElement('template');
  template.innerHTML = file.html;
  const wrapper = template.content.querySelector('.html-review');
  const frame = wrapper?.querySelector('iframe.prototype-frame');
  if (wrapper?.getAttribute('data-file-id') !== file.id || !frame) return null;
  const live = frame.hasAttribute('data-live-review');
  const sandbox = frame.getAttribute('sandbox');
  if (sandbox !== (live ? LIVE_SANDBOX : STATIC_SANDBOX)) return null;
  const rawSrc = frame.getAttribute('src');
  if (!rawSrc) return null;
  const url = new URL(rawSrc, location.href);
  if (!['http:', 'https:'].includes(url.protocol)) return null;
  if (!live && (url.origin !== location.origin || url.pathname !== `/files/${encodeURIComponent(file.id)}`)) return null;
  return { src: url.href, title: frame.getAttribute('title') || file.path, sandbox, live };
}
function validAnchor(anchor: unknown): anchor is ElementAnchor {
  if (!anchor || typeof anchor !== 'object') return false;
  const a = anchor as Partial<ElementAnchor>;
  return typeof a.selector === 'string' && !!a.selector && typeof a.tag === 'string' && typeof a.outerHtml === 'string';
}
function post(frame: HTMLIFrameElement | undefined, type: string, payload: Record<string, unknown> = {}) {
  if (!frame?.contentWindow) return;
  const origin = new URL(frame.src, location.href).origin;
  // A dedicated opaque origin needs '*' for delivery; receipt still checks source and exact origin.
  frame.contentWindow.postMessage({ type, ...payload }, origin === 'null' ? '*' : origin);
}

export function ReviewPrototype(props: ReviewPrototypeProps) {
  const { ref, files, syncGeneration, activeFileId, activeThreadId, threads, inspect, complete, onInspectChange } = props;
  const frames = useRef(new Map<string, HTMLIFrameElement>());
  const served = useRef(new Map<string, number>());
  const requested = useRef(new Map<string, { version: number; src: string; settled: boolean; syncGeneration: number; attempt: number }>());
  const reported = useRef(new Map<string, string>());
  const pending = useRef(new Map<string, string>());
  const current = useRef(props);
  current.current = props;
  const [routes, setRoutes] = useState<Record<string, string>>({});
  const [reloads, setReloads] = useState<Record<string, string>>({});
  const [selection, setSelection] = useState<PrototypeSelection | null>(null);
  const selectionRef = useRef<PrototypeSelection | null>(null);
  const [status, setStatus] = useState<PrototypeSelectionState>('ready');
  function updateStatus(next: PrototypeSelectionState) { setStatus(next); current.current.onSelectionState?.(next, selectionRef.current?.sourceVersion); }
  function anchors(fileId: string) {
    return current.current.threads.filter(t => t.fileId === fileId && t.elementAnchor)
      .map(t => ({ threadId: t.id, anchor: t.elementAnchor }));
  }
  useImperativeHandle(ref, () => ({ jumpToThread(id) {
    const thread = current.current.threads.find(t => t.id === id && t.elementAnchor);
    const frame = thread && frames.current.get(thread.fileId);
    if (!frame) return false;
    post(frame, 'discuss:focus-thread', { threadId: id });
    return true;
  } }), []);
  useEffect(() => {
    for (const file of files) {
      const frame = frames.current.get(file.id);
      if (!frame || frame.hasAttribute('data-live-review')) continue;
      const version = served.current.get(file.id);
      if (version !== undefined && version < file.sourceVersion) {
        if (selectionRef.current?.fileId === file.id) updateStatus('stale');
        if (activeFileId !== file.id) continue;
        const previous = requested.current.get(file.id);
        if (previous?.version === file.sourceVersion && (!previous.settled || previous.syncGeneration === syncGeneration)) continue;
        const attempt = previous?.version === file.sourceVersion ? previous.attempt + 1 : 0;
        const src = `/files/${encodeURIComponent(file.id)}?v=${file.sourceVersion}${attempt ? `&retry=${attempt}` : ''}`;
        requested.current.set(file.id, { version: file.sourceVersion, src, settled: false, syncGeneration, attempt });
        setReloads(old => ({ ...old, [file.id]: src }));
      }
    }
  }, [files, activeFileId, syncGeneration]);
  useEffect(() => {
    for (const [fileId, frame] of frames.current) {
      post(frame, 'discuss:set-inspect', { on: fileId === activeFileId && inspect && !complete });
    }
  }, [activeFileId, inspect, complete]);
  useEffect(() => {
    for (const [fileId, frame] of frames.current) post(frame, 'discuss:resolve-anchors', { anchors: anchors(fileId) });
  }, [threads, activeFileId]);
  useEffect(() => {
    if (!complete) post(frames.current.get(activeFileId), 'discuss:focus-thread', { threadId: activeThreadId });
  }, [activeFileId, activeThreadId, complete]);
  useEffect(() => {
    function receive(event: MessageEvent) {
      const entry = [...frames.current].find(([, frame]) => frame.contentWindow === event.source);
      if (!entry) return;
      const [fileId, frame] = entry;
      const file = current.current.files.find(f => f.id === fileId);
      if (!file || event.origin !== new URL(frame.src, location.href).origin) return;
      const message = event.data;
      if (!message || typeof message.type !== 'string' || !message.type.startsWith('discuss:')) return;
      const version = Number(message.sourceVersion);
      const hasVersion = message.sourceVersion != null && Number.isSafeInteger(version) && version >= 0;
      if (hasVersion && version < file.sourceVersion) return;
      const active = current.current.activeFileId === fileId;
      const route = typeof message.route === 'string' && message.route.startsWith('/') ? message.route : null;
      if (message.type === 'discuss:ready') {
        if (hasVersion) served.current.set(fileId, version);
        if (route) setRoutes(old => ({ ...old, [fileId]: route }));
        post(frame, 'discuss:set-inspect', { on: active && current.current.inspect && !current.current.complete });
        post(frame, 'discuss:resolve-anchors', { anchors: anchors(fileId) });
        if (selectionRef.current?.fileId === fileId && active) post(frame, 'discuss:check-anchor', { anchor: selectionRef.current.anchor });
      } else if (message.type === 'discuss:route-changed' && route) {
        setRoutes(old => ({ ...old, [fileId]: route }));
        post(frame, 'discuss:resolve-anchors', { anchors: anchors(fileId) });
      } else if (message.type === 'discuss:element-selected' && active && !current.current.complete && validAnchor(message.anchor)) {
        const selected: PrototypeSelection = {
          fileId, anchor: message.anchor, sourceVersion: hasVersion ? version : file.sourceVersion,
          breadcrumb: typeof message.breadcrumb === 'string' ? message.breadcrumb : message.anchor.selector,
          snippet: typeof message.snippet === 'string' ? message.snippet : message.anchor.textDigest || '',
        };
        selectionRef.current = selected;
        setSelection(selected);
        updateStatus(selected.sourceVersion < file.sourceVersion ? 'stale' : 'ready');
        current.current.onComment(selected);
      } else if (message.type === 'discuss:anchor-checked' && active && selectionRef.current?.fileId === fileId && hasVersion && version >= file.sourceVersion) {
        selectionRef.current = { ...selectionRef.current, sourceVersion: version };
        setSelection(selectionRef.current);
        updateStatus(message.found === true ? 'ready' : 'detached');
      } else if (message.type === 'discuss:marker-clicked' && active && !current.current.complete && typeof message.threadId === 'string') {
        if (current.current.threads.some(t => t.id === message.threadId && t.fileId === fileId)) current.current.onOpenThread(message.threadId);
      } else if (message.type === 'discuss:anchors-resolved') {
        if (!Array.isArray(message.detached) || !message.detached.every((id: unknown) => typeof id === 'string')) return;
        if (frame.hasAttribute('data-live-review') && !route) return;
        const known = current.current.threads.filter(t => t.fileId === fileId && t.elementAnchor && (!route || t.elementAnchor.route === route));
        if (message.detached.some((id: string) => !known.some(t => t.id === id))) return;
        const detached = [...message.detached].sort() as string[];
        const key = `${hasVersion ? version : ''}\n${route || ''}\n${detached.join('\n')}`;
        if (reported.current.get(fileId) === key || pending.current.get(fileId) === key) return;
        pending.current.set(fileId, key);
        void reviewJson('/api/anchors/resolve', 'POST', { fileId, detachedThreadIds: detached, ...(hasVersion ? { sourceVersion: version } : {}), ...(route ? { route } : {}) }).then(() => {
          if (current.current.files.find(f => f.id === fileId)?.sourceVersion === file.sourceVersion) reported.current.set(fileId, key);
        }).catch(error => {
          console.error('Failed to report detached element anchors:', error);
          if (error?.status === 409 && error?.code === 'stale_source_version') current.current.onReconcile();
          else post(frame, 'discuss:resolve-anchors', { anchors: anchors(fileId) });
        }).finally(() => { if (pending.current.get(fileId) === key) pending.current.delete(fileId); });
      } else if (message.type === 'discuss:external-navigation' && active && frame.hasAttribute('data-live-review')) {
        const url = typeof message.url === 'string' ? message.url : '';
        if (!/^https?:\/\//i.test(url)) return;
        if (window.confirm(`This live review wants to open an external site:\n\n${url}\n\nOpen it in a new tab?`)) window.open(url, '_blank', 'noopener,noreferrer');
      }
    }
    window.addEventListener('message', receive);
    return () => window.removeEventListener('message', receive);
  }, []);
  return <div className="review-prototype" aria-label="Prototype review">
    <div className="review-prototype-actions">
      <button type="button" aria-pressed={inspect && !complete} disabled={complete} onClick={() => onInspectChange(true)}>Inspect</button>
      <button type="button" aria-pressed={!inspect && !complete} disabled={complete} onClick={() => onInspectChange(false)}>Interact</button>
      {selection && status !== 'ready' && <span role="status">{status === 'stale' ? 'Prototype updated — checking selection…' : 'Element is gone — select it again'}</span>}
    </div>
    {files.map(file => {
      const descriptor = describe(file);
      if (!descriptor) return null;
      const src = !descriptor.live && reloads[file.id] !== undefined ? reloads[file.id] : descriptor.src;
      return <section key={file.id} className="review-prototype-pane" hidden={file.id !== activeFileId} aria-label={file.path}>
        {descriptor.live && <div className="review-prototype-route">Live route <code>{routes[file.id] || descriptor.src}</code></div>}
        <iframe ref={node => { if (node) { frames.current.set(file.id, node); if (!served.current.has(file.id)) served.current.set(file.id, file.sourceVersion); } else frames.current.delete(file.id); }} className="prototype-frame" src={src} onLoad={event => {
          const request = requested.current.get(file.id);
          if (request && event.currentTarget.src === new URL(request.src, location.href).href) request.settled = true;
        }} title={descriptor.title} sandbox={descriptor.sandbox} {...(descriptor.live ? { 'data-live-review': '' } : {})} />
      </section>;
    })}
  </div>;
}
