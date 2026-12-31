import { DesktopError, type CloudEnergy, type ListCost, type Problem, type SourceName, type Total } from './desktop';

export const sourceLabels: Record<SourceName, string> = {
  claudeHistory: 'Claude Code',
  claudeQuota: 'Claude Code allowance',
  codexHistory: 'Codex',
  codexQuota: 'Codex allowance',
  ollama: 'Ollama',
  lmStudio: 'LM Studio',
  telemetry: 'Power sensors',
};

export const sensorLabels: Record<string, string> = { gpu: 'Graphics energy', cpu: 'Processor energy' };

export const problemText: Record<Problem, string> = {
  profile: 'TokenMeter cannot read its settings, or they do not match its database. Nothing was changed. Restore both files from the same backup to continue.',
  secretStore: 'TokenMeter cannot use the credential store of this computer, or its key is missing. Collection is stopped. Unlock the credential store, then choose Refresh.',
  inUse: 'Another TokenMeter window is already open. Use that one, or close it first.',
  storage: 'TokenMeter could not read or write its data. Check that the disk has free space, then try again.',
  busy: 'The database is busy. Try again in a moment.',
  random: 'The operating system did not provide random data. Restart the computer, then try again.',
  invalidInput: 'TokenMeter did not accept that value. Check it, then try again.',
  notRunning: 'TokenMeter is still starting.',
  rateOrder: 'The start must be later than the start of the current rate, and not in the future.',
  export: 'TokenMeter could not save the file in your Downloads folder.',
  notification: 'The system did not accept the notification. Check that notifications are allowed for TokenMeter.',
  reportFolder: 'TokenMeter cannot open the shared folder. Check the connection to it and that you may use it, then try again.',
  reportCode: 'This is not a complete connection code. Copy everything from tokenmeter:// to the end.',
  reportServer: 'The report server does not answer. Check the connection to the network of your company, then try again.',
  reportCertificate: 'Another server answers at this address, so TokenMeter sent it nothing. Ask the administrator of the report server for a new connection code.',
  reportKey: 'The report server does not accept your connection code. Ask its administrator for a new one.',
  reportAnswer: 'The report server did not accept the report. It can be full or have another version. Ask its administrator.',
};

/** What to tell the user about a failed command. Never the raw error. */
export const explain = (error: unknown) => error instanceof DesktopError && error.problem
  ? problemText[error.problem]
  : 'TokenMeter could not read its data. Try again.';

/** Local midnights: `days` complete buckets that end with today. */
export function dayBoundaries(days: number, now = new Date()): number[] {
  return Array.from({ length: days + 1 }, (_, index) =>
    new Date(now.getFullYear(), now.getMonth(), now.getDate() - days + 1 + index).getTime());
}

/** `months` calendar months, of which the last one ends with today. */
export function monthBoundaries(months: number, now = new Date()): number[] {
  const starts = Array.from({ length: months }, (_, index) =>
    new Date(now.getFullYear(), now.getMonth() - months + 1 + index, 1).getTime());
  return [...starts, new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1).getTime()];
}

export interface Period { unit: 'day' | 'month'; count: number }
export const boundariesOf = ({ unit, count }: Period) => unit === 'day' ? dayBoundaries(count) : monthBoundaries(count);

export const day = (ms: number, withYear = false) =>
  new Date(ms).toLocaleDateString(undefined, { month: 'short', day: 'numeric', ...(withYear && { year: 'numeric' }) });
/** Names a day or a month by its start. */
export const bucketName = (ms: number, unit: Period['unit']) =>
  unit === 'day' ? day(ms) : new Date(ms).toLocaleDateString(undefined, { month: 'short', year: 'numeric' });
export const moment = (ms: number) => new Date(ms).toLocaleString(undefined, { weekday: 'short', hour: 'numeric', minute: '2-digit' });
export const dateTime = (ms: number) => new Date(ms).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
export const exact = (value: bigint | number) => value.toLocaleString();
export const compact = (value: bigint | number) =>
  new Intl.NumberFormat(undefined, { notation: 'compact', maximumFractionDigits: 1 }).format(value);

