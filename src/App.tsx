import { useCallback, useEffect, useRef, useState } from 'react';
import { CloudEnergy } from './components/CloudEnergy';
import { Company } from './components/Company';
import { Filter, matches, type UsageFilter } from './components/Filter';
import { Overview } from './components/Overview';
import { Rates } from './components/Rates';
import { Reporting } from './components/Reporting';
import { Settings } from './components/Settings';
import { Sources } from './components/Sources';
import { Subscriptions } from './components/Subscriptions';
import { RunningTask, Tasks } from './components/Tasks';
import {
  DesktopError, exportCompanyReport, exportTasks, exportUsage, getAppStatus, getEnergy, getOverview, getPreferences, getRates, getReporting,
  getTasks, getUsage, isTauri, refreshSources, setPaused,
  type AppStatus, type Energy, type Overview as OverviewData, type Preferences, type Rate, type Reporting as ReportingData, type Task, type Usage,
} from './lib/desktop';
import { boundariesOf, explain, plural, problemText, type Period } from './lib/format';

const views = { overview: 'Overview', tasks: 'Tasks', company: 'Company', sources: 'Sources', rates: 'Rates', settings: 'Settings' };
type View = keyof typeof views;
interface Data {
  period: Period; overview: OverviewData; usage: Usage; energy: Energy[]; rates: Rate[]; preferences: Preferences; reporting: ReportingData;
  tasks: Task[] | null;
}

// A long period takes more work to add up, and changes less.
const POLL_MS = { day: 5_000, month: 30_000 };
const periods: Period[] = [{ unit: 'day', count: 7 }, { unit: 'day', count: 30 }, { unit: 'day', count: 90 }, { unit: 'month', count: 12 }];

const starting = (error: unknown) => error instanceof DesktopError && error.problem === 'notRunning';

/** Names to choose from. Only cloud models have a list cost. */
const cloudModels = (usage: Usage) =>
  [...new Set(usage.rows.flatMap(row => row.listCost && row.model ? [row.model] : []))].sort();

async function load(period: Period, withTasks: boolean): Promise<Data> {
  const boundaries = boundariesOf(period);
  const [overview, usage, energy, rates, preferences, reporting, tasks] = await Promise.all([
    getOverview(), getUsage(boundaries), getEnergy(boundaries), getRates(), getPreferences(), getReporting(),
    withTasks ? getTasks() : null,
  ]);
  return { period, overview, usage, energy, rates, preferences, reporting, tasks };
}

