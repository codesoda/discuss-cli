import { useEffect, useState } from 'react';
import { Button } from './siteplane/components/button';
import './review-version.css';

type VersionStatus = {
  current: string;
  latest: string | null;
  updateAvailable: boolean;
  releases: { version: string; notes: string }[];
};

const UPDATE_COMMAND = 'discuss update -y';

function copyCommand() {
  if (navigator.clipboard?.writeText) return navigator.clipboard.writeText(UPDATE_COMMAND);
  return new Promise<void>((resolve, reject) => {
    const area = document.createElement('textarea');
    area.value = UPDATE_COMMAND;
    area.readOnly = true;
    area.style.position = 'fixed';
    area.style.opacity = '0';
    document.body.appendChild(area);
    area.select();
    try {
      if (document.execCommand('copy')) resolve();
      else reject(new Error('Copy failed'));
    } catch (error) {
      reject(error);
    } finally {
      area.remove();
    }
  });
}

/** The server checks releases; this component only displays them and copies an update command. */
export function ReviewVersion() {
  const [status, setStatus] = useState<VersionStatus | null>(null);
  const [copyState, setCopyState] = useState<'idle' | 'copied' | 'failed'>('idle');

  useEffect(() => {
    const controller = new AbortController();
    fetch('/api/version', { headers: { Accept: 'application/json' }, signal: controller.signal })
      .then(response => response.ok ? response.json() : null)
      .then((info: VersionStatus | null) => {
        if (info && typeof info.current === 'string' && info.current) setStatus(info);
      })
      .catch(() => { /* Keep the badge hidden if the endpoint is unavailable. */ });
    return () => controller.abort();
  }, []);

  if (!status) return null;
  if (!status.updateAvailable || !status.latest) {
    return <span className="review-version" title="discuss is up to date">v{status.current}</span>;
  }

  const releases = Array.isArray(status.releases) ? status.releases : [];
  return <div className="review-version">
    <details className="review-version-update">
      <summary title="Show changes available in newer versions">
        v{status.current} — update available (v{status.latest})
      </summary>
      <div className="review-version-notes">
        <h2>What’s new since v{status.current}</h2>
        {releases.length ? releases.map((release, index) => <section key={`${release.version}-${index}`}>
          <h3>v{release.version}</h3>
          <pre>{release.notes || 'No release notes provided.'}</pre>
        </section>) : <pre>Release notes are temporarily unavailable.</pre>}
        <Button type="button" variant="outline" onClick={() => {
          void copyCommand().then(() => setCopyState('copied')).catch(() => setCopyState('failed'));
        }}>
          {copyState === 'copied' ? 'Copied ✓' : copyState === 'failed'
            ? `Copy failed — run \`${UPDATE_COMMAND}\`` : `Copy \`${UPDATE_COMMAND}\``}
        </Button>
      </div>
    </details>
  </div>;
}
