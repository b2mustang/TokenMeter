# Energy and pricing methodology

Local energy: integrate sampled power over elapsed time. E(kWh) = sum(average watts * interval seconds) / 3,600,000. Report gaps and measurement scope. GPU readings are not total system energy; shared workloads prevent exact attribution. Prefer wall meter for system power. Avoid summing overlapping sensor scopes.

Cloud energy: research-based model-specific ranges, using supported input/output/cache categories and documented assumptions. Evaluate EcoLogits (https://ecologits.ai/) for applicable coefficients and license; no invented coefficients for unknown models. Store methodology version, source, scope, assumptions and low/high estimates; unsupported model => unavailable unless user explicitly supplies a labeled assumption. Avoid double counting data-center overhead.

Electricity cost = kWh * configured USD/kWh. Separate local bill estimate from provider electricity estimate; latter is not a user charge. Distinguish actual subscription costs and API-equivalent prices. Track rate currency and effective date. No carbon estimates without a disclosed emission factor and scope.
