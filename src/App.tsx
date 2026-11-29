import { useEffect, useState } from 'react';
import { getAppStatus, type AppStatus } from './lib/desktop';

type StatusView =
  | { state: 'loading' | 'unavailable' | 'failed' }
  | { state: 'ready'; data: AppStatus };

export function App() {
  const [view, setView] = useState<StatusView>({ state: 'loading' });
  const [request, setRequest] = useState(0);

  useEffect(() => {
    let current = true;
    getAppStatus().then(data => {
      if (current) setView(data ? { state: 'ready', data } : { state: 'unavailable' });
    }).catch(() => {
      if (current) setView({ state: 'failed' });
    });
    return () => { current = false; };
  }, [request]);

  function refresh() {
    setView({ state: 'loading' });
    setRequest(previous => previous + 1);
  }

  return (
    <main>
      <header className="brand">
        <span className="mark" aria-hidden="true"><i /><i /><i /></span>
        <h1>TokenMeter</h1>
      </header>
      <section aria-labelledby="status-heading">
        <h2 id="status-heading">Desktop status</h2>
        <div role="status" aria-live="polite">
          {view.state === 'loading' && <p>Reading desktop status…</p>}
          {view.state === 'unavailable' && <p>Desktop connection unavailable. Open the TokenMeter desktop app to read its status.</p>}
          {view.state === 'failed' && <p>TokenMeter could not read desktop status. Try again.</p>}
          {view.state === 'ready' && <dl>
            <div><dt>Application version</dt><dd><code>{view.data.version}</code></dd></div>
            <div><dt>Build target</dt><dd><code>{view.data.buildTarget}</code></dd></div>
            <div><dt>Providers</dt><dd><span className="provider">Not configured</span></dd></div>
          </dl>}
        </div>
        <button type="button" disabled={view.state === 'loading'} onClick={refresh}>Refresh status</button>
      </section>
    </main>
  );
}
