# Energy and pricing methodology

Local energy: integrate sampled power over elapsed time. E(kWh) = sum(average watts * interval seconds) / 3,600,000. Report gaps and measurement scope. GPU readings are not total system energy; shared workloads prevent exact attribution. Prefer wall meter for system power. Avoid summing overlapping sensor scopes.

Cloud energy: research-based model-specific ranges, using supported input/output/cache categories and documented assumptions. Evaluate EcoLogits (https://ecologits.ai/) for applicable coefficients and license; no invented coefficients for unknown models. Store methodology version, source, scope, assumptions and low/high estimates; unsupported model => unavailable unless user explicitly supplies a labeled assumption. Avoid double counting data-center overhead.

### Cloud energy in the current version

TokenMeter includes no energy figures for cloud models. The user can enter an assumption: a low and a high value in watt-hours per 1,000 output tokens, optionally the same for input, and where the numbers come from. An assumption applies to one model or to all cloud models without their own entry.

- Energy of a request = output tokens x output value + input tokens that were not read from a cache x input value, once with the low and once with the high values.
- Input that was read from a cache is left out, although it is not free of energy. The user can allow for it in the range.
- A request without the necessary counts, or without an assumption that covers it, is left out and counted.
- Cost = energy x the cloud rate that was in force when the request was made. A request from before the first cloud rate, or without a recorded time, has no cost.
- The assumption in force now applies to all recorded requests. Results are calculated when they are shown and are not stored. JSON exports name the assumption and its source.

### EcoLogits, checked on 2026-12-30

Not used. The owner decides whether to use it, and [TM-011](https://github.com/b2mustang/TokenMeter/issues/11) applies first.

- Version 0.12.0 lists current Claude and GPT models and gives ranges.
- For closed models nothing is measured. The authors estimate the model size by hand, for example from benchmarks and prices, and extend a fit that was made with open models on one type of graphics card.
- The [published method](https://ecologits.ai/latest/methodology/llm_inference/) uses output tokens and response time. It does not mention cached input, which is a large part of the input of a coding agent.
- Data-center overhead is already included, so it must not be added again.
- The code is MPL-2.0 and the text of the method is CC BY-SA 4.0. No separate license for the model data was found on the pages that were read.

## Owner-approved independent electricity rates

- Local electricity rate: user-configurable marginal bill rate, currency, effective date, source and included taxes/fees where relevant.
- Cloud electricity rate: separately configurable assumed data-center electricity price, currency, effective date, source and assumption label. It is not a charge to the user.
- Local estimated electricity cost = local scoped kWh x local rate; cloud estimated electricity cost range = cloud kWh range x cloud rate. Do not mix scopes or currencies without explicitly defined conversion. Changing one rate must not alter the other calculation. No invented default cloud coefficients.
- Preserve calculation provenance and historic effective rates; if a rate is absent, show cost unavailable. Clearly distinguish subscription fees and equivalent API costs from electricity. No carbon estimates without a disclosed emission factor and scope.

Example (illustrative): 1 kWh local at $0.15/kWh => $0.15; 1 kWh cloud at $0.08/kWh => $0.08 estimated provider electricity. These are independent amounts, not a combined user bill.
