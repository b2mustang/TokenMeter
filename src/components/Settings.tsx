import { useState } from 'react';
import { sendTestNotification, setPreferences, type Preferences } from '../lib/desktop';

const steps = [50, 60, 70, 75, 80, 85, 90, 95, 100];

const reopen = (target: string) => target.includes('linux')
  ? 'To see the window again, start TokenMeter again. To quit, turn this off and close the window.'
  : `TokenMeter then stays in the ${target.includes('apple') ? 'menu bar' : 'notification area of the taskbar'}. Choose Quit TokenMeter there to stop it.`;

export function Settings({ preferences, target, act }: {
  preferences: Preferences; target: string; act: (work: () => Promise<unknown>) => Promise<void>;
}) {
  const [asked, setAsked] = useState(false);
  const change = (part: Partial<Preferences>) => void act(() => setPreferences({ ...preferences, ...part }));
  const percent = preferences.alertPercent;
  const choices = percent === null || steps.includes(percent) ? steps : [...steps, percent].sort((a, b) => a - b);
  return <>
    <section className="card" aria-labelledby="settings-background">
      <h2 id="settings-background">Background</h2>
      <label className="check"><input type="checkbox" checked={preferences.runInBackground} onChange={e => change({ runInBackground: e.target.checked })} /> Keep collecting after I close the window</label>
      <p className="note">{reopen(target)}</p>
    </section>
    <section className="card" aria-labelledby="settings-alerts">
      <h2 id="settings-alerts">Allowance alerts</h2>
      <p>Get a notification when a Claude Code or Codex allowance window reaches a level that you choose. Each window alerts once until it resets, and a reading that is out of date never alerts.</p>
      <div className="field">
        <label>Alert me at<select value={percent ?? ''} onChange={e => change({ alertPercent: e.target.value ? Number(e.target.value) : null })}>
          <option value="">Off</option>
          {choices.map(step => <option key={step} value={step}>{step}% used</option>)}
        </select></label>
        <button type="button" className="quiet" onClick={() => {
          setAsked(false);
          void act(async () => { await sendTestNotification(); setAsked(true); });
        }}>Send a test notification</button>
      </div>
      <p className="note" role="status">{asked && 'TokenMeter asked the system to show a notification. If you do not see it, allow notifications for TokenMeter in your system settings.'}</p>
    </section>
  </>;
}