function Desktop() {
  const [view, setView] = useState<View>('overview');
  const [period, setPeriod] = useState(periods[1]);
  const [filter, setFilter] = useState<UsageFilter>('');
  const [data, setData] = useState<Data | null>(null);
  const [status, setStatus] = useState<AppStatus | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [working, setWorking] = useState(false);
  // Only the newest request may change the page.
  const latest = useRef(0);
  const withTasks = view === 'tasks';

  const update = useCallback(async () => {
    const request = ++latest.current;
    try {
      const next = await load(period, withTasks);
      if (request !== latest.current) return;
      setData(next);
      setFailure(null);
    } catch (error) {
      if (request === latest.current && !starting(error)) setFailure(explain(error));
    }
  }, [period, withTasks]);

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout>;
    let current = true;
    const poll = async () => {
      if (!document.hidden) await update();
      if (current) timer = setTimeout(poll, POLL_MS[period.unit]);
    };
    void poll();
    return () => { current = false; clearTimeout(timer); };
  }, [update, period]);

  useEffect(() => {
    getAppStatus().then(setStatus).catch(() => undefined);
  }, []);

  const act = useCallback(async (work: () => Promise<unknown>) => {
    setWorking(true);
    setNotice(null);
    try {
      await work();
    } catch (error) {
      setNotice(explain(error));
    }
    await update();
    setWorking(false);
  }, [update]);

  const save = (write: () => Promise<string>) => act(async () => {
    setNotice(`Saved ${await write()} in your Downloads folder.`);
  });
  const saveUsage = (format: 'csv' | 'json') => save(() => exportUsage(format, boundariesOf(period)));

  const paused = data?.overview.paused ?? false;
  const dated = data?.usage.rows.filter(row => row.bucket !== null) ?? [];
  const problem = data?.overview.problem;
  const readsReports = data != null && (data.reporting.folder !== null || data.reporting.server?.reader === true);
  return <>
    <header className="brand">
      <span className="mark" aria-hidden="true"><i /><i /><i /></span>
      <h1>TokenMeter</h1>
      <nav aria-label="Views">
        {(Object.keys(views) as View[]).filter(name => name !== 'company' || readsReports).map(name => <button
          key={name} type="button" className="tab" aria-current={view === name ? 'page' : undefined}
          onClick={() => { setView(name); setNotice(null); }}
        >{views[name]}</button>)}
      </nav>
      {data && <div className="actions">
        <button type="button" className="quiet" disabled={working} onClick={() => act(refreshSources)}>Refresh</button>
        {data.overview.sources.some(s => s.state !== 'off') && <button type="button" className="quiet" disabled={working} onClick={() => act(() => setPaused(!paused))}>{paused ? 'Resume collecting' : 'Pause collecting'}</button>}
      </div>}
    </header>
    <div role="status" aria-live="polite">
      {notice && <p className="banner">{notice}</p>}
      {paused && <p className="banner">Collecting is paused. Gateways still pass requests on, and those requests are not counted.</p>}
      {!data && !failure && <p>Starting TokenMeter…</p>}
    </div>
    <div role="alert">
      {(failure ?? problem) && <p className="banner warning"><span aria-hidden="true">!</span> {failure ?? problemText[problem!]}</p>}
    </div>
    {data?.overview.task && <RunningTask task={data.overview.task} working={working} act={act} />}
    {data && view === 'overview' && <>
      <div className="filters">
        <div role="group" aria-label="Period">
          {periods.map(choice => <button
            key={`${choice.count} ${choice.unit}`} type="button" className="tab" aria-pressed={period === choice} onClick={() => setPeriod(choice)}
          >Last {plural(choice.count, choice.unit)}</button>)}
        </div>
        <Filter rows={dated} value={filter} onChange={setFilter} />
        <div className="actions">
          <button type="button" className="quiet" disabled={working} onClick={() => saveUsage('csv')}>Export CSV</button>
          <button type="button" className="quiet" disabled={working} onClick={() => saveUsage('json')}>Export JSON</button>
        </div>
      </div>
      {filter !== '' && <p className="note">Tokens, requests, API prices and cloud electricity are for your choice only. Allowances, subscriptions, power on this computer and exports still cover everything.</p>}
      <Overview period={data.period} overview={data.overview} usage={{ ...data.usage, rows: data.usage.rows.filter(row => matches(row, filter)) }} energy={data.energy} filter={filter}
        subscriptions={data.preferences.subscriptions} onSources={() => setView('sources')} onRates={() => setView('rates')} />
    </>}
    {data?.tasks && view === 'tasks' && <Tasks
      tasks={data.tasks} collecting={data.overview.sources.some(s => s.state !== 'off')} working={working} act={act}
      onExport={format => void save(() => exportTasks(format))}
    />}
    {readsReports && view === 'company' && <Company working={working} onExport={(format, days) => void save(() => exportCompanyReport(format, days))} />}
    {data && view === 'sources' && <Sources sources={data.overview.sources} act={act} />}
    {data && view === 'rates' && <>
      <Subscriptions preferences={data.preferences} act={act} />
      <Rates rates={data.rates} act={act} />
      <CloudEnergy preferences={data.preferences} models={cloudModels(data.usage)} act={act} />
    </>}
    {data && view === 'settings' && <>
      <Settings preferences={data.preferences} target={status?.buildTarget ?? ''} act={act} />
      <Reporting key={data.reporting.folder ?? data.reporting.server?.address} reporting={data.reporting} working={working} act={act} />
    </>}
    {status && <footer>TokenMeter {status.version}, {status.buildTarget}</footer>}
  </>;
}

export function App() {
  return <main>
    {isTauri() ? <Desktop /> : <p role="status">Open the TokenMeter desktop app to see your usage. This page has no connection to it.</p>}
  </main>;
}
