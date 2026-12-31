# Hardware telemetry and validation

`tokenmeter-telemetry` reads power sensors that the operating system or driver already exposes to a normal user. It installs nothing and asks for no elevated permission. The desktop starts it only when the user turns on power sensors. See [Collection service and validation](SERVICE_VALIDATION.md).

## Sensors

| Sensor | Platforms | Covers | Interface |
| --- | --- | --- | --- |
| `nvidia_board` | Windows, Linux | The entire graphics board. Average over one second on Ampere and newer boards, instantaneous on older ones, within 5 W | `nvidia-smi --query-gpu=uuid,power.draw` |
| `amd_gpu_soc` | Linux | The GPU chip. On an APU this includes the CPU | `amdgpu` hwmon `power1_average` or `power1_input` |
| `cpu_package` | Linux | One CPU package | powercap `intel-rapl:N` energy counter |

No sensor covers the whole computer or wall power. A GPU reading includes everything that uses the GPU, not only AI work, so energy is never assigned to a request or a model.

`cpu_package` and `amd_gpu_soc` can overlap and share a coverage group. Energy of sensors in one group must not be added. Hardware identifiers are stored only as keyed digests.

Unsupported today:

- **macOS.** Apple's `powermetrics` is documented with `sudo`, so no sensor is offered.
- **Windows CPU power and AMD or Intel GPUs on Windows.** No unprivileged documented interface has been reviewed.
- **`nvidia-smi` outside its standard location.** TokenMeter runs only `%SystemRoot%\System32\nvidia-smi.exe` or `/usr/bin/nvidia-smi` and never searches the path.
- Many Linux systems let only root read `energy_uj`. The sensor then reports `permission_denied`.

NVIDIA states that `nvidia-smi` output is not guaranteed to stay compatible. If any line differs from the reviewed format, no value from that query is used. NVML is the better long-term interface, because it is stable and offers an energy counter on some boards. It needs a native library binding and a separate review.

## Energy

- Power samples are integrated with the trapezoidal rule. Counters use the difference between two samples. A counter that decreases is a gap, because a rollover cannot be told from a reset.
- One stored row is one uninterrupted run of samples. A row ends at each quarter hour, at a missing or unreadable sample, after too long an interval, and when a sleep or clock change is detected.
- Time that no row covers was not measured. It is never filled in or shown as zero.
- An open row is written at most once a minute, so a crash can lose up to a minute.
- Local cost uses the local rate in force when the row starts. A row that spans a rate change stays unpriced; the caller ends open rows when a rate changes. Cloud rates never affect local results.

## Evidence

Synthetic tests cover 100 W for one hour, gaps, sleep, clock changes, unreadable sensors, counter decreases, overlapping sensors, rate changes, independent local and cloud rates, and revoked consent.

On 2026-12-30, with driver-supplied `nvidia-smi` on Windows x64 and an Ampere board, four live samples two seconds apart read 21.0 to 21.3 W without elevation. The stored result was 36,791 µWh over 6.27 s, which matches the average power times the time. This was an idle board. It has not been compared with a wall meter.

Run the live reading by hand with `cargo test -p tokenmeter-telemetry -- --ignored --nocapture`.

Issue #10 stays open for live readings on Linux x64, a confirmed macOS result, and a reading under load.
