// Preserve server-owned anchor indices and hunk line mappings.

/** A file heading is commentable only through its explicit anchor control. */
export function isDiffFileHeading(anchor: Element): boolean {
  return anchor.matches('h3[data-anchor-idx].review-diff-file-heading');
}

/** Decorate the currently mounted diff; call after replacing server HTML. */
export function prepareReviewDiff(root: Element): void {
  root.classList.add('review-diff');

  for (const heading of root.querySelectorAll<HTMLElement>('h3[data-anchor-idx]')) {
    heading.classList.add('review-diff-file-heading');
    const metadata = heading.nextElementSibling;
    if (metadata?.matches('p')) {
      metadata.classList.add('review-diff-metadata');
      if (!heading.querySelector('.review-diff-stats')) {
        const stats = root.ownerDocument.createElement('span');
        stats.className = 'review-diff-stats';
        stats.dataset.discussDecoration = '';
        const text = metadata.textContent?.trim() ?? '';
        const counts = text.match(/^\+(\d+)\s+[−-](\d+)(?:\s+·\s+)?(.*)$/);
        if (counts) {
          const additions = root.ownerDocument.createElement('span');
          additions.className = 'review-diff-additions';
          additions.textContent = `+${counts[1]}`;
          const deletions = root.ownerDocument.createElement('span');
          deletions.className = 'review-diff-deletions';
          deletions.textContent = `−${counts[2]}`;
          stats.append(additions, deletions);
          if (counts[3]) {
            const status = root.ownerDocument.createElement('span');
            status.className = 'review-diff-status';
            status.textContent = counts[3];
            stats.append(status);
          }
        } else if (text) {
          stats.textContent = text;
        }
        heading.append(stats);
      }
    }
  }

  for (const wrap of root.querySelectorAll<HTMLElement>('.pre-wrap[data-anchor-idx]')) {
    if (wrap.querySelector('pre > code[class*="language-diff"]')) wrap.classList.add('review-diff-hunk');
  }
}

// Parent: label the heading [data-anchor-comment] button "Comment on file <path>";
// skip generic heading clicks via isDiffFileHeading. Place hunk controls on
// .pre-wrap outside the clipped pre; never bind a second click handler here.
