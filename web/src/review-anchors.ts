/** Image coordinates are basis points in the rendered image, not CSS pixels. */
export interface ImageAnchor {
  xPct: number;
  yPct: number;
  xEndPct?: number;
  yEndPct?: number;
}

/** Selector evidence captured by the existing prototype inspector. */
export interface ElementAnchor {
  selector: string;
  fallbacks?: string[];
  tag: string;
  textDigest?: string;
  accessibleName?: string;
  route?: string;
  outerHtml: string;
}

/** Keep the existing numeric new-thread draft key for an element selector. */
export function selectorDraftAnchor(selector: string): number {
  let hash = 2166136261;
  for (let index = 0; index < selector.length; index++) {
    hash = Math.imul(hash ^ selector.charCodeAt(index), 16777619);
  }
  return (hash >>> 0) || 1;
}

export function sameImageAnchor(left: ImageAnchor, right: ImageAnchor): boolean {
  return left.xPct === right.xPct && left.yPct === right.yPct
    && left.xEndPct === right.xEndPct && left.yEndPct === right.yEndPct;
}

export function formatImagePercent(basisPoints: number): string {
  return (basisPoints / 100).toFixed(2).replace(/\.00$/, '').replace(/(\.\d)0$/, '$1');
}

// The full breadcrumb (body > … > div.step (4) “text”) goes to the agent;
// the sidebar shows only the clicked element and its text.
export function shortElementLabel(breadcrumb: string, anchor?: Pick<ElementAnchor, 'tag' | 'textDigest'> | null): string {
  const quote = breadcrumb.indexOf(' “');
  const path = quote >= 0 ? breadcrumb.slice(0, quote) : breadcrumb;
  const last = path.split(' > ').pop()?.trim();
  if (last) return last + (quote >= 0 ? breadcrumb.slice(quote) : '');
  return `${anchor?.tag ?? ''}${anchor?.textDigest ? ` “${anchor.textDigest}”` : ''}`.trim();
}

export function imageBreadcrumb(pin: number, anchor: ImageAnchor): string {
  const start = `${formatImagePercent(anchor.xPct)}%,${formatImagePercent(anchor.yPct)}%`;
  if (anchor.xEndPct === undefined || anchor.yEndPct === undefined) return `pin ${pin} at ${start}`;
  return `region ${pin} from ${start} to ${formatImagePercent(anchor.xEndPct)}%,${formatImagePercent(anchor.yEndPct)}%`;
}
