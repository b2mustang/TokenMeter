import type { ListCost, Total, UsageRow } from '../lib/desktop';
import { addCosts, addTotals, exact, groupBy, listPrice, sourceLabels } from '../lib/format';

/** One count, saying how many requests did not report it. */
export function Count({ total }: { total: Total }) {
  return <td>
    {total.known === null ? <span title="Not reported">–</span> : exact(total.known)}
    {total.known !== null && total.unknownEvents > 0 && <small>{exact(total.unknownEvents)} not reported</small>}
  </td>;
}

/** An API estimate. A dash never stands for free. */
export function Price({ cost }: { cost: ListCost }) {
  const price = listPrice(cost);
  return <td>
    {price ?? <span title={cost ? 'No known price' : 'Runs on this computer'}>–</span>}
    {price !== null && cost !== null && cost.unpriced > 0 && <small>{exact(cost.unpriced)} left out</small>}
  </td>;
}

/** Usage by model, the most tokens first. `labelledBy` is the id of its heading. */
export function ModelTable({ rows, labelledBy }: { rows: UsageRow[]; labelledBy: string }) {
  const models = [...groupBy(rows, row => `${row.source}/${row.model ?? ''}`).values()]
    .map(group => ({
      group,
      total: addTotals(group.map(r => r.total)),
      cost: addCosts(group.map(r => r.listCost)),
      requests: group.reduce((n, r) => n + r.requests, 0),
    }))
    .sort((a, b) => Number((b.total.known ?? -1n) - (a.total.known ?? -1n)));
  return <>
    <div className="scroll" role="group" aria-labelledby={labelledBy} tabIndex={0}><table>
      <thead><tr>{['Model', 'Requests', 'Input', 'Cache read', 'Cache write', 'Output', 'Reasoning', 'Total', 'At API prices'].map(h => <th scope="col" key={h}>{h}</th>)}</tr></thead>
      <tbody>{models.map(({ group, total, cost, requests }) => <tr key={`${group[0].source}/${group[0].model}`}>
        <th scope="row">{group[0].model ?? 'Unknown model'}<small>{sourceLabels[group[0].source]}</small></th>
        <td>{exact(requests)}</td>
        {(['input', 'cacheRead', 'cacheWrite', 'output', 'reasoning'] as const).map(name =>
          <Count key={name} total={addTotals(group.map(r => r[name]))} />)}
        <Count total={total} />
        <Price cost={cost} />
      </tr>)}</tbody>
    </table></div>
    <p className="note">Input includes cache tokens, and output includes reasoning tokens. A dash means not reported, or no known price.</p>
  </>;
}
