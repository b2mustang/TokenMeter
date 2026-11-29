# Energy and pricing methodology

Local energy: integrate sampled power over elapsed time. E(kWh) = sum(average watts * interval seconds) / 3,600,000. Report gaps and measurement scope. GPU readings are not total system energy; shared workloads prevent exact attribution. Prefer wall meter for system power. Avoid summing overlapping sensor scopes.

Cloud energy: research-based model-specific ranges, using supported input/output/cache categories and documented assumptions. Evaluate EcoLogits (https://ecologits.ai/) for applicable coefficients and license; no invented coefficients for unknown models. Store methodology version, source, scope, assumptions and low/high estimates; unsupported model => unavailable unless user explicitly supplies a labeled assumption. Avoid double counting data-center overhead.

## Owner-approved independent electricity rates

- Local electricity rate: user-configurable marginal bill rate, currency, effective date, source and included taxes/fees where relevant.
- Cloud electricity rate: separately configurable assumed data-center electricity price, currency, effective date, source and assumption label. It is not a charge to the user.
- Local estimated electricity cost = local scoped kWh x local rate; cloud estimated electricity cost range = cloud kWh range x cloud rate. Do not mix scopes or currencies without explicitly defined conversion. Changing one rate must not alter the other calculation. No invented default cloud coefficients.
- Preserve calculation provenance and historic effective rates; if a rate is absent, show cost unavailable. Clearly distinguish subscription fees and equivalent API costs from electricity. No carbon estimates without a disclosed emission factor and scope.

Example (illustrative): 1 kWh local at $0.15/kWh => $0.15; 1 kWh cloud at $0.08/kWh => $0.08 estimated provider electricity. These are independent amounts, not a combined user bill.
