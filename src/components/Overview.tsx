import type { ReactNode } from 'react';
import type { Energy, ListCost, Overview as OverviewData, SourceName, Subscription, Total, Usage, UsageRow } from '../lib/desktop';
import {
  addCosts, addTotals, ago, compact, day, duration, exact, groupBy, listPrice, moment, money, plural, sensorLabels, sourceLabels, wattHours, windowLabel,
  type Period,
} from '../lib/format';
import { ColumnChart, type Series } from './ColumnChart';
import { Costs } from './Costs';
import { filterLabel, type UsageFilter } from './Filter';

/** Fixed order and colors. A tool keeps its color whatever else is shown. */
const usageSources: SourceName[] = ['claudeHistory', 'codexHistory', 'ollama', 'lmStudio'];

function Tile({ label, value, children }: { label: string; value: string; children?: ReactNode }) {
  return <div className="tile"><dt>{label}</dt><dd><strong>{value}</strong>{children}</dd></div>;
}

/** One count, saying how many requests did not report it. */
function Count({ total }: { total: Total }) {
  return <td>
    {total.known === null ? <span title="Not reported">–</span> : exact(total.known)}
    {total.known !== null && total.unknownEvents > 0 && <small>{exact(total.unknownEvents)} not reported</small>}
  </td>;
}

/** The API estimate of one model. A dash never stands for free. */
function Price({ cost }: { cost: ListCost }) {
  const price = listPrice(cost);
  return <td>
    {price ?? <span title={cost ? 'No known price' : 'Runs on this computer'}>–</span>}
    {price !== null && cost !== null && cost.unpriced > 0 && <small>{exact(cost.unpriced)} left out</small>}
  </td>;
}

interface Reading {
  /** Percentage points times 10,000, or null when not reported. */
  used: number | null;
  resetAt: number | null;
  receivedAt: number;
  stale: boolean;
}

function Allowance({ label, reading }: { label: string; reading: Reading | null }) {
  const percent = reading?.used == null ? null : reading.used / 10_000;
  return <div className="allowance">
    <dt>{label}</dt>
    <dd>
      <strong>{percent === null ? 'Not reported' : `${percent.toLocaleString(undefined, { maximumFractionDigits: 1 })}% used`}</strong>
      {percent !== null && <meter min={0} max={100} value={Math.min(100, percent)} aria-label={`${label} used`} />}
      {reading && <small>
        {reading.resetAt !== null && `Resets ${moment(reading.resetAt)}. `}
        {`Reported ${ago(reading.receivedAt)}.`}
        {reading.stale && ' This reading is out of date.'}
      </small>}
    </dd>
  </div>;
}

