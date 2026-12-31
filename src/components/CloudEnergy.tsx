import { useRef, useState, type FormEvent } from 'react';
import { setPreferences, type EnergyAssumption, type Preferences } from '../lib/desktop';
import { range } from '../lib/format';

const empty = { model: '', outputLow: '', outputHigh: '', inputLow: '', inputHigh: '', source: '' };
const amount = { inputMode: 'decimal', pattern: '\\s*\\d{1,4}([.,]\\d{1,6})?\\s*', title: 'A number such as 0.5' } as const;
const decimal = (text: string) => text.trim().replace(',', '.');
/** Drop zeros that carry no information, and nothing else. */
const plain = (text: string) => text.includes('.') ? text.replace(/\.?0+$/, '') : text;

const describe = (a: EnergyAssumption) => {
  const output = `${range(plain(a.outputLow), plain(a.outputHigh))} Wh per 1,000 output tokens`;
  return Number(a.inputHigh) === 0 ? output : `${output}, ${range(plain(a.inputLow), plain(a.inputHigh))} Wh per 1,000 input tokens`;
};

export function CloudEnergy({ preferences, models, act }: {
  preferences: Preferences; models: string[]; act: (work: () => Promise<unknown>) => Promise<void>;
}) {
  const [form, setForm] = useState(empty);
  const heading = useRef<HTMLHeadingElement>(null);
  const { energyAssumptions: list } = preferences;
  const save = (next: EnergyAssumption[]) => setPreferences({ ...preferences, energyAssumptions: next });
  const field = (name: keyof typeof empty) => ({
    value: form[name], onChange: (e: { target: { value: string } }) => setForm({ ...form, [name]: e.target.value }),
  });

  function add(event: FormEvent) {
    event.preventDefault();
    const model = form.model.trim() || null;
    void act(async () => {
      // One entry for each model. A new one takes the place of the old one.
      await save([...list.filter(a => a.model !== model), {
        model, outputLow: decimal(form.outputLow), outputHigh: decimal(form.outputHigh),
        inputLow: decimal(form.inputLow) || '0', inputHigh: decimal(form.inputHigh) || decimal(form.inputLow) || '0',
        source: form.source.trim(),
      }]);
      setForm(empty);
    });
  }

  const remove = (entry: EnergyAssumption) => act(async () => {
    await save(list.filter(other => other !== entry));
    heading.current?.focus();
  });

  return <section className="card" aria-labelledby="cloud-energy">
    <h2 id="cloud-energy" ref={heading} tabIndex={-1}>Cloud energy assumption</h2>
    <p>TokenMeter includes no energy figures for cloud models, because nobody outside the provider can measure them. If you have an estimate that you trust, enter it here as a range in watt-hours per 1,000 tokens. The result is always marked as your assumption.</p>
    {list.length > 0 ? <ul className="amounts">{list.map(a => <li key={a.model ?? ''}>
      <span><strong>{a.model ?? 'All other cloud models'}</strong> {describe(a)}<small>From: {a.source}</small></span>
      <button type="button" className="quiet" aria-label={`Remove the assumption for ${a.model ?? 'all other cloud models'}`} onClick={() => void remove(a)}>Remove</button>
    </li>)}</ul> : <p>No assumption entered.</p>}
    <form onSubmit={add}>
      <label>Model<input list="cloud-models" placeholder="All other models" {...field('model')} /><small>Leave empty for all models without their own entry.</small></label>
      <datalist id="cloud-models">{models.map(model => <option key={model} value={model} />)}</datalist>
      <label>Output, low<input required {...amount} placeholder="Wh per 1,000" {...field('outputLow')} /></label>
      <label>Output, high<input required {...amount} placeholder="Wh per 1,000" {...field('outputHigh')} /></label>
      <label>Input, low<input {...amount} placeholder="Wh per 1,000" {...field('inputLow')} /><small>Input read from a cache is left out.</small></label>
      <label>Input, high<input {...amount} placeholder="Wh per 1,000" {...field('inputHigh')} /><small>Leave empty to assume none.</small></label>
      <label>Where this comes from<input required maxLength={120} pattern=".*\S.*" title="A short note of up to 120 characters" {...field('source')} /></label>
      <button type="submit">Save assumption</button>
    </form>
  </section>;
}
