import type { SourceName, UsageRow } from '../lib/desktop';
import { groupBy, sourceLabels } from '../lib/format';

/** Empty for everything, a source, or a source and a model as in `modelKey`. */
export type UsageFilter = string;

const modelKey = (row: { source: SourceName; model: string | null }) => `${row.source}/${row.model ?? ''}`;

export const matches = (row: UsageRow, filter: UsageFilter) =>
  filter === '' || filter === row.source || filter === modelKey(row);

export const filterLabel = (filter: UsageFilter) => {
  const slash = filter.indexOf('/');
  const source = sourceLabels[(slash < 0 ? filter : filter.slice(0, slash)) as SourceName];
  return slash < 0 ? source : `${filter.slice(slash + 1) || 'unknown model'} in ${source}`;
};

/** Offers what was recorded in the period, and keeps the choice if it was not. */
export function Filter({ rows, value, onChange }: { rows: UsageRow[]; value: UsageFilter; onChange: (filter: UsageFilter) => void }) {
  const sources = [...groupBy(rows, row => row.source)].sort(([a], [b]) => sourceLabels[a].localeCompare(sourceLabels[b]));
  const offered = value === '' || rows.some(row => matches(row, value));
  if (offered && new Set(rows.map(modelKey)).size < 2) return null;
  return <label className="filter">
    <span>Show</span>
    <select value={value} onChange={event => onChange(event.target.value)}>
      <option value="">All tools and models</option>
      {!offered && <option value={value}>{filterLabel(value)}</option>}
      {sources.map(([source, list]) => <optgroup key={source} label={sourceLabels[source]}>
        <option value={source}>All of {sourceLabels[source]}</option>
        {[...groupBy(list, modelKey)].sort(([a], [b]) => a.localeCompare(b)).map(([key, [row]]) =>
          <option key={key} value={key}>{row.model ?? 'Unknown model'}</option>)}
      </optgroup>)}
    </select>
  </label>;
}
