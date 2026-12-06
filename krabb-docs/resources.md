# Resources

A minimal Krabbling needs only the daemon, one intelligence plugin, and one
channel or client. With remote inference, a whole minimal setup can use roughly
**50–70 MiB of RAM**, with near-zero CPU use while idle.

## Basic Footprint

| Component                            |   Approximate RSS |
| ------------------------------------ | ----------------: |
| Daemon                               |            21 MiB |
| One Intelligence Plugin (e.g. Codex) |         22–25 MiB |
| One Channel (e.g. Telegram)          |         24–25 MiB |
| **Minimal Setup Estimate**           | **Around 70 MiB** |

Lighter provider/client combinations can be closer to 50 MiB; for example, the
daemon with OpenRouter and TUI totals approximately 56 MiB.

Memory, scheduling, tools, additional providers, and additional channels are
optional. Install only the capabilities you need.

These are approximate Linux aarch64 process-memory figures, not whole-machine
RAM requirements or a guaranteed ceiling. Usage depends on configuration,
conversation history, and workload. Leave room for the operating system and other
services. CPU use rises while processing messages and running tools; local model
inference and any additional provider subprocesses need resources beyond these
figures.

## Measuring

`make baseline` measures Krabb itself under a fixed reference load and writes a
JSON report to `target/baseline.json` (set `BASELINE=` for another path). A
scripted model replies after fixed delays, so the numbers measure the host and not
inference. The reference load queues 8 background tasks of 2-second steps on the
default 2 workers, sends 6 foreground questions with 200 ms answers, and sends 40
pause or resume controls to running tasks, all repeated over 3 rounds; then it
kills the daemon mid-task and restarts it.

The report covers startup, idle memory and CPU, control acknowledgement, foreground
and background waits, peak memory, storage growth, and recovery. Memory and CPU are
read on Linux only. Every push to `main` records the report in CI as a trend;
shared runners vary, so those runs are not resource claims.

Reference results, measured on a 4-core Arm Neoverse-N1 at 2.0 GHz with 7 GB of RAM
running Ubuntu 26.04 (Krabb 0.1.0):

| Measurement                                      |         Result |
| ------------------------------------------------ | -------------: |
| Startup until the daemon answers                 |         101 ms |
| Idle memory: daemon, scripted model plugin       | 22 MiB, 15 MiB |
| Control acknowledgement, p50 and p95             |   11 ms, 25 ms |
| Background wait before a step, p50 and p95       |  0.7 s, 20.9 s |
| Foreground wait under that load, p50 and p95     |  3.5 s, 13.7 s |
| Daemon memory after each of the 3 rounds         | 24, 24, 24 MiB |
| Restart after a crash; interrupted tasks running |  128 ms; 2.4 s |

Foreground questions and queued background steps currently wait behind busy
workers; fairer sharing of the workers is planned.
