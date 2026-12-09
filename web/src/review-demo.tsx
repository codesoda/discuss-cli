import './review-demo.css';

/** The demoScenarios entries supplied by the bundled, offline demo session seed. */
export type DemoScenarioLink = {
  id: string;
  label: string;
  description: string;
  url: string;
  active: boolean;
};

const labels: Record<string, string> = {
  tour: 'Feature tour',
  pr: 'Example PR',
  'local-app': 'Local app',
};

function scenarioUrl(link: DemoScenarioLink, preview: boolean): string | null {
  if (!Object.hasOwn(labels, link.id)) return null;
  try {
    const url = new URL(link.url);
    // Demo links are seeded by the local launcher. Never navigate to an
    // arbitrary URL supplied through state, even if it looks like a scenario.
    if (url.protocol !== 'http:' || url.hostname !== '127.0.0.1' || !url.port
      || url.username || url.password || url.pathname !== '/' || url.hash
      || [...url.searchParams.keys()].some(key => key !== 'ui')) return null;
    if (url.searchParams.has('ui') && (url.searchParams.getAll('ui').length !== 1
      || url.searchParams.get('ui') !== 'next')) return null;
    if (preview) url.searchParams.set('ui', 'next');
    return url.href;
  } catch {
    return null;
  }
}

/** Place inside the review header; absent entirely for non-demo sessions. */
export function ReviewDemo({ scenarios, demoPr = false }: {
  scenarios?: readonly DemoScenarioLink[] | null;
  demoPr?: boolean;
}) {
  const preview = typeof window !== 'undefined' && new URLSearchParams(window.location.search).get('ui') === 'next';
  const options = (scenarios ?? []).flatMap(link => {
    const url = scenarioUrl(link, preview);
    return url ? [{ ...link, url }] : [];
  });
  if (!options.length) return null;
  const active = options.find(link => link.active) ?? options[0];

  return <div className="review-demo" id="demo-strip">
    <strong>DEMO MODE</strong>
    <select className="review-demo-scenarios" id="demo-scenarios" aria-label="Demo scenario"
      value={active.url} onChange={event => {
        const chosen = options.find(link => link.url === event.currentTarget.value);
        if (chosen && !chosen.active) window.location.assign(chosen.url);
      }}>
      {options.map(link => <option key={link.id} value={link.url} data-demo-scenario={link.id}
        title={link.description}>{labels[link.id] ?? link.label}</option>)}
    </select>
    {demoPr && <span id="demo-notice">Synthetic example · publishing disabled</span>}
  </div>;
}
