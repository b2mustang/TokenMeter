import { useRef, useState, type FormEvent } from 'react';
import { setPreferences, type Preferences } from '../lib/desktop';
import { money, parseMicros } from '../lib/format';

export function Subscriptions({ preferences, act }: { preferences: Preferences; act: (work: () => Promise<unknown>) => Promise<void> }) {
  const [name, setName] = useState('');
  const [price, setPrice] = useState('');
  const [currency, setCurrency] = useState(preferences.subscriptions.at(0)?.currency ?? '');
  const heading = useRef<HTMLHeadingElement>(null);
  const { subscriptions } = preferences;
  const save = (next: Preferences['subscriptions']) => setPreferences({ ...preferences, subscriptions: next });

  function add(event: FormEvent) {
    event.preventDefault();
    void act(async () => {
      await save([...subscriptions, {
        name: name.trim(), currency: currency.trim().toUpperCase(), pricePerMonth: price.trim().replace(',', '.'),
      }]);
      setName('');
      setPrice('');
    });
  }

  const remove = (index: number) => act(async () => {
    await save(subscriptions.filter((_, other) => other !== index));
    heading.current?.focus();
  });

  return <section className="card" aria-labelledby="subscriptions">
    <h2 id="subscriptions" ref={heading} tabIndex={-1}>Subscriptions</h2>
    <p>What you pay for plans such as Claude or ChatGPT. TokenMeter cannot see your bill, so it shows the amounts that you enter here and never mixes them with an estimate.</p>
    {subscriptions.length > 0 ? <ul className="amounts">{subscriptions.map((s, index) => <li key={index}>
      <span><strong>{s.name}</strong> {money(parseMicros(s.pricePerMonth), s.currency)} per month</span>
      <button type="button" className="quiet" aria-label={`Remove ${s.name}`} onClick={() => void remove(index)}>Remove</button>
    </li>)}</ul> : <p>No subscription entered.</p>}
    <form onSubmit={add}>
      <label>Name<input required maxLength={40} pattern=".*\S.*" title="A name of up to 40 characters" placeholder="Claude Max" value={name} onChange={e => setName(e.target.value)} /></label>
      <label>Price per month<input required inputMode="decimal" pattern="\s*\d{1,6}([.,]\d{1,6})?\s*" title="A number such as 20.00" placeholder="20.00" value={price} onChange={e => setPrice(e.target.value)} /></label>
      <label>Currency<input required pattern="\s*[A-Za-z]{3}\s*" title="A three-letter code such as USD" placeholder="USD" value={currency} onChange={e => setCurrency(e.target.value)} /></label>
      <button type="submit">Add</button>
    </form>
  </section>;
}
