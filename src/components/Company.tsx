import { useCallback, useEffect, useRef, useState } from 'react';
import { getCompanyReport, type Company as CompanyData, type CompanyRow } from '../lib/desktop';
import { addCosts, addTotals, dateTime, exact, explain, groupBy, plural } from '../lib/format';
import { Count, ModelTable, Price } from './ModelTable';

const periods = [7, 30, 90, 365];
const requests = (rows: CompanyRow[]) => rows.reduce((n, row) => n + row.requests, 0);
const tokens = (rows: CompanyRow[]) => addTotals(rows.map(row => row.total));
const byTokens = <T extends { rows: CompanyRow[] }>(a: T, b: T) => Number((tokens(b.rows).known ?? -1n) - (tokens(a.rows).known ?? -1n));

function Sums({ rows }: { rows: CompanyRow[] }) {
  return <>
    <td>{exact(requests(rows))}</td>
    <Count total={tokens(rows)} />
    <Price cost={addCosts(rows.map(row => row.listCost))} />
  </>;
}

/** Every report in the shared folder or on the server. It is read when asked, not all the time, because it comes over the network. */
export function Company({ working, onExport }: { working: boolean; onExport: (format: 'csv' | 'json', days: number) => void }) {
  const [days, setDays] = useState(30);
  const [report, setReport] = useState<CompanyData | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [reading, setReading] = useState(true);
  const [chosen, setChosen] = useState<string | null>(null);
  // Only the newest request may change the page.
  const latest = useRef(0);

  const read = useCallback(async () => {
    const request = ++latest.current;
    setReading(true);
    let next: CompanyData | null = null;
    let problem: string | null = null;
    try {
      next = await getCompanyReport(days);
    } catch (error) {
      problem = explain(error);
    }
    if (request !== latest.current) return;
    setReport(next);
    setFailure(problem);
    setReading(false);
  }, [days]);

  useEffect(() => { void read(); }, [read]);

  const people = [...report?.people ?? []].sort(byTokens);
  const person = people.find(p => p.name === chosen);
  const everyone = people.flatMap(p => p.rows);
  const rows = person?.rows ?? everyone;
  const tasks = [...groupBy(rows.filter(row => row.task !== null), row => row.task!)]
    .map(([task, taskRows]) => ({ task, rows: taskRows })).sort(byTokens);
  return <>
    <div className="filters">
      <div role="group" aria-label="Period">
        {periods.map(choice => <button key={choice} type="button" className="tab" aria-pressed={days === choice} onClick={() => setDays(choice)}>Last {choice} days</button>)}
      </div>
      <div className="actions">
        <button type="button" className="quiet" disabled={reading} onClick={() => void read()}>Read again</button>
        <button type="button" className="quiet" disabled={working} onClick={() => onExport('csv', days)}>Export CSV</button>
        <button type="button" className="quiet" disabled={working} onClick={() => onExport('json', days)}>Export JSON</button>
      </div>
    </div>
    <div role="status">{reading && !report && <p>Reading the reports…</p>}</div>
    <div role="alert">
      {failure && <p className="banner warning"><span aria-hidden="true">!</span> {failure}</p>}
      {report !== null && report.unreadable > 0 && <p className="banner warning"><span aria-hidden="true">!</span> {plural(report.unreadable, 'report')} could not be read and {report.unreadable === 1 ? 'is' : 'are'} left out. A damaged file or another version of TokenMeter can be the reason.</p>}
    </div>
    {report && people.length === 0 && <section className="card empty">
      <h2>No reports yet</h2>
      <p>Reports appear here after someone starts reporting under Settings.</p>
    </section>}
    {report && people.length > 0 && <>
      <section className="card" aria-labelledby="people-heading">
        <h2 id="people-heading">Usage by person</h2>
        <div className="scroll" role="group" aria-labelledby="people-heading" tabIndex={0}><table>
          <thead><tr>{['Person', 'Requests', 'Tokens', 'At API prices', 'Last report'].map(h => <th scope="col" key={h}>{h}</th>)}</tr></thead>
          <tbody>
            <tr>
              <th scope="row"><button type="button" className="link" aria-pressed={!person} onClick={() => setChosen(null)}>Everyone</button><small>{plural(people.length, 'person', 'people')}</small></th>
              <Sums rows={everyone} /><td />
            </tr>
            {people.map(p => <tr key={p.name}>
              <th scope="row"><button type="button" className="link" aria-pressed={p === person} onClick={() => setChosen(p.name)}>{p.name}</button>{(p.computers > 1 || p.modelServer) && <small>{[p.computers > 0 && plural(p.computers, 'computer'), p.modelServer && 'model server'].filter(Boolean).join(', ')}</small>}</th>
              <Sums rows={p.rows} /><td>{dateTime(p.reportedAtMs)}</td>
            </tr>)}
          </tbody>
        </table></div>
        <p className="note">From {report.fromDay}, in days of UTC. Every installation reports its own counts, and TokenMeter cannot check them. Choose a person to see their models.</p>
      </section>
      <section className="card" aria-labelledby="company-models">
        <h2 id="company-models">Models: {person?.name ?? 'Everyone'}</h2>
        {rows.length > 0 ? <ModelTable rows={rows} labelledBy="company-models" /> : <p>No requests were reported in this period.</p>}
      </section>
      {tasks.length > 0 && <section className="card" aria-labelledby="company-tasks">
        <h2 id="company-tasks">Tasks: {person?.name ?? 'Everyone'}</h2>
        <div className="scroll" role="group" aria-labelledby="company-tasks" tabIndex={0}><table>
          <thead><tr>{['Task', 'Requests', 'Tokens', 'At API prices'].map(h => <th scope="col" key={h}>{h}</th>)}</tr></thead>
          <tbody>{tasks.map(({ task, rows: taskRows }) => <tr key={task}><th scope="row">{task}</th><Sums rows={taskRows} /></tr>)}</tbody>
        </table></div>
        <p className="note">Only from people who report their tasks. Tasks with the same name are added up.</p>
      </section>}
    </>}
  </>;
}
