import { createElement, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { useReviewVoice } from '../src/review-voice';

declare global { interface Window { changeFile: (file: string) => void; __notes: string[] } }

function App() {
  const [file, setFile] = useState('a');
  window.changeFile = setFile;
  const { control, status } = useReviewVoice({ voiceNotesEnabled: true, sharedSession: false,
    complete: false, fileId: file, fileKind: 'markdown', sourceVersion: 0,
    getHoveredAnchor: target => target.closest('[data-anchor]')
      ? { startIdx: 1, endIdx: 1, snippet: 'sample' } : null,
    onRecorded: (anchor, audioId, text) => { window.__notes.push(`${anchor.startIdx}:${audioId}:${text}`); },
  });
  return createElement('div', null, createElement('p', { 'data-anchor': '' }, 'sample'), control,
    createElement('output', null, status));
}

createRoot(document.getElementById('root')!).render(createElement(App));