export function Overview({ period, overview, usage, energy, filter, subscriptions, onSources, onRates }: {
  period: Period; overview: OverviewData; usage: Usage; energy: Energy[]; filter: UsageFilter; subscriptions: Subscription[]; onSources: () => void; onRates: () => void;
}) {
  const dated = usage.rows.filter(row => row.bucket !== null);
  const undated = usage.rows.filter(row => row.bucket === null).reduce((n, row) => n + row.requests, 0);
  const all = addTotals(dated.map(row => row.total));
  const sum = (pick: (row: UsageRow) => number) => dated.reduce((n, row) => n + pick(row), 0);
  const quota = overview.sources.find(s => s.name === 'claudeQuota')?.quota?.reading;
  const claudeWindow = (window: NonNullable<typeof quota>['five_hour']): Reading | null => window && {
    used: window.availability === 'unavailable' ? null : window.used_scale4,
    resetAt: window.reset_at_ms, receivedAt: window.received_at_ms, stale: window.stale,
  };
  const limits = overview.sources.find(s => s.name === 'codexQuota')?.limits ?? [];
  const sensors = [...new Set(energy.map(e => e.sensor))];
  const length = usage.boundaries[usage.boundaries.length - 1] - usage.boundaries[0];

  if (!overview.sources.some(s => s.state !== 'off') && !filter && !usage.rows.length && !energy.length) {
    return <section className="card empty">
      <h2>Choose what TokenMeter may read</h2>
      <p>Every source is off until you turn it on. TokenMeter keeps token counts, model names and times on this computer. It never stores prompts or replies, and TokenMeter itself sends nothing over the internet.</p>
      <button type="button" onClick={onSources}>Choose sources</button>
    </section>;
  }

  const series: Series[] = usageSources
    .filter(name => dated.some(row => row.source === name))
    .map(name => ({ key: name, label: sourceLabels[name], tone: `tone-${name}` }));
  const models = [...groupBy(dated, row => `${row.source}/${row.model ?? ''}`).values()]
    .map(rows => ({
      rows,
      total: addTotals(rows.map(r => r.total)),
      cost: addCosts(rows.map(r => r.listCost)),
      requests: rows.reduce((n, r) => n + r.requests, 0),
    }))
    .sort((a, b) => Number((b.total.known ?? -1n) - (a.total.known ?? -1n)));

  return <>
    <dl className="tiles">
      <Tile label="Tokens" value={all.known === null ? 'None recorded' : compact(all.known)}>
        <small>Input, cache and output</small>
        {all.unknownEvents > 0 && <small>{plural(all.unknownEvents, 'request')} reported no total</small>}
      </Tile>
      <Tile label="Requests" value={exact(sum(r => r.requests))}>
        {sum(r => r.incomplete) > 0 && <small>{exact(sum(r => r.incomplete))} incomplete</small>}
        {sum(r => r.excluded) > 0 && <small>{exact(sum(r => r.excluded))} left out, because records disagree</small>}
      </Tile>
      {sensors.map(sensor => {
        const rows = energy.filter(e => e.sensor === sensor);
        const costs = groupBy(rows.flatMap(r => r.costs), c => c.currency);
        const unpriced = rows.reduce((n, r) => n + r.unpricedMicrowattHours, 0n);
        const covered = rows.reduce((n, r) => n + r.coveredSeconds, 0);
        return <Tile key={sensor} label={sensorLabels[rows[0].kind] ?? 'Measured energy'} value={wattHours(rows.reduce((n, r) => n + r.microwattHours, 0n))}>
          {[...costs].map(([currency, list]) => <small key={currency}>{money(list.reduce((n, c) => n + c.micros, 0n), currency)} at your local rate</small>)}
          {unpriced > 0n && <small>{wattHours(unpriced)} without a rate</small>}
          <small>Measured for {duration(covered)} of {duration(length / 1000)}</small>
        </Tile>;
      })}
    </dl>
    <Costs period={period} usage={usage} rows={dated} energy={energy} subscriptions={subscriptions} onRates={onRates} />
    {quota && <section className="card" aria-labelledby="allowance-heading">
      <h2 id="allowance-heading">Claude Code allowance</h2>
      <dl className="allowances">
        <Allowance label="5-hour window" reading={claudeWindow(quota.five_hour)} />
        <Allowance label="7-day window" reading={claudeWindow(quota.seven_day)} />
      </dl>
      <p className="note">Claude Code reports these numbers. They do not say which account they belong to.</p>
    </section>}
    {limits.length > 0 && <section className="card" aria-labelledby="limits-heading">
      <h2 id="limits-heading">Codex allowance</h2>
      <dl className="allowances">{limits.map((l, index) => <Allowance
        key={index} label={l.limit === 'codex' ? windowLabel(l.windowMinutes) : `${l.name ?? l.limit}, ${windowLabel(l.windowMinutes)}`}
        reading={{ used: l.usedScale4, resetAt: l.resetAtMs, receivedAt: l.receivedAtMs, stale: l.stale }}
      />)}</dl>
      <p className="note">Codex reports these numbers for the account that is signed in to it.</p>
    </section>}
    {series.length > 0 ? <ColumnChart
      title={`Tokens by ${period.unit}`} unit={period.unit} boundaries={usage.boundaries} series={series}
      value={(bucket, key) => addTotals(dated.filter(r => r.bucket === bucket && r.source === key).map(r => r.total)).known}
      format={v => exact(v)} formatAxis={compact}
    /> : <section className="card empty"><p>No requests{filter && ` for ${filterLabel(filter)}`} were recorded between {day(usage.boundaries[0], period.unit === 'month')} and today.</p></section>}
    {models.length > 0 && <section className="card" aria-labelledby="models-heading">
      <h2 id="models-heading">Tokens by model</h2>
      <div className="scroll" role="group" aria-labelledby="models-heading" tabIndex={0}><table>
        <thead><tr>{['Model', 'Requests', 'Input', 'Cache read', 'Cache write', 'Output', 'Reasoning', 'Total', 'At API prices'].map(h => <th scope="col" key={h}>{h}</th>)}</tr></thead>
        <tbody>{models.map(({ rows, total, cost, requests }) => <tr key={`${rows[0].source}/${rows[0].model}`}>
          <th scope="row">{rows[0].model ?? 'Unknown model'}<small>{sourceLabels[rows[0].source]}</small></th>
          <td>{exact(requests)}</td>
          {(['input', 'cacheRead', 'cacheWrite', 'output', 'reasoning'] as const).map(name =>
            <Count key={name} total={addTotals(rows.map(r => r[name]))} />)}
          <Count total={total} />
          <Price cost={cost} />
        </tr>)}</tbody>
      </table></div>
      <p className="note">Input includes cache tokens, and output includes reasoning tokens. A dash means not reported, or no known price.</p>
    </section>}
    {undated > 0 && <p className="note">{plural(undated, 'request')} without a recorded time {undated === 1 ? 'is' : 'are'} not shown here. Exports include them.</p>}
    {sensors.map(sensor => {
      const rows = energy.filter(e => e.sensor === sensor);
      const label = sensorLabels[rows[0].kind] ?? 'Measured energy';
      return <ColumnChart
        key={sensor} title={`${label} by ${period.unit}`} unit={period.unit} boundaries={usage.boundaries}
        series={[{ key: 'energy', label, tone: 'tone-energy' }]}
        value={bucket => rows.find(r => r.bucket === bucket)?.microwattHours ?? null}
        format={wattHours} formatAxis={v => wattHours(BigInt(Math.round(v)))}
      />;
    })}
    {sensors.length > 0 && <p className="note">Energy covers everything that used the component while TokenMeter was measuring, not only AI work. Cloud models are not included.{sensors.length > 1 && ' These sensors can overlap, so do not add them together.'}</p>}
  </>;
}
