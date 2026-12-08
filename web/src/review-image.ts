import type { ImageAnchor } from './review-anchors';
import './review-image.css';

interface ImageThread {
  id: string;
  anchorStart: number;
  imageAnchor?: ImageAnchor;
  orphaned?: boolean;
}

export interface ImageReviewHandle {
  update(threads: readonly ImageThread[], activeThreadId: string | undefined, draft: ImageAnchor | undefined, complete: boolean): void;
  jumpToThread(id: string): boolean;
  dispose(): void;
}

interface Point { xPct: number; yPct: number }

const clamp = (value: number) => Math.max(0, Math.min(10000, value));

export function imagePoint(x: number, y: number, rect: Pick<DOMRect, 'left' | 'top' | 'width' | 'height'>): Point {
  return { xPct: clamp(Math.round((x - rect.left) / rect.width * 10000)),
    yPct: clamp(Math.round((y - rect.top) / rect.height * 10000)) };
}

export function imageRectangle(start: Point, end: Point): ImageAnchor {
  return { xPct: Math.min(start.xPct, end.xPct), yPct: Math.min(start.yPct, end.yPct),
    xEndPct: Math.max(start.xPct, end.xPct), yEndPct: Math.max(start.yPct, end.yPct) };
}

function regionValid(anchor: ImageAnchor): boolean {
  return anchor.xEndPct !== undefined && anchor.yEndPct !== undefined
    && anchor.xEndPct > anchor.xPct && anchor.yEndPct > anchor.yPct;
}

function positionRegion(node: HTMLElement, anchor: ImageAnchor) {
  node.style.left = `${anchor.xPct / 100}%`;
  node.style.top = `${anchor.yPct / 100}%`;
  node.style.width = `${((anchor.xEndPct ?? anchor.xPct) - anchor.xPct) / 100}%`;
  node.style.height = `${((anchor.yEndPct ?? anchor.yPct) - anchor.yPct) / 100}%`;
}

