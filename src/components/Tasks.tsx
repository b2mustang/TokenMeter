import { useRef, useState, type FormEvent } from 'react';
import { deleteTask, startTask, stopTask, type Overview, type Task } from '../lib/desktop';
import { addCosts, addTotals, compact, dateTime, duration, exact, groupBy, listPrice, money, plural, sensorLabels, wattHours } from '../lib/format';
import { Count, ModelTable, Price } from './ModelTable';

type Act = (work: () => Promise<unknown>) => Promise<void>;
const requests = (task: Task) => task.rows.reduce((n, row) => n + row.requests, 0);

/** On every page, because a forgotten task keeps counting. */
export function RunningTask({ task, working, act }: { task: NonNullable<Overview['task']>; working: boolean; act: Act }) {
  return <div className="banner running">
    <span>Task <strong>{task.name}</strong> has been running since {dateTime(task.startedMs)}.</span>
    <button type="button" className="quiet" disabled={working} onClick={() => void act(stopTask)}>Stop task</button>
  </div>;
}

function Details({ task, working, act, onDeleted }: { task: Task; working: boolean; act: Act; onDeleted: () => void }) {
  const [asked, setAsked] = useState(false);
  const [confirming, setConfirming] = useState(false);
  const total = addTotals(task.rows.map(row => row.total));
  const cost = addCosts(task.rows.map(row => row.listCost));
  return <section className="card task" aria-labelledby="task-heading">
    <h2 id="task-heading">{task.name}</h2>
    <p className="note">{dateTime(task.startedMs)} to {task.stoppedMs === null ? 'now' : dateTime(task.stoppedMs)}{task.periods > 1 && `, in ${plural(task.periods, 'period')}`}</p>
    <dl className="allowances">
      <div className="allowance"><dt>Tokens</dt><dd><strong>{total.known === null ? 'None recorded' : compact(total.known)}</strong>
        {total.unknownEvents > 0 && <small>{plural(total.unknownEvents, 'request')} reported no total</small>}</dd></div>
      <div className="allowance"><dt>Requests</dt><dd><strong>{exact(requests(task))}</strong></dd></div>
      <div className="allowance"><dt>Running time</dt><dd><strong>{duration(task.seconds)}</strong></dd></div>
      <div className="allowance"><dt>At API prices</dt><dd><strong>{cost === null ? 'Not applicable' : listPrice(cost) ?? 'No known price'}</strong>
        {cost !== null && <small>An estimate, not a bill</small>}</dd></div>
      {task.energy.map(sensor => <div className="allowance" key={sensor.sensor}><dt>{sensorLabels[sensor.kind] ?? 'Measured energy'}</dt><dd>
        <strong>{wattHours(sensor.microwattHours)}</strong>
        {[...groupBy(sensor.costs, c => c.currency)].map(([currency, costs]) => <small key={currency}>{money(costs.reduce((n, c) => n + c.micros, 0n), currency)} at your local rate</small>)}
        <small>All programs, measured for {duration(sensor.coveredSeconds)}</small>
      </dd></div>)}
    </dl>
    {task.rows.length > 0
      ? <ModelTable rows={task.rows} labelledBy="task-heading" />
      : <p>No requests were recorded during this task.</p>}
    <div className="actions">
      {!task.running && <button type="button" disabled={working} onClick={() => void act(() => startTask(task.name))}>Continue this task</button>}
      {confirming ? <span className="confirm" role="group" aria-label={`Delete task ${task.name}`}>
        <span id="delete-task">Delete this task and its times? The recorded usage stays in the overview. This cannot be undone.</span>
        <button type="button" className="danger" onClick={() => {
          setConfirming(false);
          void act(async () => { await deleteTask(task.id); onDeleted(); });
        }}>Delete task</button>
        <button type="button" className="quiet" autoFocus aria-describedby="delete-task" onClick={() => setConfirming(false)}>Keep it</button>
      </span> : <button type="button" className="quiet" autoFocus={asked} onClick={() => { setAsked(true); setConfirming(true); }}>Delete task…</button>}
    </div>
  </section>;
}

export function Tasks({ tasks, collecting, working, act, onExport }: {
  tasks: Task[]; collecting: boolean; working: boolean; act: Act; onExport: (format: 'csv' | 'json') => void;
}) {
  const [name, setName] = useState('');
  const [chosen, setChosen] = useState<string | null>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const shown = tasks.find(task => task.id === chosen) ?? tasks.at(0);

  function start(event: FormEvent) {
    event.preventDefault();
    void act(async () => {
      await startTask(name.trim());
      setName('');
      // The started task is now the first one.
      setChosen(null);
    });
  }

  return <>
    <section className="card" aria-labelledby="start-heading">
      <h2 id="start-heading" ref={heading} tabIndex={-1}>Measure a task</h2>
      <p>Start a task when you begin and stop it when you are done. Everything that TokenMeter records on this computer in between counts, so other AI work at the same time is included.</p>
      {!collecting && <p className="note">Every source is off, so nothing can be recorded yet. Turn one on under Sources.</p>}
      <form className="field" onSubmit={start}>
        <label>Task name<input required maxLength={80} pattern=".*\S.*" title="A name of up to 80 characters" placeholder="Fix the login page" list="task-names" value={name} onChange={e => setName(e.target.value)} />
          <datalist id="task-names">{tasks.map(task => <option key={task.id} value={task.name} />)}</datalist></label>
        <button type="submit" disabled={working}>Start task</button>
      </form>
      <p className="note">Starting a task stops the one that is running. The name of an earlier task continues it.</p>
    </section>
    {shown && <section className="card" aria-labelledby="tasks-heading">
      <div className="card-head">
        <h2 id="tasks-heading">Your tasks</h2>
        <div className="actions">
          <button type="button" className="quiet" disabled={working} onClick={() => onExport('csv')}>Export CSV</button>
          <button type="button" className="quiet" disabled={working} onClick={() => onExport('json')}>Export JSON</button>
        </div>
      </div>
      <div className="scroll" role="group" aria-labelledby="tasks-heading" tabIndex={0}><table>
        <thead><tr>{['Task', 'Running time', 'Requests', 'Tokens', 'At API prices'].map(h => <th scope="col" key={h}>{h}</th>)}</tr></thead>
        <tbody>{tasks.map(task => <tr key={task.id}>
          <th scope="row"><button type="button" className="link" aria-pressed={task === shown} onClick={() => setChosen(task.id)}>{task.name}</button><small>{task.running ? 'Running' : dateTime(task.startedMs)}</small></th>
          <td>{duration(task.seconds)}</td>
          <td>{exact(requests(task))}</td>
          <Count total={addTotals(task.rows.map(row => row.total))} />
          <Price cost={addCosts(task.rows.map(row => row.listCost))} />
        </tr>)}</tbody>
      </table></div>
      <p className="note">New requests can take half a minute to appear. Choose a task to see its models.</p>
    </section>}
    {shown && <Details key={shown.id} task={shown} working={working} act={act} onDeleted={() => { setChosen(null); heading.current?.focus(); }} />}
  </>;
}
