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
optional. Install only the capabilities you need. For a Raspberry Pi or another small
board, see [Single-Board Computers](single-board-computers.md).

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

`make soak SOAK_URL=http://127.0.0.1:11434/v1 SOAK_MODEL=<name>` runs the same load
against a real local model behind any OpenAI-compatible endpoint, repeating it for
`SOAK_MINUTES` (30 by default), and writes `target/soak.json`. Each answer and step
makes a real model call of up to 64 tokens, while the outcome stays scripted. The
report adds the first (cold) inference, warm inference times, and the least memory
the system had available between rounds. Each wait stops when the model call
starts, so it never holds that call's own inference, but it does hold time queued
behind other calls to the same model; compare the waits with the inference times
to see how much is Krabb. It never runs in CI.

Reference results, measured on a 4-core Arm Neoverse-N1 at 2.0 GHz with 8 GiB of RAM
running Ubuntu 26.04 (Krabb 0.1.0):

| Measurement                                      |         Result |
| ------------------------------------------------ | -------------: |
| Startup until the daemon answers                 |         107 ms |
| Idle memory: daemon, scripted model plugin       | 22 MiB, 15 MiB |
| Control acknowledgement, p50 and p95             |   12 ms, 46 ms |
| Background wait before a step, p50 and p95       |  0.6 s, 10.8 s |
| Foreground wait under that load, p50 and p95     |  1.9 s, 19.7 s |
| Daemon memory after each of the 3 rounds         | 23, 23, 23 MiB |
| Restart after a crash; interrupted tasks running |  136 ms; 2.4 s |

The long waits have one cause: Krabb sends one model call at a time to each
provider, so a question waits behind background steps on the same provider.
Parallel calls per provider are planned.
