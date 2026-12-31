import { useEffect, useId, useRef, useState, type KeyboardEvent, type PointerEvent } from 'react';
import { bucketName, type Period } from '../lib/format';

export interface Series { key: string; label: string; tone: string }
interface Props {
  title: string;
  unit: Period['unit'];
  /** Bucket edges, one more than the number of columns. */
  boundaries: number[];
  series: Series[];
  /** Null means that nothing was reported, which is not the same as zero. */
  value: (bucket: number, key: string) => bigint | null;
  format: (value: bigint) => string;
  formatAxis: (value: number) => string;
}

const HEIGHT = 240;
const TOP = 12;
const BOTTOM = 28;
const LEFT = 56;
const GAP = 2;

/** Three to five round steps from zero. */
export function ticks(max: number): number[] {
  if (max <= 0) return [0];
  const power = 10 ** Math.floor(Math.log10(max / 4));
  const step = [1, 2, 5, 10].map(n => n * power).find(n => max / n <= 5) ?? 10 * power;
  return Array.from({ length: Math.ceil(max / step) + 1 }, (_, index) => index * step);
}

/** A column with a flat base and, on its data end, rounded corners. */
function column(x: number, y: number, width: number, height: number, rounded: boolean): string {
  const r = rounded ? Math.min(4, width / 2, height) : 0;
  return `M${x} ${y + height}V${y + r}Q${x} ${y} ${x + r} ${y}H${x + width - r}Q${x + width} ${y} ${x + width} ${y + r}V${y + height}Z`;
}

export function ColumnChart({ title, unit, boundaries, series, value, format, formatAxis }: Props) {
  const heading = useId();
  const frame = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(720);
  const [active, setActive] = useState<number | null>(null);
  const [table, setTable] = useState(false);

  useEffect(() => {
    if (!frame.current || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(([entry]) => setWidth(Math.max(280, entry.contentRect.width)));
    observer.observe(frame.current);
    return () => observer.disconnect();
  }, [table]);

  const buckets = Array.from({ length: boundaries.length - 1 }, (_, bucket) => {
    const values = series.map(({ key }) => value(bucket, key));
    const known = values.filter(v => v !== null);
    return { values, total: known.length ? known.reduce((a, b) => a + b, 0n) : null };
  });
  const max = Math.max(0, ...buckets.map(b => Number(b.total ?? 0n)));
  const steps = ticks(max);
  const top = steps[steps.length - 1] || 1;
  const plot = HEIGHT - TOP - BOTTOM;
  const band = (width - LEFT) / buckets.length;
  const bar = Math.min(24, Math.max(2, band - GAP));
  const every = Math.ceil(buckets.length / Math.max(2, Math.floor((width - LEFT) / 90)));

  function point(event: PointerEvent<SVGSVGElement>) {
    const box = event.currentTarget.getBoundingClientRect();
    const bucket = Math.floor(((event.clientX - box.left) * (width / box.width) - LEFT) / band);
    setActive(bucket >= 0 && bucket < buckets.length ? bucket : null);
  }

  function step(event: KeyboardEvent) {
    const last = buckets.length - 1;
    const next = {
      ArrowLeft: Math.max(0, (active ?? last + 1) - 1),
      ArrowRight: Math.min(last, (active ?? -1) + 1),
      Home: 0,
      End: last,
      Escape: null,
    }[event.key];
    if (next === undefined) return;
    event.preventDefault();
    setActive(next);
  }

  return (
    <section className="card" aria-labelledby={heading}>
      <div className="card-head">
        <h2 id={heading}>{title}</h2>
        <button type="button" className="quiet" onClick={() => setTable(!table)}>
          {table ? 'Show chart' : 'Show table'}
        </button>
      </div>
      {series.length > 1 && !table && <ul className="legend">
        {series.map(s => <li key={s.key}><i className={`swatch ${s.tone}`} aria-hidden="true" />{s.label}</li>)}
      </ul>}
      {table ? <div className="scroll" role="group" aria-labelledby={heading} tabIndex={0}><table>
        <thead><tr><th scope="col">{unit === 'day' ? 'Day' : 'Month'}</th>{series.map(s => <th scope="col" key={s.key}>{s.label}</th>)}{series.length > 1 && <th scope="col">Total</th>}</tr></thead>
        <tbody>{buckets.map((bucket, index) => bucket.total !== null && <tr key={boundaries[index]}>
          <th scope="row">{bucketName(boundaries[index], unit)}</th>
          {bucket.values.map((v, i) => <td key={series[i].key}>{v === null ? '–' : format(v)}</td>)}
          {series.length > 1 && <td>{format(bucket.total)}</td>}
        </tr>)}</tbody>
      </table></div> : <div className="chart" ref={frame}>
        <svg
          viewBox={`0 0 ${width} ${HEIGHT}`} height={HEIGHT} role="img" tabIndex={0}
          aria-label={`${title}. Use the arrow keys to read each ${unit}, or choose Show table.`}
          onPointerMove={point} onPointerLeave={() => setActive(null)} onBlur={() => setActive(null)} onKeyDown={step}
        >
          {steps.map(tick => {
            const y = TOP + plot * (1 - tick / top);
            return <g key={tick}>
              <line className={tick === 0 ? 'axis' : 'grid'} x1={LEFT} x2={width} y1={y} y2={y} />
              <text x={LEFT - 8} y={y + 4} textAnchor="end">{formatAxis(tick)}</text>
            </g>;
          })}
          {active !== null && <rect className="hover" x={LEFT + active * band} y={TOP} width={band} height={plot} />}
          {buckets.map((bucket, index) => {
            const x = LEFT + index * band + (band - bar) / 2;
            const drawn = bucket.values.map((v, i) => ({ v: Number(v ?? 0n), tone: series[i].tone })).filter(s => s.v > 0);
            let base = TOP + plot;
            return <g key={boundaries[index]}>
              {drawn.map((s, i) => {
                const height = Math.max(1, (s.v / top) * plot - (i > 0 ? GAP : 0));
                base -= height + (i > 0 ? GAP : 0);
                return <path key={s.tone} className={s.tone} d={column(x, base, bar, height, i === drawn.length - 1)} />;
              })}
              {index % every === 0 && <text x={LEFT + index * band + band / 2} y={HEIGHT - 8} textAnchor="middle">{bucketName(boundaries[index], unit)}</text>}
            </g>;
          })}
        </svg>
        <div className="tooltip-layer" aria-live="polite">
          {active !== null && <div
            className="tooltip"
            style={(active + 0.5) * band < (width - LEFT) / 2
              ? { left: LEFT + (active + 1) * band + 6 }
              : { right: width - LEFT - active * band + 6 }}
          >
            <p>{bucketName(boundaries[active], unit)}</p>
            {buckets[active].total === null ? <p>Nothing recorded</p> : <dl>
              {series.map((s, i) => <div key={s.key}>
                <dd>{buckets[active].values[i] === null ? '–' : format(buckets[active].values[i]!)}</dd>
                <dt><i className={`key ${s.tone}`} aria-hidden="true" />{s.label}</dt>
              </div>)}
              {series.length > 1 && <div><dd>{format(buckets[active].total!)}</dd><dt>Total</dt></div>}
            </dl>}
          </div>}
        </div>
      </div>}
    </section>
  );
}
