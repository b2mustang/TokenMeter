import type { ReactNode } from 'react';
import type { Energy, Subscription, Usage, UsageRow } from '../lib/desktop';
import { addCloudEnergy, addCosts, day, groupBy, listPrice, money, parseMicros, plural, range, sensorLabels, wattHours, type Period } from '../lib/format';

function Cost({ label, value, children }: { label: string; value: string; children: ReactNode }) {
  return <div className="allowance"><dt>{label}</dt><dd><strong>{value}</strong>{children}</dd></div>;
}

const perCurrency = <T,>(items: T[], currency: (item: T) => string, micros: (item: T) => bigint) =>
  [...groupBy(items, currency)].map(([code, list]) => money(list.reduce((n, item) => n + micros(item), 0n), code));

/** Four kinds of cost, side by side. They measure different things and are never added. */
export function Costs({ period, usage, rows, energy, subscriptions, onRates }: {
  period: Period; usage: Usage; rows: UsageRow[]; energy: Energy[]; subscriptions: Subscription[]; onRates: () => void;
}) {
  const api = addCosts(rows.map(row => row.listCost));
  const sensors = [...groupBy(energy, e => String(e.sensor)).values()].map(list => ({
    label: sensorLabels[list[0].kind] ?? 'Measured energy',
    costs: perCurrency(list.flatMap(e => e.costs), c => c.currency, c => c.micros),
    unpriced: list.reduce((n, e) => n + e.unpricedMicrowattHours, 0n),
  }));
  const local = sensors.filter(s => s.costs.length);
  const cloud = addCloudEnergy(rows.map(row => row.cloudEnergy));
  const cloudEnergy = cloud !== null && cloud.estimated > 0
    ? range(wattHours(cloud.lowNanowattHours / 1000n), wattHours(cloud.highNanowattHours / 1000n)) : null;
  const cloudCosts = cloud?.costs.map(c => range(money(c.lowMicros, c.currency), money(c.highMicros, c.currency))) ?? [];
  return <section className="card" aria-labelledby="costs-heading">
    <h2 id="costs-heading">Costs</h2>
    <dl className="allowances costs">
      <Cost label="Your subscriptions" value={subscriptions.length ? `${perCurrency(subscriptions, s => s.currency, s => parseMicros(s.pricePerMonth)).join(' + ')} per month` : 'None entered'}>
        {subscriptions.map((s, index) => <small key={index}>{s.name}, {money(parseMicros(s.pricePerMonth), s.currency)}</small>)}
        <button type="button" className="quiet" onClick={onRates}>{subscriptions.length ? 'Change' : 'Enter a subscription'}</button>
      </Cost>
      <Cost label="The same tokens at API prices" value={api ? listPrice(api) ?? 'No known price' : 'Not applicable'}>
        {api
          ? <small>Estimate for {plural(api.priced, 'request')} in {plural(period.count, period.unit)}</small>
          : <small>No Claude Code or Codex requests in {plural(period.count, period.unit)}</small>}
        {api !== null && api.unpriced > 0 && <small>{plural(api.unpriced, 'request')} left out, because the price or a count is not known</small>}
        {api !== null && api.atLeast > 0 && <small>{plural(api.atLeast, 'request')} may cost more, because the cache time is not recorded</small>}
      </Cost>
      <Cost label="Electricity on this computer" value={local.length === 1 ? local[0].costs.join(' + ') : local.length ? 'By sensor' : energy.length ? 'No rate set' : 'Not measured'}>
        {local.length > 1 && local.map((s, index) => <small key={index}>{s.label}, {s.costs.join(' + ')}</small>)}
        {local.length > 1 && <small>These sensors can overlap</small>}
        {local.length === 1 && <small>{local[0].label} in {plural(period.count, period.unit)}, at your local rate</small>}
        {local.length > 0 && sensors.filter(s => s.unpriced > 0n).map((s, index) => <small key={index}>{s.label}, {wattHours(s.unpriced)} without a rate</small>)}
      </Cost>
      <Cost label="Electricity of cloud models" value={cloudCosts.join(' + ') || cloudEnergy || 'Unavailable'}>
        {cloudCosts.length > 0 && <small>{cloudEnergy} at your cloud rate</small>}
        {cloudEnergy
          ? <small>By your own assumption, not measured. The provider pays this, not you.</small>
          : <small>TokenMeter includes no energy figures for cloud models</small>}
        {cloudEnergy !== null && cloud!.leftOut > 0 && <small>{plural(cloud!.leftOut, 'request')} left out, because no assumption or count is known</small>}
        {cloudEnergy !== null && cloud!.withoutRate > 0 && <small>{plural(cloud!.withoutRate, 'request')} without a cloud rate</small>}
        <button type="button" className="quiet" onClick={onRates}>{cloudEnergy ? 'Change' : 'Enter an assumption'}</button>
      </Cost>
    </dl>
    <p className="note">These figures measure different things, so TokenMeter does not add them together.{api !== null && ` The API estimate is not a bill. It uses the standard list prices of Anthropic and OpenAI in US dollars, checked on ${day(new Date(`${usage.pricesCheckedOn}T00:00:00`).getTime(), true)}. It leaves out fast mode, tool fees, discounts and taxes, which the records do not show.`}</p>
  </section>;
}