/** Decorate the server-parsed image in place; never replace its img or src. */
export function installImageReview(root: Element, { onComment, onOpenThread }: {
  onComment(anchor: ImageAnchor): void;
  onOpenThread(threadId: string): void;
}): ImageReviewHandle | null {
  const review = root.matches('.image-review') ? root : root.querySelector('.image-review');
  const image = review?.querySelector(':scope > img');
  const layer = review?.querySelector(':scope > .pin-layer');
  if (!(review instanceof HTMLElement) || !(image instanceof HTMLImageElement)
    || !(layer instanceof HTMLElement) || review.dataset.imageReviewInstalled) return null;
  const reviewEl = review as HTMLElement;
  const img = image as HTMLImageElement;
  const pinLayer = layer as HTMLElement;
  review.dataset.imageReviewInstalled = 'true';
  const previousTabIndex = image.getAttribute('tabindex');
  const previousLabel = image.getAttribute('aria-label');
  const previousDraggable = image.getAttribute('draggable');
  image.tabIndex = 0;
  image.draggable = false;
  image.setAttribute('aria-label', 'Image. Click to comment on a point, drag to select a region, or press R to select a region with arrow keys and Enter.');
  review.classList.add('review-image-enabled');

  const doc = root.ownerDocument;
  const toolbar = doc.createElement('div');
  toolbar.className = 'review-image-actions';
  toolbar.dataset.discussDecoration = '';
  const pointButton = doc.createElement('button');
  pointButton.type = 'button';
  pointButton.textContent = 'Point';
  pointButton.setAttribute('aria-label', 'Choose a point on the image');
  const regionButton = doc.createElement('button');
  regionButton.type = 'button';
  regionButton.textContent = 'Region';
  regionButton.setAttribute('aria-label', 'Select a region on the image');
  toolbar.append(pointButton, regionButton);
  review.before(toolbar);
  const hint = doc.createElement('span');
  hint.className = 'review-image-hint';
  hint.setAttribute('role', 'status');
  hint.setAttribute('aria-live', 'polite');
  hint.hidden = true;
  review.append(hint);
  const markers = new Map<string, { button: HTMLButtonElement; box?: HTMLDivElement }>();
  let draftBox: HTMLDivElement | undefined;
  let complete = false;
  let mode: 'point' | 'region' | null = null;
  let drag: { id: number; start: Point; rect: DOMRect; preview: HTMLDivElement; moved: boolean } | null = null;
  let keyboard: { start?: Point; cursor: Point; preview: HTMLDivElement } | null = null;
  let suppressClick = false;
  let disposed = false;

  function announce(text: string) { hint.textContent = text; hint.hidden = !text; }
  function setMode(next: typeof mode) {
    mode = next;
    pointButton.setAttribute('aria-pressed', String(next === 'point'));
    regionButton.setAttribute('aria-pressed', String(next === 'region'));
    reviewEl.classList.toggle('review-image-region-armed', next === 'region');
    announce(next === 'point' ? 'Tap a point on the image to comment. Escape cancels.'
      : next === 'region' ? 'Drag diagonally across the image to select a region. Escape cancels.' : '');
  }
  function clearSelection() {
    const current = drag;
    drag = null;
    if (current && img.hasPointerCapture(current.id)) img.releasePointerCapture(current.id);
    current?.preview.remove();
    keyboard?.preview.remove();
    keyboard = null;
  }
  function cancel() { if (drag) suppressClick = true; clearSelection(); setMode(null); }
  function preview() {
    const node = doc.createElement('div');
    node.className = 'image-region preview';
    node.setAttribute('aria-hidden', 'true');
    pinLayer.append(node);
    return node;
  }
  function dragStart(event: PointerEvent) {
    if (complete || event.button !== 0 || drag || (event.pointerType === 'touch' && mode === null)) return;
    clearSelection();
    suppressClick = false;
    const rect = img.getBoundingClientRect();
    drag = { id: event.pointerId, start: imagePoint(event.clientX, event.clientY, rect), rect, preview: preview(), moved: false };
    img.setPointerCapture(event.pointerId);
    event.preventDefault();
  }
  function dragMove(event: PointerEvent) {
    if (!drag || event.pointerId !== drag.id) return;
    const anchor = imageRectangle(drag.start, imagePoint(event.clientX, event.clientY, drag.rect));
    drag.moved ||= (anchor.xEndPct! - anchor.xPct >= 30 || anchor.yEndPct! - anchor.yPct >= 30);
    if (drag.moved) positionRegion(drag.preview, anchor);
  }
  function dragEnd(event: PointerEvent) {
    if (!drag || event.pointerId !== drag.id) return;
    const anchor = imageRectangle(drag.start, imagePoint(event.clientX, event.clientY, drag.rect));
    const moved = drag.moved;
    clearSelection();
    suppressClick = true;
    if (complete) return;
    if (mode === 'point' || (!moved && mode !== 'region')) {
      setMode(null);
      onComment(imagePoint(event.clientX, event.clientY, img.getBoundingClientRect()));
    } else if (moved && regionValid(anchor)) {
      setMode(null);
      onComment(anchor);
    } else {
      announce('Drag diagonally to select a region. Escape cancels.');
    }
  }
  function onClick(event: MouseEvent) {
    if (suppressClick) { suppressClick = false; event.preventDefault(); event.stopPropagation(); }
  }
  function onKey(event: KeyboardEvent) {
    if (complete || event.altKey || event.ctrlKey || event.metaKey) return;
    if (event.key.toLowerCase() === 'r') {
      event.preventDefault();
      clearSelection();
      setMode(null);
      keyboard = { cursor: { xPct: 5000, yPct: 5000 }, preview: preview() };
      positionRegion(keyboard.preview, imageRectangle(keyboard.cursor, { xPct: 5030, yPct: 5030 }));
      announce('Arrow keys move the start point. Enter sets it. Escape cancels.');
      return;
    }
    if (!keyboard) return;
    const step: Record<string, [number, number]> = {
      ArrowLeft: [-100, 0], ArrowRight: [100, 0], ArrowUp: [0, -100], ArrowDown: [0, 100],
    };
    if (step[event.key]) {
      event.preventDefault();
      keyboard.cursor = { xPct: clamp(keyboard.cursor.xPct + step[event.key][0]),
        yPct: clamp(keyboard.cursor.yPct + step[event.key][1]) };
      const other = keyboard.start ?? { xPct: clamp(keyboard.cursor.xPct + 30), yPct: clamp(keyboard.cursor.yPct + 30) };
      positionRegion(keyboard.preview, imageRectangle(keyboard.cursor, other));
    } else if (event.key === 'Enter') {
      event.preventDefault();
      if (!keyboard.start) {
        keyboard.start = { ...keyboard.cursor };
        announce('Start set. Move the opposite corner horizontally and vertically, then press Enter. Escape cancels.');
      } else {
        const anchor = imageRectangle(keyboard.start, keyboard.cursor);
        if (!regionValid(anchor)) { announce('Move horizontally and vertically before pressing Enter.'); return; }
        clearSelection();
        announce('');
        onComment(anchor);
      }
    }
  }
  function onEscape(event: KeyboardEvent) {
    if (event.key !== 'Escape' || (!drag && !keyboard && !mode)) return;
    event.preventDefault();
    event.stopPropagation();
    cancel();
  }
  function onBlur() { if (keyboard) { clearSelection(); announce(''); } }
  function onLostCapture(event: PointerEvent) { if (drag?.id === event.pointerId) cancel(); }
  function onCancel(event: PointerEvent) { if (drag?.id === event.pointerId) cancel(); }
  function onAdditionalPointer(event: PointerEvent) {
    if (drag && event.pointerId !== drag.id && event.pointerType === 'touch') {
      cancel();
      event.stopImmediatePropagation(); // Do not start a new drag on the second pinch finger.
    }
  }
  function onPointAction() { if (!complete) { clearSelection(); setMode(mode === 'point' ? null : 'point'); (image as HTMLImageElement).focus(); } }
  function onRegionAction() { if (!complete) { clearSelection(); setMode(mode === 'region' ? null : 'region'); (image as HTMLImageElement).focus(); } }
  image.addEventListener('pointerdown', dragStart);
  review.addEventListener('pointerdown', onAdditionalPointer, true);
  image.addEventListener('pointermove', dragMove);
  image.addEventListener('pointerup', dragEnd);
  image.addEventListener('pointercancel', onCancel);
  image.addEventListener('lostpointercapture', onLostCapture);
  image.addEventListener('click', onClick);
  image.addEventListener('keydown', onKey);
  image.addEventListener('blur', onBlur);
  image.addEventListener('dragstart', preventDrag);
  function preventDrag(event: DragEvent) { event.preventDefault(); }
  doc.addEventListener('keydown', onEscape, true);
  pointButton.addEventListener('click', onPointAction);
  regionButton.addEventListener('click', onRegionAction);
  setMode(null);

  return {
    update(threads, activeThreadId, draft, isComplete) {
      if (disposed) return;
      complete = isComplete;
      toolbar.hidden = complete;
      if (complete) cancel();
      for (const thread of threads) {
        const anchor = thread.imageAnchor;
        if (thread.orphaned || !anchor) continue;
        let entry = markers.get(thread.id);
        if (!entry) {
          const button = doc.createElement('button');
          button.type = 'button';
          button.className = 'image-pin-marker';
          button.dataset.threadId = thread.id;
          button.addEventListener('click', () => onOpenThread(thread.id));
          layer.append(button);
          entry = { button };
          markers.set(thread.id, entry);
        }
        const region = regionValid(anchor);
        const label = `${region ? 'Region' : 'Pin'} ${thread.anchorStart}`;
        entry.button.textContent = String(thread.anchorStart);
        entry.button.title = label;
        entry.button.setAttribute('aria-label', `Open ${label.toLowerCase()}`);
        entry.button.setAttribute('aria-current', String(thread.id === activeThreadId));
        entry.button.classList.toggle('active', thread.id === activeThreadId);
        entry.button.classList.toggle('region-marker', region);
        entry.button.style.left = `clamp(13px, ${(region ? anchor.xEndPct! : anchor.xPct) / 100}%, calc(100% - 13px))`;
        entry.button.style.top = `clamp(13px, ${anchor.yPct / 100}%, calc(100% - 13px))`;
        if (region) {
          if (!entry.box) {
            entry.box = doc.createElement('div');
            entry.box.className = 'image-region';
            entry.box.setAttribute('aria-hidden', 'true');
            layer.insertBefore(entry.box, entry.button);
          }
          positionRegion(entry.box, anchor);
        } else { entry.box?.remove(); entry.box = undefined; }
      }
      const ids = new Set(threads.filter(thread => !thread.orphaned && thread.imageAnchor).map(thread => thread.id));
      for (const [id, entry] of markers) {
        if (ids.has(id)) continue;
        entry.button.remove(); entry.box?.remove(); markers.delete(id);
      }
      if (draft && regionValid(draft)) {
        if (!draftBox) { draftBox = preview(); }
        positionRegion(draftBox, draft);
      } else { draftBox?.remove(); draftBox = undefined; }
    },
    jumpToThread(id) {
      const button = markers.get(id)?.button;
      if (!button?.isConnected) return false;
      button.scrollIntoView({ block: 'center', inline: 'nearest' });
      button.focus();
      return true;
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      cancel();
      image.removeEventListener('pointerdown', dragStart);
      review.removeEventListener('pointerdown', onAdditionalPointer, true);
      image.removeEventListener('pointermove', dragMove);
      image.removeEventListener('pointerup', dragEnd);
      image.removeEventListener('pointercancel', onCancel);
      image.removeEventListener('lostpointercapture', onLostCapture);
      image.removeEventListener('click', onClick);
      image.removeEventListener('keydown', onKey);
      image.removeEventListener('blur', onBlur);
      image.removeEventListener('dragstart', preventDrag);
      doc.removeEventListener('keydown', onEscape, true);
      pointButton.removeEventListener('click', onPointAction);
      regionButton.removeEventListener('click', onRegionAction);
      for (const entry of markers.values()) { entry.button.remove(); entry.box?.remove(); }
      draftBox?.remove(); toolbar.remove(); hint.remove();
      review.classList.remove('review-image-enabled', 'review-image-region-armed');
      delete review.dataset.imageReviewInstalled;
      if (previousTabIndex === null) image.removeAttribute('tabindex'); else image.setAttribute('tabindex', previousTabIndex);
      if (previousLabel === null) image.removeAttribute('aria-label'); else image.setAttribute('aria-label', previousLabel);
      if (previousDraggable === null) image.removeAttribute('draggable'); else image.setAttribute('draggable', previousDraggable);
    },
  };
}