export function ago(ms: number, now = Date.now()): string {
  const minutes = Math.round((now - ms) / 60_000);
  if (minutes < 1) return 'just now';
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.round(minutes / 60);
  return hours < 48 ? `${hours} h ago` : `${Math.round(hours / 24)} days ago`;
}

export function duration(seconds: number): string {
  const minutes = Math.round(seconds / 60);
  if (minutes < 60) return `${minutes} min`;
  return minutes < 1440 && minutes % 60 ? `${Math.floor(minutes / 60)} h ${minutes % 60} min` : `${exact(Math.floor(minutes / 60))} h`;
}

/** The length of an allowance window, in the largest unit that fits exactly. */
export function windowLabel(minutes: number | null): string {
  if (minutes === null) return 'Current window';
  const [size, unit] = minutes % 1440 === 0 ? [1440, 'day'] : minutes % 60 === 0 ? [60, 'hour'] : [1, 'minute'];
  return `${exact(minutes / size)}-${unit} window`;
}

export function wattHours(microwattHours: bigint): string {
  const value = Number(microwattHours) / 1e6;
  const digits = (n: number) => n.toLocaleString(undefined, { maximumSignificantDigits: 3 });
  return value >= 1000 ? `${digits(value / 1000)} kWh` : `${digits(value)} Wh`;
}

export function money(micros: bigint, currency: string): string {
  const value = Number(micros) / 1e6;
  const small = value > 0 && value < 0.01;
  return new Intl.NumberFormat(undefined, { style: 'currency', currency, ...(small && { maximumSignificantDigits: 2 }) }).format(value);
}

/** The exact amount behind a plain decimal, which the service has checked. */
export function parseMicros(price: string): bigint {
  const [units, fraction = ''] = price.split('.');
  return BigInt(units + fraction.slice(0, 6).padEnd(6, '0'));
}

/** Null when nothing in the list has API prices at all. */
export function addCosts(costs: ListCost[]): ListCost {
  return costs.reduce((sum, next) => sum === null || next === null ? sum ?? next : {
    nanoUsd: next.nanoUsd === null ? sum.nanoUsd : (sum.nanoUsd ?? 0n) + next.nanoUsd,
    priced: sum.priced + next.priced, atLeast: sum.atLeast + next.atLeast, unpriced: sum.unpriced + next.unpriced,
  }, null);
}

/** Null when no assumption applies to anything in the list. */
export function addCloudEnergy(list: CloudEnergy[]): CloudEnergy {
  return list.reduce((sum, next) => sum === null || next === null ? sum ?? next : {
    lowNanowattHours: sum.lowNanowattHours + next.lowNanowattHours, highNanowattHours: sum.highNanowattHours + next.highNanowattHours,
    estimated: sum.estimated + next.estimated, leftOut: sum.leftOut + next.leftOut, withoutRate: sum.withoutRate + next.withoutRate,
    costs: [...groupBy([...sum.costs, ...next.costs], c => c.currency)].map(([currency, costs]) => ({
      currency, lowMicros: costs.reduce((n, c) => n + c.lowMicros, 0n), highMicros: costs.reduce((n, c) => n + c.highMicros, 0n),
    })),
  }, null);
}

export const range = (low: string, high: string) => low === high ? low : `${low} to ${high}`;

/** Null when no request has a known price. That is not the same as free. */
export function listPrice(cost: ListCost): string | null {
  if (cost?.nanoUsd == null) return null;
  const amount = money((cost.nanoUsd + 500n) / 1000n, 'USD');
  return cost.atLeast > 0 ? `at least ${amount}` : amount;
}

/** Known values add up. Unknown ones are counted and never become zero. */
export function addTotals(totals: Total[]): Total {
  return totals.reduce<Total>((sum, next) => ({
    known: next.known === null ? sum.known : (sum.known ?? 0n) + next.known,
    unknownEvents: sum.unknownEvents + next.unknownEvents,
  }), { known: null, unknownEvents: 0 });
}

export const plural = (n: number, one: string, many = `${one}s`) => `${n.toLocaleString()} ${n === 1 ? one : many}`;

export function groupBy<T, K extends string>(items: T[], key: (item: T) => K): Map<K, T[]> {
  const groups = new Map<K, T[]>();
  for (const item of items) groups.set(key(item), [...groups.get(key(item)) ?? [], item]);
  return groups;
}
