import { forwardRef, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from 'react';
import { Button } from './siteplane/components/button';
import { Sheet, SheetPopup, SheetTitle } from './siteplane/components/sheet';
import { ReviewVersion } from './review-version';
import './review-layout.css';

export type ReviewFile = { id: string; path: string; kind?: string; openThreadCount?: number; viewed?: { viewedAt: string; headSha: string } };
export type ReviewPanel = 'files' | 'threads' | null;
export type ReviewLayoutHandle = { openPanel(panel: Exclude<ReviewPanel, null>): void; closePanel(): void };
export type ReviewLayoutProps = {
  files: ReviewFile[];
  activeFileId: string | null;
  onSelectFile(id: string): void;
  document: ReactNode;
  documentTools?: ReactNode;
  documentBanner?: ReactNode;
  threads: ReactNode;
  composer: ReactNode;
  composerAnchor?: () => Element | null;
  onFinish(): void;
  finishing: boolean;
  verdictRequired: boolean;
  finishText?: string;
  finishDisabled?: boolean;
  headerExtra?: ReactNode;
  demoStrip?: ReactNode;
  completionNotice?: ReactNode;
  showVersion?: boolean;
  complete: boolean;
  filesCollapsed: boolean;
  onFilesCollapsedChange(collapsed: boolean): void;
  threadPaneWidth?: number;
  onThreadPaneWidthChange(width: number): void;
  onOpenSettings(): void;
  toolbar?: ReactNode;
  agentStatus?: ReactNode;
  panel?: ReviewPanel;
  onPanelChange?(panel: ReviewPanel): void;
};

export const NARROW_REVIEW_QUERY = '(max-width: 1023px)';
const isAbsolute = (path: string) => /^(?:\/|[a-z]:[\\/]|\\\\)/i.test(path);
const basename = (path: string) => path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;
const clampThreads = (width: number) => Math.max(220, Math.min(600, width));

type TreeNode = { name: string; path: string; children: Map<string, TreeNode>; file?: ReviewFile; count: number };
function fileTree(files: ReviewFile[]) {
  const root: TreeNode = { name: '', path: '', children: new Map(), count: 0 };
  for (const file of files) {
    let node = root;
    const parts = isAbsolute(file.path) ? [file.path] : file.path.split('/').filter(Boolean);
    for (const part of parts.length ? parts : ['(unnamed)']) {
      const path = node.path ? `${node.path}/${part}` : part;
      if (!node.children.has(part)) node.children.set(part, { name: part, path, children: new Map(), count: 0 });
      node = node.children.get(part)!;
      node.count += file.openThreadCount ?? 0;
    }
    node.file = file;
  }
  return root;
}

function orderedChildren(node: TreeNode) {
  return [...node.children.values()].sort((a, b) => Number(!a.file) - Number(!b.file)
    || Number(b.file?.id === 'pr-overview') - Number(a.file?.id === 'pr-overview') || a.name.localeCompare(b.name));
}

/** PR advancement uses the same depth-first order even when folders are collapsed. */
export function reviewFileOrder(files: ReviewFile[]): string[] {
  const walk = (node: TreeNode): string[] => orderedChildren(node).flatMap(child => child.file ? [child.file.id] : walk(child));
  return walk(fileTree(files));
}

function fileGlyph(folder = false) {
  return <svg className="review-tree-icon" viewBox="0 0 16 16" width="16" height="16" fill="none" stroke="currentColor" strokeWidth="1.25" strokeLinejoin="round" aria-hidden="true">
    <path d={folder ? 'M1.5 5h5l1.3 1.5h6.7v6h-13zM1.5 5V3.5H6L7.5 5' : 'M3 1.75h6l4 4v8.5H3zM9 2v4h4M5.5 8.25h5m-5 2.5h5'} />
  </svg>;
}

function viewedMarker(viewed: NonNullable<ReviewFile['viewed']>) {
  return <svg className="review-file-viewed" viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" aria-hidden="true">
    <title>{`Viewed ${viewed.viewedAt} at ${viewed.headSha.slice(0, 12)}`}</title>
    <path d="M1 8s2.5-4.5 7-4.5S15 8 15 8s-2.5 4.5-7 4.5S1 8 1 8Z" /><circle cx="8" cy="8" r="2" />
  </svg>;
}

export const ReviewLayout = forwardRef<ReviewLayoutHandle, ReviewLayoutProps>(function ReviewLayout({
  files, activeFileId, onSelectFile, document: documentSlot, documentTools, documentBanner, threads, composer, composerAnchor, onFinish,
  finishing, verdictRequired, finishText, finishDisabled, headerExtra, demoStrip, completionNotice, showVersion, complete, filesCollapsed: rail, onFilesCollapsedChange,
  threadPaneWidth, onThreadPaneWidthChange, onOpenSettings, toolbar, agentStatus, panel, onPanelChange,
}, ref) {
  const [internalPanel, setInternalPanel] = useState<ReviewPanel>(null);
  const [narrow, setNarrow] = useState(() => matchMedia(NARROW_REVIEW_QUERY).matches);
  const [fileWidth, setFileWidth] = useState(236);
  const [threadWidth, setThreadWidth] = useState(() => clampThreads(threadPaneWidth ?? 340));
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [threadHost, setThreadHost] = useState<HTMLElement | null>(null);
  const resize = useRef<{ pane: 'files' | 'threads'; x: number; width: number } | null>(null);
  const filesTrigger = useRef<HTMLButtonElement>(null);
  const threadsTrigger = useRef<HTMLButtonElement>(null);
  const filesClose = useRef<HTMLButtonElement>(null);
  const threadsClose = useRef<HTMLButtonElement>(null);
  const layout = useRef<HTMLDivElement>(null);
  const composerPane = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const pane = composerPane.current;
    const workspace = layout.current;
    if (!pane || !workspace || narrow || !composerAnchor) return;
    const update = () => {
      const anchor = composerAnchor();
      if (!anchor?.getClientRects().length) { pane.style.removeProperty('--review-composer-top'); return; }
      const top = workspace.querySelector('.review-top')?.getBoundingClientRect().bottom ?? 0;
      const y = Math.max(top + 8, anchor.getBoundingClientRect().top) - workspace.getBoundingClientRect().top;
      pane.style.setProperty('--review-composer-top', `${y}px`);
    };
    update();
    window.addEventListener('resize', update);
    const observer = new ResizeObserver(update);
    observer.observe(workspace);
    return () => {
      window.removeEventListener('resize', update);
      observer.disconnect();
      pane.style.removeProperty('--review-composer-top');
    };
  }, [narrow, composerAnchor]);
  const selectedPanel = panel === undefined ? internalPanel : panel;
  const returnFromPanel = (trigger: HTMLButtonElement | null) =>
    layout.current?.querySelector<HTMLElement>('.review-composer textarea:not(:disabled)') ?? trigger;
  const changePanel = (next: ReviewPanel) => {
    if (panel === undefined) setInternalPanel(next);
    onPanelChange?.(next);
  };
  useImperativeHandle(ref, () => ({ openPanel: changePanel, closePanel: () => changePanel(null) }));
  useEffect(() => {
    const query = matchMedia(NARROW_REVIEW_QUERY);
    const update = () => setNarrow(query.matches);
    update();
    query.addEventListener('change', update);
    return () => query.removeEventListener('change', update);
  }, []);
  useEffect(() => {
    const viewport = window.visualViewport;
    if (!viewport) return;
    const update = () => {
      // A smaller visual viewport can be caused by pinch zoom, not a keyboard.
      const offset = viewport.scale <= 1.01 ? Math.max(0, window.innerHeight - viewport.height - viewport.offsetTop) : 0;
      layout.current?.style.setProperty('--review-keyboard-offset', `${offset}px`);
      const followup = offset > 0 && document.activeElement?.closest('.review-followup');
      const scroller = followup && followup.closest('.review-threads-content');
      if (followup && scroller) {
        const hidden = followup.getBoundingClientRect().bottom - scroller.getBoundingClientRect().bottom;
        if (hidden > 0) scroller.scrollTop += hidden + 8;
      }
    };
    update();
    viewport.addEventListener('resize', update);
    viewport.addEventListener('scroll', update);
    return () => {
      viewport.removeEventListener('resize', update);
      viewport.removeEventListener('scroll', update);
    };
  }, []);
  // An active file is never hidden behind a closed ancestor.
  useEffect(() => {
    const path = files.find(file => file.id === activeFileId)?.path;
    if (!path || isAbsolute(path)) return;
    const ancestors = path.split('/').filter(Boolean).slice(0, -1);
    setCollapsed(previous => {
      if (!ancestors.some((_, i) => previous.has(ancestors.slice(0, i + 1).join('/')))) return previous;
      const next = new Set(previous);
      ancestors.forEach((_, i) => next.delete(ancestors.slice(0, i + 1).join('/')));
      return next;
    });
  }, [activeFileId, files]);
  const tree = useMemo(() => fileTree(files), [files]);
  const repeatedNames = useMemo(() => {
    const seen = new Set<string>();
    const repeated = new Set<string>();
    for (const file of files) {
      const name = basename(file.path);
      if (seen.has(name)) repeated.add(name);
      seen.add(name);
    }
    return repeated;
  }, [files]);
  const activeFile = files.find(file => file.id === activeFileId);
  const chooseFile = (id: string) => { onSelectFile(id); changePanel(null); };
  const toggleFolder = (path: string) => setCollapsed(previous => {
    if (activeFile?.path.startsWith(`${path}/`)) return previous;
    const next = new Set(previous);
    if (next.has(path)) next.delete(path); else next.add(path);
    return next;
  });
  function renderNodes(node: TreeNode): ReactNode {
    return orderedChildren(node).map(child => {
      const folder = child.children.size > 0 && !child.file;
      const hidden = collapsed.has(child.path);
      return <li key={child.path}>
        {folder ? <button type="button" className="review-tree-row review-tree-folder"
          aria-expanded={!hidden} aria-label={`${hidden ? 'Expand' : 'Collapse'} ${child.path}`}
          title={child.path} onClick={() => toggleFolder(child.path)}>
          <svg className="review-tree-chevron" viewBox="0 0 16 16" width="14" height="14" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth="1.6"><path d="M6 3.5 10.5 8 6 12.5" /></svg>
          {fileGlyph(true)}<span className="review-tree-name">{child.name}</span>
          {child.count > 0 && <span className="review-tree-count" aria-label={`${child.count} open threads`}>{child.count}</span>}
        </button> : <button type="button" className="review-tree-row"
          aria-current={child.file?.id === activeFileId ? 'page' : undefined} title={child.path}
          aria-label={`${child.path}${child.file?.kind && child.file.kind !== 'markdown' ? `, ${child.file.kind}` : ''}${child.count ? `, ${child.count} open threads` : ''}${child.file?.viewed ? ', viewed' : ''}`}
          onClick={() => chooseFile(child.file!.id)}>
          {fileGlyph()}
          <span className="review-tree-name">{basename(child.name)}
            {isAbsolute(child.name) && repeatedNames.has(basename(child.name)) && <small className="review-tree-path">{child.name.slice(0, -basename(child.name).length - 1)}</small>}
          </span>
          {child.file?.kind && child.file.kind !== 'markdown' && <span className="review-tree-kind" aria-hidden="true">{child.file.kind}</span>}
          {child.file?.viewed && viewedMarker(child.file.viewed)}
          {child.count > 0 && <span className="review-tree-count" aria-hidden="true">{child.count}</span>}
        </button>}
        {folder && !hidden && <ul>{renderNodes(child)}</ul>}
      </li>;
    });
  }
  const filesContent = <nav aria-label="Files" className="review-tree"><ul>{renderNodes(tree)}</ul></nav>;
  const single = files.length < 2;
  const finishLabel = complete ? 'Finished ✓' : finishText ?? (finishing ? 'Sending…' : narrow ? 'Done' : verdictRequired ? 'Finish review…' : 'Finish review');
  function maxFilesWidth() {
    return Math.max(160, Math.min(480, (layout.current?.clientWidth ?? window.innerWidth) - threadWidth - 320));
  }
  function setPaneWidth(pane: 'files' | 'threads', width: number) {
    if (pane === 'files') setFileWidth(Math.round(Math.max(160, Math.min(maxFilesWidth(), width))));
    else setThreadWidth(clampThreads(width));
  }
  function separator(pane: 'files' | 'threads') {
    const filePane = pane === 'files';
    const width = filePane ? fileWidth : threadWidth;
    return <div className={`review-separator review-separator-${pane}`} role="separator"
      aria-label={`Resize ${pane} pane`} aria-orientation="vertical" aria-valuemin={filePane ? 160 : 220}
      aria-valuemax={filePane ? Math.max(width, maxFilesWidth()) : 600} aria-valuenow={width} tabIndex={complete ? -1 : 0}
      onKeyDown={event => {
        if (complete) return;
        const step = filePane ? (event.shiftKey ? 40 : 10) : -16;
        const next = event.key === 'ArrowLeft' ? width - step : event.key === 'ArrowRight' ? width + step
          : filePane && event.key === 'Home' ? 160 : filePane && event.key === 'End' ? maxFilesWidth() : undefined;
        if (next === undefined) return;
        event.preventDefault();
        setPaneWidth(pane, next);
        if (!filePane) onThreadPaneWidthChange(clampThreads(next));
      }}
      onDoubleClick={() => { if (filePane && !complete) setPaneWidth(pane, 236); }}
      onPointerDown={event => {
        if (complete || event.button !== 0) return;
        event.preventDefault();
        resize.current = { pane, x: event.clientX, width };
        event.currentTarget.setPointerCapture(event.pointerId);
      }}
      onPointerMove={event => {
        const start = resize.current;
        if (start?.pane === pane) setPaneWidth(pane, start.width + (event.clientX - start.x) * (filePane ? 1 : -1));
      }}
      onPointerUp={event => {
        const start = resize.current;
        resize.current = null;
        if (!start || start.pane !== pane) return;
        const next = start.width + (event.clientX - start.x) * (filePane ? 1 : -1);
        setPaneWidth(pane, next);
        if (!filePane && next !== start.width) onThreadPaneWidthChange(clampThreads(next));
      }}
      onPointerCancel={() => { resize.current = null; }}
      onLostPointerCapture={() => { resize.current = null; }} />;
  }
  return <div ref={layout} className={`review-layout${composer ? ' has-composer' : ''}`} style={{
    '--review-files-width': single ? '0px' : rail ? '50px' : `${fileWidth}px`,
    '--review-thread-width': `${threadWidth}px`,
  } as CSSProperties}>
    <div className="review-top" data-demo={demoStrip ? '' : undefined}>
    {demoStrip}
    <header className="review-header">
      <div className="review-brand">
        <strong>Discuss</strong>
        <a href="https://github.com/codesoda/discuss-cli" target="_blank" rel="noreferrer" aria-label="View source on GitHub" title="View source on GitHub">
          <svg viewBox="0 0 16 16" width="15" height="15" aria-hidden="true" fill="currentColor"><path d="M8 0a8 8 0 0 0-2.53 15.59c.4.07.55-.17.55-.38l-.01-1.49c-2.23.48-2.7-.95-2.7-.95-.36-.92-.89-1.16-.89-1.16-.73-.5.06-.5.06-.5.8.06 1.23.83 1.23.83.72 1.22 1.88.87 2.34.66.07-.52.28-.87.51-1.07-1.78-.2-3.65-.89-3.65-3.96 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.13 0 0 .67-.21 2.2.82a7.7 7.7 0 0 1 4 0c1.53-1.03 2.2-.82 2.2-.82.44 1.11.16 1.93.08 2.13.51.56.82 1.28.82 2.15 0 3.08-1.88 3.76-3.67 3.95.29.25.54.74.54 1.49l-.01 2.2c0 .21.15.46.55.38A8 8 0 0 0 8 0Z" /></svg>
        </a>
        <Button type="button" variant="ghost" size="sm" className="review-settings-trigger" aria-label="Settings"
          aria-haspopup="dialog" title="Settings" onClick={onOpenSettings}>⚙</Button>
        {showVersion && !narrow && <ReviewVersion />}
      </div>
      <span className="review-current-file" title={activeFile?.path}>{activeFile ? basename(activeFile.path) : 'Review'}</span>
      {headerExtra && <div className="review-header-extra">{headerExtra}</div>}
      <div className="review-header-actions">
        <div className="review-desktop-toolbar">{agentStatus}{toolbar}</div>
        {!single && <Button ref={filesTrigger} type="button" className="review-mobile-action" onClick={() => changePanel('files')}
          aria-label="Files" aria-haspopup="dialog" aria-expanded={narrow && selectedPanel === 'files'} disabled={complete}>Files</Button>}
        <Button ref={threadsTrigger} type="button" className="review-mobile-action" onClick={() => changePanel('threads')} aria-label="Threads" disabled={complete}>Threads</Button>
        <Button id="finish-review" type="button" className="review-done" onClick={onFinish} disabled={complete || finishing || finishDisabled}>{finishLabel}</Button>
      </div>
    </header>
    </div>
    {complete && <div id="done-banner" role="status" className="review-complete">{completionNotice ?? <><strong>Review complete</strong> · You can close this tab.</>}</div>}
    {narrow && !complete && agentStatus && <div className="review-mobile-status">{agentStatus}</div>}
    <div className="review-panes" inert={complete}>
      {!single && <aside className="review-files-pane" aria-label="Files">
        <div className="review-files-header">
          {!rail && <h2>Files ({files.length})</h2>}
          <Button type="button" variant="outline" size="sm" className="review-rail-toggle" aria-label={rail ? 'Expand files' : 'Collapse files'} aria-expanded={!rail}
            disabled={complete} onClick={() => onFilesCollapsedChange(!rail)}>
            <svg viewBox="0 0 16 16" width="14" height="14" fill="none" stroke="currentColor" strokeWidth="1.5" aria-hidden="true"><path d={rail ? 'M6 3.5 10.5 8 6 12.5' : 'M10 3.5 5.5 8 10 12.5'} /></svg>
          </Button>
        </div>
        {!rail && filesContent}
        {rail && <nav aria-label="Files">{files.map(file => <button key={file.id} type="button" className="review-rail-file"
          title={file.path} aria-label={`${file.path}${file.viewed ? ', viewed' : ''}`} aria-current={file.id === activeFileId ? 'page' : undefined}
          disabled={complete} onClick={() => chooseFile(file.id)}>{fileGlyph()}{file.viewed && viewedMarker(file.viewed)}
          {!!file.openThreadCount && <small>{file.openThreadCount}</small>}</button>)}</nav>}
      </aside>}
      {!single && !rail && separator('files')}
      <main className="review-reading" aria-label="Document">
        {documentTools && <div className="review-document-tools" aria-label="Document actions">{documentTools}</div>}
        {documentBanner}
        {documentSlot}
      </main>
      {separator('threads')}
      <aside className="review-threads-host" ref={setThreadHost} aria-label="Threads" />
    </div>
    <div ref={composerPane} className="review-composer" aria-label="Comment composer">{composer}</div>
    <Sheet open={narrow && selectedPanel === 'files'} onOpenChange={open => { if (!open) changePanel(null); }}>
      <SheetPopup side="left" className="review-mobile-sheet review-files-sheet" showCloseButton={false} initialFocus={filesClose}
        portalProps={{ className: 'review-files-portal' }} finalFocus={() => returnFromPanel(filesTrigger.current)}>
        <div className="review-sheet-heading"><SheetTitle>Files</SheetTitle>
          <Button ref={filesClose} type="button" variant="ghost" className="review-files-close"
            onClick={() => changePanel(null)} aria-label="Close Files">×</Button>
        </div>
        {filesContent}
      </SheetPopup>
    </Sheet>
    {threadHost && <Sheet open={!narrow || selectedPanel === 'threads'} modal={narrow} onOpenChange={open => { if (!open && narrow) changePanel(null); }}>
      <SheetPopup side="right" className="review-threads-sheet" showCloseButton={false} initialFocus={narrow ? threadsClose : false}
        finalFocus={narrow ? () => returnFromPanel(threadsTrigger.current) : false} portalProps={{ container: threadHost, keepMounted: true }}>
        <div className="review-sheet-heading"><SheetTitle>Threads</SheetTitle><Button ref={threadsClose} type="button" className="review-mobile-action" onClick={() => changePanel(null)} aria-label="Close Threads">Close</Button></div>
        <div className="review-threads-content">{threads}</div>
      </SheetPopup>
    </Sheet>}
  </div>;
});
