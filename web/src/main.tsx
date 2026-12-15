import { createRoot } from 'react-dom/client';
import { ReviewApp, type RenderedFile } from './review-app';
import { reviewJson } from './review-api';
import type { ReviewPreferences } from './review-dialogs';
import type { ReviewSnapshot } from './review-model';
import { Button } from './siteplane/components/button';
import './index.css';

const page = window as Window & {
  __DISCUSS_INITIAL_STATE__?: ReviewSnapshot;
  __DISCUSS_RENDERED_FILES__?: RenderedFile[];
  __DISCUSS_PREFS__?: ReviewPreferences;
};
const root = createRoot(document.getElementById('root')!);

async function boot() {
  try {
    const seed = page.__DISCUSS_INITIAL_STATE__ ?? await reviewJson<ReviewSnapshot>('/api/state');
    if (!Array.isArray(seed.files) || !Array.isArray(seed.threads)) throw new Error('Review state is invalid.');
    const rendered = page.__DISCUSS_RENDERED_FILES__;
    // PR import can finish between the server's state snapshot and HTML rendering.
    // A loading seed can reference a placeholder replaced by the imported files.
    // Mount so the socket snapshot can trigger the reload with a consistent seed.
    if (!Array.isArray(rendered) || (seed.prSession?.phase !== 'loading'
      && seed.files.some(file => !rendered.some(item => item.id === file.id)))) {
      throw new Error('Rendered review files are missing.');
    }
    root.render(<ReviewApp seed={seed} files={rendered} initialPrefs={page.__DISCUSS_PREFS__} />);
  } catch (error) {
    root.render(<section role="alert">{error instanceof Error ? error.message : 'Could not load review.'}
      {' '}<Button type="button" onClick={() => void boot()}>Retry</Button></section>);
  }
}

void boot();
