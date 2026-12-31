/** Small checks for data that crosses the native bridge. Extra fields are dropped. */
export type Check<T> = (value: unknown) => T;
export type Shape<C> = C extends Check<infer T> ? T : never;

function fail(): never {
  throw new Error('Unexpected reply from the desktop service');
}

export const text: Check<string> = value => typeof value === 'string' ? value : fail();
export const flag: Check<boolean> = value => typeof value === 'boolean' ? value : fail();
export const count: Check<number> = value => Number.isSafeInteger(value) && (value as number) >= 0 ? value as number : fail();
export const instant: Check<number> = value => Number.isSafeInteger(value) ? value as number : fail();
/** An exact whole number that may be larger than a JavaScript number can hold. */
export const whole: Check<bigint> = value => typeof value === 'string' && /^\d{1,39}$/.test(value) ? BigInt(value) : fail();

export const oneOf = <const T extends string>(...values: T[]): Check<T> =>
  value => values.includes(value as T) ? value as T : fail();

export const nullable = <T>(check: Check<T>): Check<T | null> =>
  value => value === null ? null : check(value);

export const list = <T>(check: Check<T>): Check<T[]> =>
  value => Array.isArray(value) ? value.map(check) : fail();

export const record = <F extends Record<string, Check<unknown>>>(fields: F): Check<{ [K in keyof F]: Shape<F[K]> }> =>
  value => {
    if (!value || typeof value !== 'object' || Array.isArray(value)) fail();
    const source = value as Record<string, unknown>;
    return Object.fromEntries(
      Object.entries(fields).map(([name, check]) => [name, check(source[name])]),
    ) as { [K in keyof F]: Shape<F[K]> };
  };
