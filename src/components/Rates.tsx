import { useState, type FormEvent } from 'react';
import { setRate, type Rate } from '../lib/desktop';
import { money } from '../lib/format';

const text = {
  local: {
    title: 'Local electricity rate',
    about: 'The price on your own electricity bill. TokenMeter uses it for energy that it measures on this computer.',
  },
  cloud: {
    title: 'Cloud electricity rate',
    about: 'Your own assumption for data centers. No provider publishes energy per token, so TokenMeter shows no cloud energy or cost and does not use this rate yet. It never changes local results.',
  },
};
const taxes = { included: 'Taxes included', excluded: 'Taxes not included', unknown: 'Not sure' };

function Editor({ series, current, act }: { series: Rate['series']; current?: Rate; act: (work: () => Promise<unknown>) => Promise<void> }) {
  const [currency, setCurrency] = useState(current?.currency ?? '');
  const [price, setPrice] = useState('');
  const [tax, setTax] = useState<Rate['taxes']>(current?.taxes ?? 'unknown');
  const [from, setFrom] = useState('');

  function save(event: FormEvent) {
    event.preventDefault();
    void act(async () => {
      await setRate({
        series, currency: currency.trim().toUpperCase(), taxes: tax,
        pricePerKwh: price.trim().replace(',', '.'),
        fromMs: from ? new Date(`${from}T00:00:00`).getTime() : null,
      });
      setPrice('');
      setFrom('');
    });
  }

  return <section className="card" aria-labelledby={`rate-${series}`}>
    <h2 id={`rate-${series}`}>{text[series].title}</h2>
    <p>{text[series].about}</p>
    <p>{current
      ? <><strong>{money(current.microsPerKwh, current.currency)} per kWh</strong> since {new Date(current.fromMs).toLocaleDateString()}. {taxes[current.taxes]}.</>
      : 'No rate set.'}</p>
    <form onSubmit={save}>
      <label>Price per kWh<input required inputMode="decimal" pattern="\s*\d{1,6}([.,]\d{1,6})?\s*" title="A number such as 0.15" placeholder="0.15" value={price} onChange={e => setPrice(e.target.value)} /></label>
      <label>Currency<input required pattern="\s*[A-Za-z]{3}\s*" title="A three-letter code such as USD" placeholder="USD" value={currency} onChange={e => setCurrency(e.target.value)} /></label>
      <label>Taxes<select value={tax} onChange={e => setTax(e.target.value as Rate['taxes'])}>
        {Object.entries(taxes).map(([value, label]) => <option key={value} value={value}>{label}</option>)}
      </select></label>
      <label>Valid from<input type="date" value={from} onChange={e => setFrom(e.target.value)} /><small>Leave empty to start now.</small></label>
      <button type="submit">Save rate</button>
    </form>
  </section>;
}

export function Rates({ rates, act }: { rates: Rate[]; act: (work: () => Promise<unknown>) => Promise<void> }) {
  const current = (series: Rate['series']) => rates.find(r => r.series === series);
  return <>
    {(['local', 'cloud'] as const).map(series => <Editor key={`${series}${current(series)?.fromMs}`} series={series} current={current(series)} act={act} />)}
    <p className="note">A new rate applies from its start. Earlier energy keeps the rate that was valid then.</p>
  </>;
}
